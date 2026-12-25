//! A panel's side between steps in the desktop host: the Theme it was sent, the draw list it
//! last gave and when to ask for another, and the watch that notes a late View and stops a hung
//! one (ADR 0063).

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::Fonts;
use achart_abi::manifest::valid_id;
use achart_abi::panel::{AppData, Event, Handled, MAX_APP_DATA_BYTES, ThemeValues, View, Viewed};
use achart_core::{Licence, NodeDescription, NodeId, Owner, WindowId};
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::Theme;
use achart_host::{
    HostServices, LogLevel, Logs, Meter, NodeLink, OrderRefusal, PanelCallError, PluginError,
    PluginPanel, RefusedOrders, StopReason,
};
use achart_host_wasmtime::WasmtimePlugin;

use super::panel_orders::Connection;
use super::{Host, settings_version};
use crate::{DesktopError, WindowKey};
use achart_host::manifest::Role;

/// How often the watch ticks while a View runs: a frame at 60 Hz. A View that is still running
/// at the first tick is late.
const VIEW_TICK: Duration = Duration::from_millis(16);

/// How many ticks a View's call may run through before the host stops it as hung: 2 s. Stopping
/// it leaves the instance unusable, so the limit is far past any wait for a busy processor, yet
/// short enough for a frozen window (ADR 0063).
pub(crate) const HUNG_VIEW_TICKS: u64 = 125;

/// Measures text when the host has no measurer, which happens only if the renderer's built-in
/// font didn't load: 0.6 font sizes a character, with a boundary after each, so text still wraps.
#[derive(Debug)]
pub(crate) struct Estimate;

impl Measure for Estimate {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let width = 0.6 * run.size;
        let mut boundaries = vec![Boundary { offset: 0, x: 0.0 }];
        let mut advance = 0.0;
        for (offset, c) in run.content.char_indices() {
            advance += width;
            boundaries.push(Boundary {
                offset: offset + c.len_utf8(),
                x: advance,
            });
        }
        Metrics {
            advance,
            ascent: 0.8 * run.size,
            descent: 0.2 * run.size,
            boundaries,
        }
    }
}

/// A panel's node's panel side, as the host keeps it while the graph holds the node.
#[derive(Debug)]
pub(crate) struct HostedPanel {
    panel: PluginPanel<WasmtimePlugin<HostServices>>,
    /// The plugin's id, which a failed panel's notice shows.
    plugin: String,
    /// The node's meter, whose count of updates says when a step updated the node.
    meter: Meter,
    /// What the panel was last sent as a Theme, or `None` before the first.
    themed: Option<PanelTheme>,
    /// The [`PanelData::version`] it was last sent, or `None` before the first.
    data_sent: Option<u64>,
    cache: ViewCache,
    /// Whether the panel's Views stop at the host's [`ViewWatch`].
    watched: bool,
    late_views: LateViews,
    /// Its connection to a broker, while it has one.
    connection: Option<Connection>,
    /// How many of its requests the host refused because too many waited for the app, since
    /// somebody asked.
    over_limit: u64,
}

impl HostedPanel {
    /// The panel's connection to a broker, if it has one.
    pub(super) const fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }

    /// The id of the plugin.
    pub(super) fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Gives the panel `connection`, or ends the one it has, and returns whether that changed
    /// anything.
    pub(super) fn connect(&mut self, connection: Option<Connection>) -> bool {
        let changed = match &connection {
            Some(connection) => self.panel.connect_orders(connection.number),
            None => self.panel.disconnect_orders(),
        };
        self.connection = connection;
        if changed {
            // It may show whether it can order.
            self.cache.invalidate();
        }
        changed
    }

    /// Takes how often the host refused the panel a request for an order.
    pub(super) fn take_refused_orders(&mut self) -> Option<RefusedOrders> {
        let refused = self.panel.take_refused_orders();
        let over_limit = std::mem::take(&mut self.over_limit);
        if over_limit == 0 {
            return refused;
        }
        Some(RefusedOrders {
            times: refused.map_or(0, |refused| refused.times) + over_limit,
            latest: OrderRefusal::TooManyWaiting,
        })
    }

    /// The panel's side of the plugin, for what it requests in the user's name.
    #[cfg(test)]
    pub(super) fn plugin_panel(&self) -> &PluginPanel<WasmtimePlugin<HostServices>> {
        &self.panel
    }

    /// Ends what the user holds down in the panel.
    pub(super) fn end_presses(&self) {
        self.panel.end_presses();
    }

    /// The panel `panel` of a node of the plugin `plugin`, whose link's meter is `meter`.
    pub(super) fn new(
        panel: PluginPanel<WasmtimePlugin<HostServices>>,
        plugin: String,
        meter: Meter,
    ) -> Self {
        Self {
            panel,
            plugin,
            meter,
            themed: None,
            data_sent: None,
            cache: ViewCache::default(),
            watched: false,
            late_views: LateViews::default(),
            connection: None,
            over_limit: 0,
        }
    }
}

/// What the app set for a panel to show, which the host keeps while the graph holds the panel's
/// node, so an instance built anew gets it again (ADR 0102).
#[derive(Clone, Debug)]
pub(super) struct PanelData {
    data: AppData,
    licence: Licence,
    /// The plugin the app set it for. A node replaced with another plugin's doesn't get it.
    plugin: String,
    /// Another number for each change of `data`.
    version: u64,
}

/// Why [`Host::set_panel_data`] refused the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelDataError {
    /// The node isn't a panel the graph holds.
    NotAPanel,
    /// The name isn't 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`.
    BadName,
    /// The data is longer than [`MAX_APP_DATA_BYTES`](achart_host::panel::MAX_APP_DATA_BYTES).
    TooLarge,
}

impl fmt::Display for PanelDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPanel => f.write_str("the node isn't a panel of the graph"),
            Self::BadName => {
                f.write_str("a name of app data is 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'")
            }
            Self::TooLarge => write!(f, "app data holds at most {MAX_APP_DATA_BYTES} bytes"),
        }
    }
}

impl std::error::Error for PanelDataError {}

/// What a panel's Theme message is made of: the lengths and durations it carries, and what
/// else makes text measure differently, the font and weight tokens and the measurer's
/// generation. The host sends a Theme whenever any of it changed (ADR 0063).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PanelTheme {
    values: ThemeValues,
    pub(super) fonts: Fonts,
    generation: u64,
}

impl PanelTheme {
    /// What `theme` sends a panel, with the measurer at `generation`.
    ///
    /// The plugin's own lengths and durations aren't among them yet: a theme holds only the
    /// engine's tokens until plugin tokens reach theme files (ADR 0060).
    pub(crate) fn of(theme: &Theme, generation: u64) -> Self {
        Self {
            values: ThemeValues::of(theme),
            fonts: Fonts::of(theme),
            generation,
        }
    }

    /// The lengths and durations the Theme message carries.
    pub(crate) const fn values(&self) -> &ThemeValues {
        &self.values
    }
}

/// A panel's last View and when it may be stale.
#[derive(Debug, Default)]
pub(crate) struct ViewCache {
    /// The last list the panel gave, or an empty one before its first.
    last: Viewed,
    /// The request of the last View, or `None` before the first.
    asked: Option<View>,
    /// The node's count of updates at the last View.
    updates: u64,
    /// Whether something since the last View may have changed what the panel draws: an Input
    /// answered with redraw, a Theme, or an error answer to the last View.
    stale: bool,
    /// Whether the last View failed with the plugin's error, so the host marks the list.
    error: bool,
    /// How many Views were answered.
    version: u64,
}

impl ViewCache {
    /// Whether to ask for a View before drawing at `view`, when the node has run `updates`
    /// updates: after a step that updated it, a redraw an Input asked for, a Theme, a resize, a
    /// focus change or a step of the ladder the panel moved to. Otherwise the last list stands.
    pub(crate) fn needs_view(&self, view: &View, updates: u64) -> bool {
        self.stale || self.asked.as_ref() != Some(view) || self.updates != updates
    }

    /// Notes that the list may be stale, after an Input answered with redraw or a Theme.
    pub(crate) fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Keeps the answer to a View at `view` with the node at `updates`. A list replaces the
    /// last one. An error answer keeps the last list, marks it, and asks again at the next
    /// redraw.
    pub(crate) fn answered(&mut self, view: View, updates: u64, answer: Option<Viewed>) {
        self.version = self.version.wrapping_add(1);
        self.asked = Some(view);
        self.updates = updates;
        let failed = answer.is_none();
        if let Some(viewed) = answer {
            self.last = viewed;
        }
        self.stale = failed;
        self.error = failed;
    }
}

/// What to draw in a panel's area.
#[derive(Debug, PartialEq)]
pub(crate) enum PanelFrame<'a> {
    /// The panel's list, which the latest View gave or an earlier one did, and whether the
    /// latest View answered with an error, so the host draws a mark on it.
    Drawn {
        viewed: &'a Viewed,
        error: bool,
        /// Moves on with each answer to a View, so the window draws the list again only when
        /// it changed.
        version: u64,
    },
    /// The plugin failed: the host draws a notice with its id and why, restart and close.
    Failed { plugin: &'a str, why: StopReason },
}

/// Why the panel with `link` stopped, as its stop record says, so that its notice gives the reason
/// that [`Logs::stops`] does. `error`, the panel's own failure, says it if the record has none.
fn why_stopped(link: &NodeLink, error: &PluginError) -> StopReason {
    let stopped = link.stop_record().stopped();
    stopped.map_or_else(|| error.into(), |stopped| stopped.reason)
}

/// The renderer's text measurer when loaded, or [`Estimate`] otherwise.
pub(super) fn measurer_or_estimate(measurer: Option<&super::TextMeasurer>) -> &dyn Measure {
    match measurer {
        Some(measurer) => measurer,
        None => &Estimate,
    }
}

impl Host {
    /// Measures the text the host and the app draw themselves, such as a failed panel's notice,
    /// the trust screens and the settings forms, with the renderer's shaper. If its font didn't
    /// load, it estimates each character as 0.6 font sizes wide, as ADR 0059 did before text
    /// was measured.
    #[must_use]
    pub fn measurer(&self) -> &dyn Measure {
        measurer_or_estimate(self.measurer.as_deref())
    }

    /// Says the fonts or the scale the frontend shapes text with changed, as when the theme's
    /// font or weight tokens change or a window moves to a display with another scale factor.
    /// The host's measurer moves its generation on, so native screens built with `achart-ui`
    /// measure again, and every panel gets a Theme before its next View, so its SDK's measurer
    /// moves on too (ADR 0063). [`run_windows`](crate::run_windows) calls it when a window's
    /// scale factor or the app theme's fonts or weights change.
    pub fn fonts_changed(&self) {
        if let Some(measurer) = &self.measurer {
            measurer.shaper.next_generation();
        }
    }

    /// Sets the scale factor the host's measurer shapes text at, advancing its generation when it
    /// changes. A non-positive, subnormal or non-finite value falls back to `1.0`.
    ///
    /// For a host with windows on displays with different scale factors, call
    /// [`use_scale_factor`](Self::use_scale_factor) before measuring each window and
    /// [`fonts_changed`](Self::fonts_changed) when a window's own scale factor changes.
    pub fn set_scale_factor(&self, scale_factor: f64) {
        if let Some(measurer) = &self.measurer {
            measurer.shaper.set_scale_factor(scale_factor);
        }
    }

    /// Switches the scale factor the host's measurer shapes text at without advancing its
    /// generation. A non-positive, subnormal or non-finite value falls back to `1.0`.
    ///
    /// [`run_windows`](crate::run_windows) calls this before a window's input, text and draw
    /// steps so alternating between windows on displays with different scale factors does not
    /// wipe cached layouts on every frame, and calls [`fonts_changed`](Self::fonts_changed) when
    /// a window reports `ScaleFactorChanged`.
    pub fn use_scale_factor(&self, scale_factor: f64) {
        if let Some(measurer) = &self.measurer {
            measurer.shaper.use_scale_factor(scale_factor);
        }
    }

    /// Opens a panel of the loaded plugin `plugin` with `settings` in the graph's window
    /// `window`: adds its node with the window as its owner, in one undo step, and returns its
    /// id. [`Windows::open_panel`](crate::Windows::open_panel) calls it and shows the window's
    /// new panel.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded,
    /// [`DesktopError::NotAPanel`] if it has no panel role, [`DesktopError::Settings`] if the
    /// graph has no such window, and [`DesktopError::Node`] or [`DesktopError::Plugin`] if the
    /// node doesn't start.
    pub fn add_panel(
        &mut self,
        plugin: &str,
        settings: Vec<u8>,
        window: WindowId,
    ) -> Result<NodeId, DesktopError> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if loaded.role != Role::Panel {
            return Err(DesktopError::NotAPanel(plugin.to_owned()));
        }
        let description = NodeDescription {
            kind: plugin.to_owned(),
            settings,
            settings_version: settings_version(loaded.schema.as_ref()),
        };
        let node = self.add_started(description, Some(Owner::Window(window)), Vec::new())?;
        self.note_fresh_node(node);
        Ok(node)
    }

    /// Logs a View that takes longer than 16 ms, and stops one whose call runs for 2 s.
    ///
    /// This is for live use (ADR 0063), on top of the fuel limit, and covers the panels and the
    /// shell. A late View may be the machine's doing, so it runs to its end. A thread wakes the
    /// plugin runtime while a View runs, and sleeps otherwise.
    ///
    /// [`run_windows`](crate::run_windows) calls it as its loop starts; an app that runs its own
    /// loop opts in by calling it. Tests and replays don't, so their results don't depend on the
    /// machine's speed. If the thread can't start, Views run on fuel alone.
    pub fn watch_views(&mut self) {
        if self.view_watch.is_none() {
            let ticker = self.runtime.ticker();
            self.view_watch = ViewWatch::start(move || ticker.tick(), VIEW_TICK);
        }
    }

    /// Watches Views as [`watch_views`](Self::watch_views) does, but instead of the time
    /// passing, each View's first text measure ticks the watch `ticks` times. A test then makes
    /// a View late or hung whatever the machine's speed.
    #[cfg(test)]
    pub(crate) fn tick_during_views(&mut self, ticks: u64) {
        let ticker = self.runtime.ticker();
        let watch = ViewWatch::start(move || ticker.tick(), Duration::from_hours(1)).unwrap();
        let shared = Arc::clone(&watch.shared);
        let measurer = self.measurer.as_ref().unwrap();
        measurer.before_measure(move || shared.tick_until(ticks));
        self.view_watch = Some(watch);
    }

    /// The generation of the host's measurer, which a panel's Theme carries.
    pub(crate) fn measure_generation(&self) -> u64 {
        self.measurer.as_ref().map_or(0, |m| m.shaper.generation())
    }

    /// What the panel `node` draws at `view`, with `theme`: its last list, after a Theme and a
    /// View when they may be stale, or its notice if it failed. `None` if `node` isn't a panel
    /// the graph holds.
    pub(crate) fn panel_frame(
        &mut self,
        node: NodeId,
        theme: &PanelTheme,
        view: View,
    ) -> Option<PanelFrame<'_>> {
        let watch = self.view_watch.as_ref();
        let linked = self
            .links
            .get_mut(&node)
            .filter(|linked| linked.is_alive())?;
        let hosted = linked.panel.as_mut()?;
        if hosted.panel.failed().is_none() {
            let _fonts = self.measurer.as_ref().map(|m| m.enter(&theme.fonts));
            let logs = self.logs.written_by(&hosted.plugin);
            logs.name_node(node);
            let data = self.panel_data.get(&node);
            send_theme(hosted, theme);
            send_data(hosted, data);
            refresh(hosted, view, watch, &logs);
        }
        Some(if let Some(error) = hosted.panel.failed() {
            PanelFrame::Failed {
                plugin: &hosted.plugin,
                why: why_stopped(&linked.link, &error),
            }
        } else {
            PanelFrame::Drawn {
                viewed: &hosted.cache.last,
                error: hosted.cache.error,
                version: hosted.cache.version,
            }
        })
    }

    /// Hands the panel `node` `data` to show, such as a watchlist's rows with the prices from
    /// [`quote`](Self::quote), without an edit of the graph (ADR 0102). Returns whether the data
    /// differs from what the app set last.
    ///
    /// Call it in [`delivered`](crate::MultiWindowApp::delivered), after
    /// [`take_quotes_changed`](Self::take_quotes_changed), and return `true` from there if this
    /// does, so the window draws again. Setting the same data again costs only a comparison.
    ///
    /// The panel gets it as [`AppData`] before its next View or Input, so a hidden panel gets it
    /// once it shows. A panel holds one: another name replaces it too. The host sends it again
    /// to an instance built anew, as after a restart. It forgets the data once the graph no
    /// longer holds the node or another workspace opens, so the app sets it again for a panel
    /// an undo brings back.
    ///
    /// `licence` covers what `data` holds: for rows of several quotes, their licences joined
    /// with [`Licence::and`]. It joins what the panel has read, and later data doesn't relax it
    /// (ADR 0016). If it forbids redistribution, the panel can make no more network calls, and
    /// if it forbids export, no more clipboard writes. An instance built anew starts free of it
    /// until it gets data again. Like a bus message's, the licence doesn't follow what the panel
    /// writes to its outputs, so the panel has to mark those columns itself.
    ///
    /// # Errors
    ///
    /// The [`PanelDataError`] that says why the panel keeps what it had.
    pub fn set_panel_data(
        &mut self,
        node: NodeId,
        data: AppData,
        licence: Licence,
    ) -> Result<bool, PanelDataError> {
        let hosted = self
            .links
            .get(&node)
            .filter(|linked| linked.is_alive())
            .and_then(|linked| linked.panel.as_ref())
            .ok_or(PanelDataError::NotAPanel)?;
        if !valid_id(&data.name) {
            return Err(PanelDataError::BadName);
        }
        if data.data.len() > MAX_APP_DATA_BYTES {
            return Err(PanelDataError::TooLarge);
        }
        let plugin = &hosted.plugin;
        match self.panel_data.get_mut(&node) {
            Some(kept) if kept.data == data && kept.plugin == *plugin => {
                kept.licence = licence;
                if hosted.data_sent == Some(kept.version) {
                    // The panel holds these bytes already, so the licence can't wait for the
                    // next message.
                    hosted.panel.hold_licence(licence);
                }
                Ok(false)
            }
            kept => {
                let version = kept.map_or(0, |kept| kept.version.wrapping_add(1));
                let changed = PanelData {
                    data,
                    licence,
                    plugin: plugin.clone(),
                    version,
                };
                self.panel_data.insert(node, changed);
                Ok(true)
            }
        }
    }

    /// Forgets the data of panels the graph no longer holds.
    pub(super) fn forget_panel_data(&mut self) {
        let graph = &self.graph;
        self.panel_data
            .retain(|&node, _| graph.description(node).is_some());
    }

    /// The last list the panel `node` gave, with its popover and text area, without asking
    /// for another. `None` if it isn't a panel or has failed.
    pub(crate) fn panel_viewed(&self, node: NodeId) -> Option<&Viewed> {
        let hosted = self.hosted(node)?;
        hosted
            .panel
            .failed()
            .is_none()
            .then_some(&hosted.cache.last)
    }

    /// The id of the plugin the panel `node` runs and why it stopped, or `None` if the node isn't
    /// a panel or hasn't failed.
    pub(crate) fn panel_failure(&self, node: NodeId) -> Option<(&str, StopReason)> {
        let linked = self.links.get(&node).filter(|linked| linked.is_alive())?;
        let hosted = linked.panel.as_ref()?;
        let error = hosted.panel.failed()?;
        Some((&hosted.plugin, why_stopped(&linked.link, &error)))
    }

    /// The id of the plugin the panel `node` runs, or `None` if the node isn't a panel.
    pub(crate) fn panel_plugin(&self, node: NodeId) -> Option<&str> {
        Some(&self.hosted(node)?.plugin)
    }

    /// The title the panel `node` gave in its last View, for a tab or a header, or `None` if
    /// the node isn't a panel. It is empty before the panel's first View.
    #[must_use]
    pub fn panel_title(&self, node: NodeId) -> Option<&str> {
        let hosted = self.hosted(node)?;
        Some(&hosted.cache.last.title)
    }

    /// The meter of the plugin node `node`, which records the fuel and time of its updates
    /// and, for a panel, of its messages between steps apart from them (ADR 0034,
    /// #455). The app gives it a clock to measure time. A node the graph builds again has a new
    /// meter, so the app gets it again after a restart, a replace or a reload. `None` if the
    /// node doesn't run a plugin.
    #[must_use]
    pub fn meter(&self, node: NodeId) -> Option<Meter> {
        let linked = self.links.get(&node).filter(|linked| linked.is_alive())?;
        Some(linked.link.meter())
    }

    /// Whether the panel `node` failed, so its area shows the notice. `false` if the node
    /// isn't a panel.
    #[must_use]
    pub fn panel_failed(&self, node: NodeId) -> bool {
        self.panel_failure(node).is_some()
    }

    /// The panel side of the node `node`, while the graph holds it.
    pub(super) fn hosted(&self, node: NodeId) -> Option<&HostedPanel> {
        let linked = self.links.get(&node).filter(|linked| linked.is_alive())?;
        linked.panel.as_ref()
    }

    pub(super) fn hosted_mut(&mut self, node: NodeId) -> Option<&mut HostedPanel> {
        let linked = self.links.get_mut(&node);
        linked.filter(|linked| linked.is_alive())?.panel.as_mut()
    }

    /// Sends `event` to the panel `node`, in its pixels, and returns its answer. An answer with
    /// redraw makes the next frame ask for a View, and one with wake wakes the node for the
    /// next step. An error answer, or a failure, counts as an event the panel didn't use, and a
    /// failure asks for a redraw, so the notice shows. `None` if `node` isn't a panel.
    ///
    /// The panel can request an order only if the user meant the press of the input handled now for
    /// the panel's window, and only while its connection to a broker holds. What it requests waits
    /// for [`carry_out_panel_orders`](Self::carry_out_panel_orders).
    pub(crate) fn panel_input(&mut self, node: NodeId, event: Event) -> Option<Handled> {
        let counts = matches!(
            self.graph.owner(node),
            Some(Owner::Window(window)) if self.presses.counts_in(WindowKey(window.0))
        );
        let hosted = self
            .links
            .get_mut(&node)
            .filter(|linked| linked.is_alive())?
            .panel
            .as_mut()?;
        if hosted.panel.failed().is_some() {
            return Some(Handled::default());
        }
        let _fonts = self
            .measurer
            .as_ref()
            .zip(hosted.themed.as_ref())
            .map(|(m, t)| m.enter(&t.fonts));
        send_data(hosted, self.panel_data.get(&node));
        if hosted
            .connection
            .as_ref()
            .is_some_and(|has| !has.holds(&self.graph))
        {
            hosted.connect(None);
        }
        if counts {
            hosted.panel.let_next_input_order();
        }
        let handled = match hosted.panel.input(event) {
            Ok(handled) => handled,
            Err(error) => Handled {
                redraw: matches!(error, PanelCallError::Failed(_)),
                ..Handled::default()
            },
        };
        if let Some(connection) = &hosted.connection {
            let requested = hosted.panel.take_orders();
            let now = self.hand_orders.now();
            let from = (node, hosted.plugin.as_str());
            let refused = (self.panel_requests).arrive(from, connection, requested, now);
            hosted.over_limit += refused;
        }
        if handled.redraw {
            hosted.cache.invalidate();
        }
        if handled.wake {
            // The node exists: its link is alive.
            let _woke = self.graph.wake(node);
        }
        Some(handled)
    }
}

/// Sends `hosted` a Theme if `theme` differs from the one it has.
fn send_theme(hosted: &mut HostedPanel, theme: &PanelTheme) {
    if hosted.themed.as_ref() == Some(theme) {
        return;
    }
    // A Theme the plugin answers with an error fails only that message, and the host sends the
    // next one when the theme changes again rather than on every frame.
    let _sent = hosted.panel.theme(theme.values.clone());
    hosted.themed = Some(theme.clone());
    hosted.cache.invalidate();
}

/// Sends `hosted` what the app set for it, `data`, unless it has it already.
fn send_data(hosted: &mut HostedPanel, data: Option<&PanelData>) {
    let unsent =
        data.filter(|data| data.plugin == hosted.plugin && hosted.data_sent != Some(data.version));
    let Some(data) = unsent else {
        return;
    };
    // As for a Theme, an error answer fails only this message.
    let _sent = hosted.panel.app_data(data.data.clone(), data.licence);
    hosted.data_sent = Some(data.version);
    hosted.cache.invalidate();
}

/// Asks `hosted` for a View if its last list may be stale. If the host has a `watch`, it stops a
/// hung View and logs a late one.
fn refresh(hosted: &mut HostedPanel, view: View, watch: Option<&ViewWatch>, logs: &Logs) {
    if watch.is_some() && !hosted.watched {
        hosted.watched = hosted.panel.set_view_deadline(HUNG_VIEW_TICKS).is_ok();
    }
    let updates = hosted.meter.updates();
    if hosted.panel.failed().is_some() || !hosted.cache.needs_view(&view, updates) {
        return;
    }
    let watch = watch.filter(|_| hosted.watched);
    let (answer, ticks) = ViewWatch::run(watch, || hosted.panel.view(view));
    let hung = hosted.panel.failed() == Some(PluginError::DeadlineExceeded);
    hosted.late_views.note(ticks, hung, logs);
    hosted.cache.answered(view, updates, answer.ok());
}

/// Logs the Views of one plugin instance that ran late, for the plugin's developer.
#[derive(Debug, Default)]
pub(super) struct LateViews {
    count: u64,
}

impl LateViews {
    /// Notes a View the watch ticked `ticks` times during, which the host stopped if `hung`. The
    /// instance logs the stop itself, and this adds what ran too long.
    ///
    /// It logs the 1st, 2nd, 4th, 8th late View and so on, so a plugin that is late on every
    /// frame doesn't push everything else out of the log.
    pub(super) fn note(&mut self, ticks: u64, hung: bool, logs: &Logs) {
        if hung {
            let limit = VIEW_TICK.as_millis() * u128::from(HUNG_VIEW_TICKS);
            logs.write(
                LogLevel::Warn,
                &format!("a View ran past its deadline of {limit} ms"),
            );
        } else if ticks > 0 {
            self.count += 1;
            if self.count.is_power_of_two() {
                let took = VIEW_TICK.as_millis() * u128::from(ticks);
                let count = self.count;
                logs.write(
                    LogLevel::Warn,
                    &format!(
                        "a View took over {took} ms and held up the window; the plugin may be \
                         slow or the machine busy (late Views so far: {count}, not all logged)"
                    ),
                );
            }
        }
    }
}

/// A thread that calls `tick` every [`VIEW_TICK`] while a View is armed, so the plugin runtime
/// stops a View after [`HUNG_VIEW_TICKS`]. It sleeps while nothing is armed, so an idle app
/// doesn't wake for it.
///
/// The host counts ticks instead of reading a clock, so time in which the whole app stood still,
/// as while the computer slept, counts as one tick.
///
/// It ticks while it holds the lock that [`Armed`]'s drop takes, so once a View is disarmed no
/// tick meant for it can land on the next one.
pub(crate) struct ViewWatch {
    shared: Arc<Watched>,
    /// The thread, which the drop waits for.
    thread: Option<JoinHandle<()>>,
}

struct Watched {
    state: Mutex<WatchState>,
    changed: Condvar,
    /// Moves the plugin runtime's epoch on.
    tick: Box<dyn Fn() + Send + Sync>,
}

#[derive(Debug, Default)]
struct WatchState {
    /// The View being watched, by a number each arm takes in turn.
    armed: Option<u64>,
    /// The number the next arm takes.
    next: u64,
    /// How many ticks the armed View, or else the last one, ran through.
    ticks: u64,
    /// Whether the watch was dropped, so the thread ends.
    stopped: bool,
}

impl ViewWatch {
    /// Starts the thread, which calls `tick` every `every` while a View is armed, or returns
    /// `None` if it can't start.
    pub(crate) fn start(tick: impl Fn() + Send + Sync + 'static, every: Duration) -> Option<Self> {
        let shared = Arc::new(Watched {
            state: Mutex::default(),
            changed: Condvar::new(),
            tick: Box::new(tick),
        });
        let watched = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("achart-view-watch".into())
            .spawn(move || watch(&watched, every))
            .ok()?;
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Runs `view`, watched by `watch` if there is one, and returns its answer and how many
    /// ticks it ran through.
    pub(super) fn run<T>(watch: Option<&Self>, view: impl FnOnce() -> T) -> (T, u64) {
        let armed = watch.map(Self::arm);
        let answer = view();
        (answer, armed.map_or(0, |armed| armed.ticks()))
    }

    /// Watches a View until the guard drops.
    pub(crate) fn arm(&self) -> Armed<'_> {
        let mut state = lock(&self.shared.state);
        let id = state.next;
        state.next = state.next.wrapping_add(1);
        state.armed = Some(id);
        state.ticks = 0;
        self.shared.changed.notify_all();
        Armed(&self.shared)
    }
}

impl Drop for ViewWatch {
    fn drop(&mut self) {
        lock(&self.shared.state).stopped = true;
        self.shared.changed.notify_all();
        // The thread ends as soon as it sees the stop, and a tick never blocks, so this waits a
        // moment at most.
        if let Some(thread) = self.thread.take() {
            let _ended = thread.join();
        }
    }
}

/// A View being watched, until it drops.
pub(crate) struct Armed<'a>(&'a Watched);

impl Armed<'_> {
    /// How many ticks the View has run through.
    fn ticks(&self) -> u64 {
        lock(&self.0.state).ticks
    }
}

impl Drop for Armed<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).armed = None;
        self.0.changed.notify_all();
    }
}

/// The watch's thread: waits for an arm, then ticks every `every` until the View is disarmed.
///
/// A tick moves the plugin runtime's epoch for every instance, so it would count against any
/// other store the host gave a deadline in ticks. Only Views have one: every other call runs on
/// fuel alone.
fn watch(watched: &Watched, every: Duration) {
    let mut state = lock(&watched.state);
    loop {
        if state.stopped {
            return;
        }
        let Some(id) = state.armed else {
            state = watched
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        // A plain wait, which always lets go of the lock for a while: a wake before the time is
        // up, by a disarm or for no reason, waits again from the start, so this thread never
        // spins and a View that ends can always disarm it.
        let (next, waited) = watched
            .changed
            .wait_timeout(state, every)
            .unwrap_or_else(PoisonError::into_inner);
        state = next;
        if waited.timed_out() && state.watches(id) {
            watched.tick(&mut state);
        }
    }
}

impl Watched {
    /// Ticks for the armed View, whose `state` the caller holds the lock of.
    fn tick(&self, state: &mut WatchState) {
        (self.tick)();
        state.ticks += 1;
    }

    /// Ticks until the armed View has run through `ticks`, for tests.
    #[cfg(test)]
    fn tick_until(&self, ticks: u64) {
        let mut state = lock(&self.state);
        if state.armed.is_some() {
            for _ in state.ticks..ticks {
                self.tick(&mut state);
            }
        }
    }
}

impl WatchState {
    /// Whether the View `id` is still armed and the watch still runs.
    fn watches(&self, id: u64) -> bool {
        self.armed == Some(id) && !self.stopped
    }
}

/// Locks `mutex`. A panic while it was held leaves nothing half done here, so a poisoned lock
/// is still fine to use.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod data_tests;
#[cfg(test)]
mod tests;
