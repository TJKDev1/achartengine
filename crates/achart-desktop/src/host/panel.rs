//! A panel's side between steps in the desktop host: the Theme it was sent, the draw list it
//! last gave and when to ask for another, and the watch that stops a View after 16 ms (ADR 0063).

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use achart_abi::panel::{Event, Handled, ThemeValues, View, Viewed};
use achart_core::{NodeDescription, NodeId, Owner, WindowId};
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{FontToken, Theme, WeightToken};
use achart_draw::{Font, Weight};
use achart_host::{HostServices, Meter, PanelCallError, PluginPanel};
use achart_host_wasmtime::WasmtimePlugin;

use super::{Host, settings_version};
use crate::DesktopError;
use achart_host::manifest::Role;

/// How long a View may take before the host stops it, besides its fuel: a frame at 60 Hz.
pub(crate) const VIEW_DEADLINE: Duration = Duration::from_millis(16);

/// The shortest time between the watch's ticks. Each wait between them releases the lock, so a
/// View that ends can always disarm the watch; a wait of no time would return holding it.
pub(crate) const MIN_TICK: Duration = Duration::from_micros(50);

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
    cache: ViewCache,
    /// Whether the panel's Views stop at the host's [`ViewWatch`].
    watched: bool,
}

impl HostedPanel {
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
            cache: ViewCache::default(),
            watched: false,
        }
    }
}

/// What a panel's Theme message is made of: the lengths and durations it carries, and what
/// else makes text measure differently, the font and weight tokens and the measurer's
/// generation. The host sends a Theme whenever any of it changed (ADR 0063).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PanelTheme {
    values: ThemeValues,
    fonts: Vec<Vec<String>>,
    weights: Vec<u16>,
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
            fonts: FontToken::ALL
                .into_iter()
                .map(|token| theme.families(&Font::Token(token)).to_vec())
                .collect(),
            weights: WeightToken::ALL
                .into_iter()
                .map(|token| theme.weight(Weight::Token(token)))
                .collect(),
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
    /// The plugin failed: the host draws a notice with its id, restart and close.
    Failed { plugin: &'a str },
}

/// The renderer's text measurer when loaded, or [`Estimate`] otherwise.
pub(super) fn measurer_or_estimate(
    measurer: Option<&achart_frontend_wgpu::TextMeasurer>,
) -> &dyn Measure {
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
            measurer.next_generation();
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
            measurer.set_scale_factor(scale_factor);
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
            measurer.use_scale_factor(scale_factor);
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
        self.add_started(description, Some(Owner::Window(window)), Vec::new())
    }

    /// Stops each of a panel's View calls 16 ms after it starts, besides its fuel, as ADR 0063
    /// asks in live use. A thread wakes the plugin runtime while a View runs, and sleeps
    /// otherwise. It covers the shell's Views too. [`run_windows`](crate::run_windows) calls it
    /// as its loop starts; an app that runs its own loop opts in by calling it. Tests and
    /// replays don't, so their results don't depend on the machine's speed. If the thread can't
    /// start, Views run on fuel alone.
    pub fn watch_views(&mut self) {
        if self.view_watch.is_none() {
            let ticker = self.runtime.ticker();
            self.view_watch = ViewWatch::start(move || ticker.tick(), VIEW_DEADLINE);
        }
    }

    /// Watches Views as [`watch_views`](Self::watch_views) does, ticking every `every`, or
    /// stops watching with `None`, for a test that makes a View run past its deadline.
    #[cfg(test)]
    pub(crate) fn watch_views_every(&mut self, every: Option<Duration>) {
        self.view_watch = every.and_then(|every| {
            let ticker = self.runtime.ticker();
            ViewWatch::start(move || ticker.tick(), every)
        });
    }

    /// The generation of the host's measurer, which a panel's Theme carries.
    pub(crate) fn measure_generation(&self) -> u64 {
        self.measurer.as_ref().map_or(0, |m| m.generation())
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
        let hosted = self
            .links
            .get_mut(&node)
            .filter(|linked| linked.is_alive())?
            .panel
            .as_mut()?;
        if hosted.panel.failed().is_none() {
            refresh(hosted, theme, view, watch);
        }
        Some(if hosted.panel.failed().is_some() {
            PanelFrame::Failed {
                plugin: &hosted.plugin,
            }
        } else {
            PanelFrame::Drawn {
                viewed: &hosted.cache.last,
                error: hosted.cache.error,
                version: hosted.cache.version,
            }
        })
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
    /// and, for a panel, of its Theme, View and Input messages apart from them (ADR 0034,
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
        self.hosted(node)
            .is_some_and(|hosted| hosted.panel.failed().is_some())
    }

    /// The panel side of the node `node`, while the graph holds it.
    fn hosted(&self, node: NodeId) -> Option<&HostedPanel> {
        let linked = self.links.get(&node).filter(|linked| linked.is_alive())?;
        linked.panel.as_ref()
    }

    /// Sends `event` to the panel `node`, in its pixels, and returns its answer. An answer with
    /// redraw makes the next frame ask for a View, and one with wake wakes the node for the
    /// next step. An error answer, or a failure, counts as an event the panel didn't use, and a
    /// failure asks for a redraw, so the notice shows. `None` if `node` isn't a panel.
    pub(crate) fn panel_input(&mut self, node: NodeId, event: Event) -> Option<Handled> {
        let hosted = self
            .links
            .get_mut(&node)
            .filter(|linked| linked.is_alive())?
            .panel
            .as_mut()?;
        if hosted.panel.failed().is_some() {
            return Some(Handled::default());
        }
        let handled = match hosted.panel.input(event) {
            Ok(handled) => handled,
            Err(error) => Handled {
                redraw: matches!(error, PanelCallError::Failed(_)),
                ..Handled::default()
            },
        };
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

/// Sends `hosted` a Theme if `theme` differs from the one it has, and asks for a View if its
/// last list may be stale, stopping the View at `watch` if the host has one.
fn refresh(hosted: &mut HostedPanel, theme: &PanelTheme, view: View, watch: Option<&ViewWatch>) {
    if hosted.themed.as_ref() != Some(theme) {
        // A Theme the plugin answers with an error fails only that message, and the host sends
        // the next one when the theme changes again rather than on every frame.
        let _sent = hosted.panel.theme(theme.values.clone());
        hosted.themed = Some(theme.clone());
        hosted.cache.invalidate();
    }
    if watch.is_some() && !hosted.watched {
        // Every View then stops at the first tick of the watch after its call starts.
        hosted.watched = hosted.panel.set_view_deadline(1).is_ok();
    }
    let updates = hosted.meter.updates();
    if hosted.panel.failed().is_some() || !hosted.cache.needs_view(&view, updates) {
        return;
    }
    let answer = {
        let _armed = watch.filter(|_| hosted.watched).map(ViewWatch::arm);
        hosted.panel.view(view)
    };
    hosted.cache.answered(view, updates, answer.ok());
}

/// A thread that calls `tick` every [`VIEW_DEADLINE`] while a View is armed, so the plugin
/// runtime stops a View that runs past it. It sleeps while nothing is armed, so an idle app
/// doesn't wake for it.
///
/// It ticks while it holds the lock that [`Armed`]'s drop takes, so once a View is disarmed no
/// tick meant for it can land on the next one.
#[derive(Debug)]
pub(crate) struct ViewWatch {
    shared: Arc<Watched>,
    /// The thread, which the drop waits for.
    thread: Option<JoinHandle<()>>,
}

#[derive(Debug, Default)]
struct Watched {
    state: Mutex<WatchState>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct WatchState {
    /// The View being watched, by a number each arm takes in turn.
    armed: Option<u64>,
    /// The number the next arm takes.
    next: u64,
    /// Whether the watch was dropped, so the thread ends.
    stopped: bool,
}

impl ViewWatch {
    /// Starts the thread, which calls `tick` every `every`, and at least every [`MIN_TICK`],
    /// while a View is armed, or returns `None` if it can't start.
    pub(crate) fn start(tick: impl Fn() + Send + 'static, every: Duration) -> Option<Self> {
        let every = every.max(MIN_TICK);
        let shared = Arc::new(Watched::default());
        let watched = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("achart-view-watch".into())
            .spawn(move || watch(&watched, &tick, every))
            .ok()?;
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Watches a View until the guard drops.
    pub(crate) fn arm(&self) -> Armed<'_> {
        let mut state = lock(&self.shared.state);
        let id = state.next;
        state.next = state.next.wrapping_add(1);
        state.armed = Some(id);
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
#[derive(Debug)]
pub(crate) struct Armed<'a>(&'a Watched);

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
fn watch(watched: &Watched, tick: &dyn Fn(), every: Duration) {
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
            tick();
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
mod tests;
