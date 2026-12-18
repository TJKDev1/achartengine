//! Title-bar marks and list for hidden panels whose plugins hold permissions (ADR 0064).
//!
//! A shell can hide any panel of a window by leaving it out of its `View` items, while the
//! panel's node keeps running. Every hidden panel whose plugin holds an approved permission gets
//! a mark in the host's title bar, drawn after every shell item so no shell drawing can cover
//! it, and clicking a mark opens the host's list of those panels and their permissions.

use achart_abi::panel::Cursor;
use achart_core::NodeId;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction, PointerEvent, TouchEvent,
    TouchPhase,
};
use achart_draw::text::{Measure, Run};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};
use achart_host::manifest::Permission;
use winit::dpi::PhysicalSize;

use crate::Host;
use crate::trust::describe;
use crate::windows::panels::{contains, pixels};
use crate::windows::{PlacedPanel, Routed, WindowKey, Windows};

/// The surface step the marks and their dropdown list resolve on, above panels and shell items.
const MARK_STEP: u8 = 2;

/// The heading of the host's dropdown listing hidden privileged panels.
const LIST_HEADING: &str = "Hidden panels with permissions";

/// A panel owned by a window that is currently hidden and whose plugin holds at least one
/// approved permission (ADR 0064).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HiddenPanel {
    /// The panel's node.
    pub node: NodeId,
    /// The plugin's id.
    pub plugin: String,
    /// The title from the panel's last View, or empty before its first View.
    pub title: String,
    /// The permissions the plugin holds, in the manifest's order.
    pub permissions: Vec<Permission>,
}

/// What a window keeps of its host-drawn title-bar marks for hidden privileged panels.
#[derive(Clone, Debug, Default)]
pub(crate) struct HiddenMarks {
    /// Each hidden privileged panel's mark badge in the window's pixels, from the last draw.
    marks: Vec<(NodeId, Rect)>,
    /// The open dropdown list's rectangle in the window's pixels, while open.
    list: Option<Rect>,
    /// Whether the user opened the list of hidden privileged panels.
    open: bool,
}

impl HiddenMarks {
    /// Clears marks and closes the list when no privileged panel is hidden.
    pub(crate) fn clear(&mut self) {
        self.marks.clear();
        self.list = None;
        self.open = false;
    }

    /// Drops marks for panels no longer owned by the window, closing the list if none remain.
    pub(crate) fn keep(&mut self, panels: &[NodeId]) {
        self.marks.retain(|&(node, _)| panels.contains(&node));
        if self.marks.is_empty() {
            self.clear();
        }
    }

    /// Drops marks for panels now shown in `shown`, closing the list if none remain.
    pub(crate) fn hide_only(&mut self, shown: &[PlacedPanel]) {
        self.marks
            .retain(|&(node, _)| !shown.iter().any(|placed| placed.node == node));
        if self.marks.is_empty() {
            self.clear();
        }
    }

    /// Whether the list of hidden privileged panels is currently open.
    pub(crate) const fn is_open(&self) -> bool {
        self.open
    }

    /// The mark rectangles drawn at the last frame, for tests and host chrome.
    #[cfg(test)]
    pub(crate) fn marks(&self) -> &[(NodeId, Rect)] {
        &self.marks
    }

    /// The open list's rectangle from the last frame, if open, for tests.
    #[cfg(test)]
    pub(crate) const fn list_rect(&self) -> Option<Rect> {
        self.list
    }

    /// Whether `point` lies on one of the title-bar marks.
    fn hit_mark(&self, point: Point) -> bool {
        self.marks.iter().any(|&(_, rect)| contains(rect, point))
    }

    /// Whether `point` lies inside the open list.
    fn in_list(&self, point: Point) -> bool {
        self.list.is_some_and(|rect| contains(rect, point))
    }
}

impl Windows {
    /// The panels owned by window `key` that are currently hidden and whose plugins hold at
    /// least one approved permission, in the window's panel order (ADR 0064).
    ///
    /// A panel placed off-screen or with zero area after clamping to the shell's content and
    /// title-bar areas counts as hidden. Empty if the window isn't open.
    #[must_use]
    pub fn hidden_privileged_panels(&self, host: &Host, key: WindowKey) -> Vec<HiddenPanel> {
        let Some(window) = self.open.get(&key) else {
            return Vec::new();
        };
        let shown = window.shown_panels();
        let mut hidden = Vec::new();
        for &node in &window.panels {
            if !host.is_panel(node) || shown.iter().any(|placed| placed.node == node) {
                continue;
            }
            let Some(plugin) = host
                .graph()
                .description(node)
                .map(|description| description.kind.clone())
            else {
                continue;
            };
            let Some(grants) = host.grants(&plugin) else {
                continue;
            };
            if grants.permissions().is_empty() {
                continue;
            }
            hidden.push(HiddenPanel {
                node,
                plugin,
                title: host.panel_title(node).unwrap_or_default().to_owned(),
                permissions: grants.permissions().to_vec(),
            });
        }
        hidden
    }

    /// Whether the host's list of hidden privileged panels is open in window `key`.
    #[must_use]
    pub fn hidden_panels_open(&self, key: WindowKey) -> bool {
        self.open
            .get(&key)
            .is_some_and(|window| window.panel_state.hidden_marks.is_open())
    }
}

/// Intercepts input meant for the host's title-bar marks or their open dropdown list, before
/// the shell, panels or charts see it. Returns `None` when the event goes on normally.
pub(crate) fn hidden_marks_input(
    state: &mut HiddenMarks,
    cursor: &mut Cursor,
    input: &Input,
) -> Option<Routed> {
    if state.marks.is_empty() {
        return None;
    }
    match input {
        Input::Pointer(event) => hidden_pointer_input(state, cursor, event),
        Input::Wheel(event) => (state.open || state.hit_mark(event.point)).then(|| consumed(false)),
        Input::Touch(event) => hidden_touch_input(state, event),
        Input::Key(KeyEvent {
            key: Key::Named(NamedKey::Escape),
            state: KeyState::Pressed,
            ..
        }) if state.open => {
            state.open = false;
            Some(consumed(true))
        }
        Input::Key(_) => None,
    }
}

fn hidden_pointer_input(
    state: &mut HiddenMarks,
    cursor: &mut Cursor,
    event: &PointerEvent,
) -> Option<Routed> {
    if event.action != PointerAction::Left && state.hit_mark(event.point) {
        *cursor = Cursor::Hand;
        let toggle = event.action == PointerAction::Pressed(Button::Primary);
        if toggle {
            state.open = !state.open;
        }
        return Some(consumed(toggle));
    }
    if !state.open {
        return None;
    }
    *cursor = Cursor::Arrow;
    match event.action {
        PointerAction::Pressed(_) => {
            let outside = !state.in_list(event.point);
            if outside {
                state.open = false;
            }
            Some(consumed(outside))
        }
        PointerAction::Moved | PointerAction::Released(_) | PointerAction::Left => {
            Some(consumed(false))
        }
    }
}

fn hidden_touch_input(state: &mut HiddenMarks, event: &TouchEvent) -> Option<Routed> {
    if state.hit_mark(event.point) {
        let toggle = event.phase == TouchPhase::Started;
        if toggle {
            state.open = !state.open;
        }
        return Some(consumed(toggle));
    }
    if !state.open {
        return None;
    }
    let close = event.phase == TouchPhase::Started && !state.in_list(event.point);
    if close {
        state.open = false;
    }
    Some(consumed(close))
}

const fn consumed(redraw: bool) -> Routed {
    Routed {
        redraw,
        used: true,
        paste: false,
    }
}

/// Draws one title-bar mark for each panel in `hidden`, and the list of all of them with their
/// permissions while `state` is open, after every shell item so no shell drawing covers them.
///
/// `reserved`, if `Some`, is a host title-bar control rectangle (such as the `Shells` entry)
/// that badges must stay strictly clear of.
pub(crate) fn draw_hidden_marks(
    hidden: &[HiddenPanel],
    (title_bar, size, reserved): (Option<Rect>, PhysicalSize<u32>, Option<Rect>),
    (theme, measure): (&Theme, &dyn Measure),
    state: &mut HiddenMarks,
) -> Vec<Command> {
    if hidden.is_empty() {
        state.clear();
        return Vec::new();
    }
    let metrics = Metrics::of(theme);
    let width = pixels(size.width);
    let height = pixels(size.height);
    let (strip_y, strip_h) = title_bar
        .map_or((0.0, metrics.badge_height + 2.0 * metrics.padding), |bar| {
            (bar.y, bar.height)
        });
    let mut commands = Vec::new();
    state.marks = draw_badges(
        hidden,
        (width, strip_y, strip_h, reserved),
        metrics,
        measure,
        &mut commands,
    );
    state.list = state.open.then(|| {
        let top = strip_y + strip_h + metrics.padding;
        draw_list(hidden, (width, top), metrics, measure, &mut commands)
    });
    theme.resolve_tokens(&mut commands, MARK_STEP);
    vec![Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        },
        commands,
    }]
}

#[derive(Clone, Copy)]
struct Metrics {
    font_size: f32,
    padding: f32,
    gap: f32,
    dot: f32,
    badge_height: f32,
}

impl Metrics {
    fn of(theme: &Theme) -> Self {
        let font_size = theme.length(LengthToken::TextSm);
        let padding = theme.length(LengthToken::SmallSpace);
        let gap = theme.length(LengthToken::SmallSpace);
        let dot = padding.max(4.0);
        Self {
            font_size,
            padding,
            gap,
            dot,
            badge_height: font_size + 2.0 * padding,
        }
    }
}

/// Places one mark badge per panel in `hidden`, right-aligned in the host's title-bar strip
/// and clear of any `reserved` host control, returning each panel's hit rectangle in `hidden`'s
/// order.
fn draw_badges(
    hidden: &[HiddenPanel],
    (window_width, strip_y, strip_h, reserved): (f32, f32, f32, Option<Rect>),
    metrics: Metrics,
    measure: &dyn Measure,
    commands: &mut Vec<Command>,
) -> Vec<(NodeId, Rect)> {
    let badge_y = strip_y + ((strip_h - metrics.badge_height) * 0.5).max(0.0);
    let max_badge_w = (window_width - 2.0 * metrics.padding).max(0.0);
    let mut right = window_width - metrics.padding;
    let mut skipped_reserved = false;
    let mut rects = Vec::with_capacity(hidden.len());
    // Lay out right-to-left from the right edge of the host title bar, then reverse so `marks`
    // stays in `hidden`'s order.
    for panel in hidden.iter().rev() {
        let label = badge_label(panel);
        let measured = measure.measure(&run(label, metrics.font_size));
        let mut badge_w =
            (metrics.padding + metrics.dot + metrics.gap + measured.advance + metrics.padding)
                .min(max_badge_w);
        if !skipped_reserved
            && let Some(res) = reserved
            && right - badge_w < res.x + res.width + metrics.gap
        {
            skipped_reserved = true;
            right = (res.x - metrics.gap).max(0.0);
            badge_w = badge_w.min(right);
        }
        let x = (right - badge_w).max(0.0);
        let rect = Rect {
            x,
            y: badge_y,
            width: badge_w,
            height: metrics.badge_height,
        };
        draw_badge(rect, label, measured.ascent, metrics, commands);
        rects.push((panel.node, rect));
        right = x - metrics.gap;
    }
    rects.reverse();
    rects
}

fn draw_badge(rect: Rect, label: &str, ascent: f32, metrics: Metrics, commands: &mut Vec<Command>) {
    commands.push(Command::FillRects {
        color: Paint::Surface(0),
        rects: vec![rect],
    });
    commands.push(Command::StrokeRects {
        stroke: Stroke {
            color: ColorToken::Warning.into(),
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::SOLID,
        },
        rects: vec![rect],
    });
    let dot_rect = Rect {
        x: rect.x + metrics.padding,
        y: rect.y + (rect.height - metrics.dot) * 0.5,
        width: metrics.dot,
        height: metrics.dot,
    };
    commands.push(Command::FillRects {
        color: ColorToken::Warning.into(),
        rects: vec![dot_rect],
    });
    let origin = Point::new(
        dot_rect.x + metrics.dot + metrics.gap,
        rect.y + metrics.padding + ascent,
    );
    commands.push(Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect,
        commands: vec![text_cmd(label, origin, metrics.font_size, ColorToken::Text)],
    });
}

/// One row of text in the hidden-panels dropdown list.
struct ListLine {
    text: String,
    color: ColorToken,
    indent: f32,
}

/// A measured row ready to position inside the dropdown list.
struct MeasuredLine {
    line: ListLine,
    ascent: f32,
}

/// Draws the dropdown listing every panel in `hidden` and its approved permissions.
fn draw_list(
    hidden: &[HiddenPanel],
    (window_width, top): (f32, f32),
    metrics: Metrics,
    measure: &dyn Measure,
    commands: &mut Vec<Command>,
) -> Rect {
    let (measured_lines, max_width) = measure_lines(list_lines(hidden), metrics, measure);
    let pad = metrics.padding * 2.0;
    let list_w = (max_width + 2.0 * pad).min((window_width - 2.0 * metrics.padding).max(0.0));
    let line_h = metrics.font_size + metrics.padding;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a window holds far fewer than 2^24 hidden panel lines, which an f32 counts exactly"
    )]
    let count = measured_lines.len() as f32;
    let list_h = count * line_h + 2.0 * pad;
    let x = (window_width - metrics.padding - list_w).max(metrics.padding);
    let rect = Rect {
        x,
        y: top,
        width: list_w,
        height: list_h,
    };
    commands.push(Command::FillRects {
        color: Paint::Surface(0),
        rects: vec![rect],
    });
    commands.push(Command::StrokeRects {
        stroke: Stroke {
            color: ColorToken::Border.into(),
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::SOLID,
        },
        rects: vec![rect],
    });
    let mut y = top + pad;
    let mut text_commands = Vec::with_capacity(measured_lines.len());
    for MeasuredLine { line, ascent } in measured_lines {
        let origin = Point::new(x + pad + line.indent * metrics.gap, y + ascent);
        text_commands.push(text_cmd(&line.text, origin, metrics.font_size, line.color));
        y += line_h;
    }
    commands.push(Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect,
        commands: text_commands,
    });
    rect
}

fn measure_lines(
    lines: Vec<ListLine>,
    metrics: Metrics,
    measure: &dyn Measure,
) -> (Vec<MeasuredLine>, f32) {
    let mut max_width: f32 = 0.0;
    let mut measured_lines = Vec::with_capacity(lines.len());
    for line in lines {
        let measured = measure.measure(&run(&line.text, metrics.font_size));
        let line_w = line.indent * metrics.gap + measured.advance;
        max_width = max_width.max(line_w);
        measured_lines.push(MeasuredLine {
            line,
            ascent: measured.ascent,
        });
    }
    (measured_lines, max_width)
}

/// The lines shown in the hidden panels dropdown: heading, then each panel and its permissions.
fn list_lines(hidden: &[HiddenPanel]) -> Vec<ListLine> {
    let mut lines = vec![ListLine {
        text: LIST_HEADING.to_owned(),
        color: ColorToken::Warning,
        indent: 0.0,
    }];
    for panel in hidden {
        let heading = if panel.title.is_empty() {
            panel.plugin.clone()
        } else {
            format!("{} ({})", panel.title, panel.plugin)
        };
        lines.push(ListLine {
            text: heading,
            color: ColorToken::Text,
            indent: 0.0,
        });
        for permission in &panel.permissions {
            lines.push(ListLine {
                text: describe(permission).summary,
                color: ColorToken::TextMuted,
                indent: 2.0,
            });
        }
    }
    lines
}

fn badge_label(panel: &HiddenPanel) -> &str {
    if panel.title.is_empty() {
        &panel.plugin
    } else {
        &panel.title
    }
}

fn run(content: &str, size: f32) -> Run<'_> {
    Run {
        content,
        size,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

fn text_cmd(content: &str, origin: Point, size: f32, color: ColorToken) -> Command {
    Command::Text {
        origin,
        content: content.into(),
        size: Length::Pixels(size),
        color: color.into(),
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}
