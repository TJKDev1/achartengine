//! The page of one plugin, which takes the list's place in the card: what the plugin says about
//! itself, what it may do, and what it logged (#921).
//!
//! The plugin wrote its name, author and description. The page shows the last two behind a bar
//! under "Plugin says", in one row, so the words never show without the label. The rest of the
//! page is the app's.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers, NamedKey, WheelEvent};
use achart_draw::theme::ColorToken;
use achart_host::{LogAuthor, LogLevel, Logs, NumberedLine, StopReason};
use achart_ui::{Axis, Gap, Icon, Stack, TextStyle, Widget};
use achart_view::{Clock, ClockPrecision, ControlId, Locale, TimeParts, ZoneOffsets};

use crate::PrimaryModifier;

use super::super::describe::{PermissionText, describe_briefly};
use super::super::layout::{
    ButtonKind, LogAt, LogRow, Panel, Screen, Tone, contains, scroll_by, wheel_pixels,
};
use super::bundled::{self, Confirming, button, line, stacked};
use super::{
    BundledRow, BundledState, CLOSE, Hovered, ManagerRequest, ManagerResponse, ManagerRow,
    ManagerWindow, PluginManager, RowState,
};

pub(super) const BACK: ControlId = ControlId(10);
pub(super) const REVIEW: ControlId = ControlId(11);
pub(super) const COPY: ControlId = ControlId(12);
/// The page's Remove or Restore.
pub(super) const ACT: ControlId = ControlId(13);

/// Which of the manager's two lists a plugin is in. An installed plugin can have the id of a
/// bundled one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Bundled,
    Installed,
}

/// How far a copy of the page's log has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LogCopy {
    /// The user hasn't asked for a copy of the log as it is now.
    NotAsked,
    /// The manager asked the app for a copy, and hasn't heard that it worked.
    Asked,
    /// The app has copied the log as it is now.
    Done,
}

/// The page that is open.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Page {
    /// Which list the plugin is in.
    pub(super) group: Group,
    /// The plugin's id.
    pub(super) plugin: String,
    /// How far the page has scrolled, in pixels.
    pub(super) scroll: f32,
    /// Where the log box has scrolled to, or `None` while it follows the newest line.
    log_at: Option<LogAt>,
    /// How far up from there the next draw moves it, in pixels.
    log_by: f32,
    /// The plugin's log, or `None` until the app gives it one.
    log: Option<PageLog>,
    /// How far a copy of the log has come, which the Copy button says.
    copy: LogCopy,
    /// Whether a key opened it and no click followed, so the list has the keyboard again once it
    /// closes.
    pub(super) by_key: bool,
}

/// A plugin's log as its page shows it.
#[derive(Clone, Debug, PartialEq)]
struct PageLog {
    /// The number of its newest line, or `None` if it has no lines.
    newest: Option<u64>,
    /// The zone its times are in.
    zone: ZoneOffsets,
    /// Its lines, oldest first.
    rows: Vec<LogRow>,
}

/// The plugin of the page, as its row in the list gives it.
#[derive(Clone, Copy)]
enum PluginRow<'a> {
    Bundled(&'a BundledRow),
    Installed(&'a ManagerRow),
}

/// What the page's top says about the plugin.
struct About<'a> {
    name: &'a str,
    /// Where it comes from and its version, such as "Installed · 2.3.1".
    origin: String,
    /// The page's button, or `None` while a question stands in for it.
    action: Option<&'static str>,
}

impl PluginManager {
    /// The id of the plugin whose page is open, if one is.
    #[must_use]
    pub fn shown_plugin(&self) -> Option<&str> {
        self.page.as_ref().map(|page| page.plugin.as_str())
    }

    /// Opens the page of `plugin`, as a click on its name does, or returns `false` if the manager
    /// doesn't list it. If a bundled and an installed plugin both have the id, it is the bundled
    /// one's page.
    ///
    /// After a permission prompt an app needs no call to go back to the page: it keeps the manager,
    /// whose page stays open, and gives it the new rows with
    /// [`set_installed`](Self::set_installed).
    pub fn show_plugin(&mut self, plugin: &str) -> bool {
        self.open_page(Group::Bundled, plugin) || self.open_page(Group::Installed, plugin)
    }

    /// Opens the page of the plugin of `group` with the id `plugin`, if there is one, and returns
    /// whether there is.
    pub(super) fn open_page(&mut self, group: Group, plugin: &str) -> bool {
        if self.row_of(group, plugin).is_none() {
            return false;
        }
        self.confirming = None;
        self.asked_from = None;
        let by_key = self.focus.take().is_some();
        self.page = Some(Page {
            group,
            plugin: plugin.to_owned(),
            scroll: 0.0,
            log_at: None,
            log_by: 0.0,
            log: None,
            copy: LogCopy::NotAsked,
            by_key,
        });
        true
    }

    /// Reads from `logs`, such as [`Host::logs`](crate::Host::logs), which of the plugins the host
    /// stopped and why, and the log of the one whose page is open, with times in `zone`. Returns
    /// whether the manager changed, so the window should draw it again.
    ///
    /// An app calls it once it has made the manager, after each [`input`](Self::input) that asks
    /// for a redraw, since that may have opened a page, and after each step of the host while the
    /// manager is open. A page has no "Log" until the first call. When there is nothing new the
    /// call reads no lines.
    ///
    /// Logs go by id. For an installed plugin with the id of a bundled one the manager shows
    /// neither a log nor a stop, since they may be the bundled one's.
    pub fn read_log(&mut self, logs: &Logs, zone: &ZoneOffsets) -> bool {
        let bundled = self.bundled.iter().map(|row| &row.id);
        let ids = bundled.chain(self.rows.iter().map(|row| &row.id));
        let stops = ids.filter_map(|id| Some((id.clone(), logs.stopped(id)?.reason)));
        let stops: BTreeMap<String, StopReason> = stops.collect();
        let stops_changed = self.stops != stops;
        self.stops = stops;
        self.read_page_log(logs, zone) || stops_changed
    }

    /// Reads the open page's log from `logs`, and returns whether it changed.
    fn read_page_log(&mut self, logs: &Logs, zone: &ZoneOffsets) -> bool {
        let Some(page) = &mut self.page else {
            return false;
        };
        if page.group == Group::Installed && self.bundled.iter().any(|row| row.id == page.plugin) {
            return false;
        }
        let newest = logs.newest_plugin_line(&page.plugin);
        if page
            .log
            .as_ref()
            .is_some_and(|log| log.newest == newest && log.zone == *zone)
        {
            return false;
        }
        let lines = logs.numbered_plugin_lines(&page.plugin);
        let locale = Locale {
            clock: Clock::TwentyFourHour,
            ..Locale::default()
        };
        let rows = lines
            .into_iter()
            .map(|line| log_row(line, &locale, zone))
            .collect();
        page.log = Some(PageLog {
            newest,
            zone: zone.clone(),
            rows,
        });
        page.copy = LogCopy::NotAsked;
        true
    }

    /// Closes the page if the manager no longer lists its plugin.
    pub(super) fn drop_stale_page(&mut self) {
        if self
            .page
            .as_ref()
            .is_some_and(|page| self.row_of(page.group, &page.plugin).is_none())
        {
            self.page = None;
        }
    }

    fn row_of(&self, group: Group, plugin: &str) -> Option<PluginRow<'_>> {
        match group {
            Group::Bundled => {
                let row = self.bundled.iter().find(|row| row.id == plugin);
                row.map(PluginRow::Bundled)
            }
            Group::Installed => {
                let row = self.rows.iter().find(|row| row.id == plugin);
                row.map(PluginRow::Installed)
            }
        }
    }

    /// Why the host stopped the plugin of `group` with the id `plugin`, if it did. A stop goes by
    /// id, so it says nothing about an installed plugin with the id of a bundled one.
    pub(super) fn stop_of(&self, group: Group, plugin: &str) -> Option<StopReason> {
        if group == Group::Installed && self.bundled.iter().any(|row| row.id == plugin) {
            return None;
        }
        self.stops.get(plugin).copied()
    }

    /// Scrolls the log box if the pointer is over it and it has more in that direction, or else
    /// the page, by the wheel's `event`. Returns whether anything moved, or `None` if no page is
    /// open.
    pub(super) fn scroll_page(
        &mut self,
        event: &WheelEvent,
        window: ManagerWindow<'_>,
    ) -> Option<bool> {
        let (point, delta) = (event.point, event.delta);
        let screen = self.draw(window.theme, window.size, window.measure);
        let page = self.page.as_mut()?;
        if let Some(log) = screen.log.filter(|log| contains(log.rect, point)) {
            // The draw finds which line that is, since only it knows how tall they are.
            page.log_by = wheel_pixels(delta);
            let placed = self.draw(window.theme, window.size, window.measure).log;
            let after = placed.map_or(log.at, |placed| placed.at);
            let page = self.page.as_mut()?;
            page.log_by = 0.0;
            page.log_at = after;
            if after != log.at {
                return Some(true);
            }
        }
        let page = self.page.as_mut()?;
        Some(scroll_by(&mut page.scroll, delta, screen.max_scroll))
    }

    /// What key `event` does on the page while no question is open: Escape and the left arrow go
    /// back to the list, and the copy chord copies the log.
    pub(super) fn page_key(&mut self, event: &KeyEvent) -> ManagerResponse {
        if event.state != KeyState::Pressed {
            return ManagerResponse::default();
        }
        match &event.key {
            Key::Named(NamedKey::Escape | NamedKey::ArrowLeft) => self.leave_page(),
            Key::Named(_) | Key::Character(_) | Key::Other => self.copy_chord(event),
        }
    }

    /// Copies the log if `event` is the platform's copy chord, by the key's letter on a layout
    /// without modifiers, as in a text field.
    fn copy_chord(&mut self, event: &KeyEvent) -> ManagerResponse {
        match &event.unmodified {
            Key::Character(letter)
                if letter.eq_ignore_ascii_case("c") && is_primary(event.modifiers) =>
            {
                self.copy_log()
            }
            Key::Named(_) | Key::Character(_) | Key::Other => ManagerResponse::default(),
        }
    }

    /// Goes back to the list, which is where it was, with the keyboard on the plugin's row.
    pub(super) fn leave_page(&mut self) -> ManagerResponse {
        self.confirming = None;
        self.focus_shown_plugin();
        self.page = None;
        redrawn()
    }

    /// What a click on `control` does if it is one of the page's own controls.
    pub(super) fn click_page(&mut self, control: ControlId) -> Option<ManagerResponse> {
        match control {
            BACK => Some(self.leave_page()),
            COPY => Some(self.copy_log()),
            REVIEW => {
                let id = self.page.as_ref()?.plugin.clone();
                Some(asked(ManagerRequest::Review(id)))
            }
            ACT => {
                let page = self.page.as_ref()?;
                let id = page.plugin.clone();
                match self.row_of(page.group, &id)? {
                    PluginRow::Bundled(row) => {
                        let (state, confirm) = (row.state, row.confirm);
                        Some(self.act_on_bundled(id, state, confirm))
                    }
                    PluginRow::Installed(_) => Some(asked(ManagerRequest::Remove(id))),
                }
            }
            _ => None,
        }
    }

    /// Makes the page's Copy button say "Copied", once the app has carried out
    /// [`ManagerRequest::Copy`].
    ///
    /// Call it only if the copy worked; otherwise the button keeps saying "Copy". Call it while
    /// handling the request, since that response already asks for a redraw. After a later call the
    /// app has to redraw the window itself.
    ///
    /// The button says "Copy" again when the log or the time zone changes, the user presses it
    /// again, or the page closes. The call does nothing unless the page that is open still waits for
    /// a copy it asked for.
    pub fn log_copied(&mut self) {
        if let Some(page) = &mut self.page
            && page.copy == LogCopy::Asked
        {
            page.copy = LogCopy::Done;
        }
    }

    /// Asks the app to copy the page's log, if there is one.
    pub(super) fn copy_log(&mut self) -> ManagerResponse {
        let Some(text) = self.log_text() else {
            return ManagerResponse::default();
        };
        if let Some(page) = &mut self.page {
            page.copy = LogCopy::Asked;
        }
        asked(ManagerRequest::Copy(text))
    }

    /// The page's log as text: the plugin's name, version and id, then a line for each of the
    /// log's.
    fn log_text(&self) -> Option<String> {
        let page = self.page.as_ref()?;
        let log = page.log.as_ref().filter(|log| !log.rows.is_empty())?;
        let (name, version) = match self.row_of(page.group, &page.plugin)? {
            PluginRow::Bundled(row) => (row.name.as_str(), row.version.as_str()),
            PluginRow::Installed(row) => match &row.state {
                RowState::Ready { name, version, .. } => (name.as_str(), version.as_str()),
                RowState::Unreadable(_) => (row.id.as_str(), ""),
            },
        };
        let mut text = format!("{name} {version} ({})\n", page.plugin);
        for row in &log.rows {
            for part in [row.time.as_str(), row.word] {
                if !part.is_empty() {
                    let _written = write!(text, "{part} ");
                }
            }
            let _written = writeln!(text, "{}", row.message);
        }
        Some(text)
    }

    /// Draws `page`, with what the pointer is over as `hovered` says.
    pub(super) fn draw_page(
        &self,
        page: &Page,
        window: ManagerWindow<'_>,
        hovered: Hovered,
    ) -> Screen {
        let mut panel = self.card(window, page.scroll, hovered.control);
        panel.heading_after_back(
            (BACK, "Back to the list", ButtonKind::Back),
            "Plugins",
            &[(CLOSE, "Close", ButtonKind::Close)],
        );
        panel.drop_idle_footer();
        let stopped = self.stop_of(page.group, &page.plugin);
        match self.row_of(page.group, &page.plugin) {
            Some(PluginRow::Bundled(row)) => {
                draw_bundled(&mut panel, row, stopped, self.confirming.as_ref());
            }
            Some(PluginRow::Installed(row)) => {
                let is_copy = self.bundled.iter().any(|bundled| bundled.id == row.id);
                draw_installed(&mut panel, row, (stopped, is_copy));
            }
            None => {}
        }
        if let Some(log) = &page.log {
            draw_log(&mut panel, page, &log.rows);
        }
        panel.gap();
        panel.finish(&[])
    }
}

/// The section with the plugin's log, `rows`.
fn draw_log(panel: &mut Panel<'_>, page: &Page, rows: &[LogRow]) {
    let copy = if page.copy == LogCopy::Done {
        "Copied"
    } else {
        "Copy"
    };
    let copy = (COPY, copy, ButtonKind::Secondary);
    panel.section_with_button("Log", (!rows.is_empty()).then_some(copy));
    panel.small_gap();
    if rows.is_empty() {
        panel.text("Nothing logged", Tone::Muted);
    } else {
        panel.log(rows, page.log_at, page.log_by);
    }
}

fn draw_bundled(
    panel: &mut Panel<'_>,
    row: &BundledRow,
    stopped: Option<StopReason>,
    confirming: Option<&Confirming>,
) {
    let confirming = confirming.filter(|confirming| confirming.id == row.id);
    let (origin, action) = match row.state {
        BundledState::Loaded => ("Built in", "Remove"),
        BundledState::Removed => ("Removed", "Restore"),
    };
    let about = About {
        name: &row.name,
        origin: format!("{origin} · {}", row.version),
        action: confirming.is_none().then_some(action),
    };
    draw_about(panel, &about);
    if let Some(confirming) = confirming {
        let start = panel.row_count();
        bundled::draw_question(panel, row, confirming);
        panel.question(start);
    }
    draw_stop(panel, stopped);
    panel.section_with_button("Permissions", None);
    let granted: Vec<_> = row.granted.iter().map(describe_briefly).collect();
    draw_permissions(panel, &granted);
}

/// The page of an installed plugin that the host stopped if `stopped`. If it `is_copy`, a bundled
/// plugin has its id and runs under it.
fn draw_installed(
    panel: &mut Panel<'_>,
    row: &ManagerRow,
    (stopped, is_copy): (Option<StopReason>, bool),
) {
    let about = |name, origin| About {
        name,
        origin,
        action: Some("Remove"),
    };
    let RowState::Ready {
        name,
        version,
        author,
        summary,
        ..
    } = &row.state
    else {
        draw_about(panel, &about(&row.id, "Installed".to_owned()));
        if let RowState::Unreadable(reason) = &row.state {
            panel.small_gap();
            panel.text(&format!("Doesn't load: {reason}"), Tone::Warning);
        }
        return;
    };
    draw_about(panel, &about(name, format!("Installed · {version}")));
    panel.id(&row.id);
    draw_stop(panel, stopped);
    draw_claims(panel, author.as_deref(), summary.as_deref());
    draw_installed_permissions(panel, &row.state, is_copy);
}

/// What an installed plugin in `state` may do and what it asks for, with Review unless it
/// `is_copy`: a review would change what the bundled plugin with its id may do.
fn draw_installed_permissions(panel: &mut Panel<'_>, state: &RowState, is_copy: bool) {
    let RowState::Ready {
        granted,
        newly_asked,
        decided,
        paper_only,
        ..
    } = state
    else {
        return;
    };
    let asks = !newly_asked.is_empty();
    let kind = if asks {
        ButtonKind::Primary
    } else {
        ButtonKind::Secondary
    };
    let review = (REVIEW, "Review…", kind);
    let can_review = !is_copy && (asks || !granted.is_empty());
    panel.section_with_button("Permissions", can_review.then_some(review));
    if asks {
        let title = if *decided {
            "Asks for more"
        } else {
            "Not reviewed. It asks to:"
        };
        draw_asks(panel, title, newly_asked);
    }
    if *paper_only {
        panel.text(
            "It asked for live orders. You allowed paper ones only.",
            Tone::Normal,
        );
        panel.small_gap();
    }
    if *decided || !asks {
        draw_permissions(panel, granted);
    }
}

/// The top of the page: the plugin's name with the page's button, and a line under it.
fn draw_about(panel: &mut Panel<'_>, about: &About<'_>) {
    let mut children = vec![
        Widget::styled(about.name.to_owned(), TextStyle::Title),
        Widget::Fill,
    ];
    let mut ids = Vec::new();
    if let Some(action) = about.action {
        children.push(button(1, ACT, action, achart_ui::ButtonKind::Secondary));
        ids.push(ACT);
    }
    panel.gap();
    panel.clipped_row(&line(children), &ids);
    panel.text(&about.origin, Tone::Muted);
}

/// Says that the host stopped the plugin and why, if it did.
fn draw_stop(panel: &mut Panel<'_>, stopped: Option<StopReason>) {
    let Some(reason) = stopped else {
        return;
    };
    let words = Widget::Stack(Stack {
        axis: Axis::Row,
        gap: Gap::Small,
        padding: Gap::None,
        children: vec![
            Widget::styled("Stopped", TextStyle::Strong),
            Widget::styled(format!("· {}", stop_words(reason)), TextStyle::Body),
        ],
    });
    let tree = line(vec![Widget::icon(Icon::WARNING, TextStyle::Warning), words]);
    panel.gap();
    let start = panel.row_count();
    panel.start_block();
    panel.gap();
    panel.custom_row(&tree, &[]);
    panel.band(start, None, ColorToken::Danger);
    panel.end_block();
    panel.gap();
}

/// Why the host stopped a plugin, as the manager writes it: "Ran too long".
pub(super) fn stop_words(reason: StopReason) -> &'static str {
    match reason {
        StopReason::RanTooLong => "Ran too long",
        StopReason::OutOfMemory => "Ran out of memory",
        StopReason::Crashed => "Crashed",
    }
}

/// Lists what the plugin asks for and may not do yet, under `title` and behind a bar.
fn draw_asks(panel: &mut Panel<'_>, title: &'static str, asked: &[PermissionText]) {
    panel.gap();
    let start = panel.row_count();
    panel.start_block();
    panel.custom_row(&Widget::styled(title, TextStyle::Strong), &[]);
    draw_permissions(panel, asked);
    panel.band(start, None, ColorToken::Warning);
    panel.end_block();
    panel.gap();
    panel.gap();
}

/// What the plugin says about itself, behind a bar and under the label "Plugin says". The label
/// and the plugin's words are one row, which the panel draws whole or not at all.
fn draw_claims(panel: &mut Panel<'_>, author: Option<&str>, summary: Option<&str>) {
    panel.gap();
    if author.is_none() && summary.is_none() {
        panel.text("No author given", Tone::Muted);
        return;
    }
    let mut said = vec![Widget::styled("Plugin says", TextStyle::Small)];
    if let Some(summary) = summary {
        said.push(Widget::styled(summary.to_owned(), TextStyle::Body));
    }
    said.push(match author {
        Some(author) => Widget::styled(format!("By {author}"), TextStyle::Body),
        None => Widget::styled("No author given", TextStyle::Small),
    });
    let start = panel.row_count();
    panel.start_block();
    panel.gap();
    panel.clipped_row(&stacked(said), &[]);
    panel.band(start, None, ColorToken::Border);
    panel.end_block();
    panel.gap();
}

/// Lists `permissions` with the lines under each, or says that there are none.
fn draw_permissions(panel: &mut Panel<'_>, permissions: &[PermissionText]) {
    panel.small_gap();
    if permissions.is_empty() {
        panel.text("No permissions", Tone::Muted);
    }
    for permission in permissions {
        panel.text(&permission.summary, Tone::Normal);
        for detail in &permission.details {
            panel.sub_name(detail);
        }
        panel.small_gap();
    }
}

/// `line` as the log box shows it, with its time in `zone` as `locale` writes it.
fn log_row(line: NumberedLine, locale: &Locale, zone: &ZoneOffsets) -> LogRow {
    let NumberedLine { number, line } = line;
    let clock = TimeParts::Clock(ClockPrecision::Second);
    let time = line
        .written_at
        .map(|at| locale.time(at, zone, clock))
        .unwrap_or_default();
    let from_app = line.author == LogAuthor::Host;
    let (word, ink) = match line.level {
        LogLevel::Error => ("Error", ColorToken::DownText),
        LogLevel::Warn => ("Warn", ColorToken::Warning),
        LogLevel::Info => ("Info", ColorToken::TextMuted),
        LogLevel::Debug => ("Debug", ColorToken::TextMuted),
        LogLevel::Trace => ("Trace", ColorToken::TextMuted),
    };
    LogRow {
        number,
        time,
        word: if from_app { "App" } else { word },
        ink: if from_app { ColorToken::Text } else { ink },
        message: line.message,
        from_app,
    }
}

/// Whether `modifiers` are the platform's own for copying, alone.
fn is_primary(modifiers: Modifiers) -> bool {
    modifiers
        == match PrimaryModifier::of_this_platform() {
            PrimaryModifier::Control => Modifiers::CONTROL,
            PrimaryModifier::Meta => Modifiers::META,
        }
}

fn redrawn() -> ManagerResponse {
    ManagerResponse {
        redraw: true,
        request: None,
    }
}

fn asked(request: ManagerRequest) -> ManagerResponse {
    ManagerResponse {
        redraw: true,
        request: Some(request),
    }
}

#[cfg(test)]
mod tests;
