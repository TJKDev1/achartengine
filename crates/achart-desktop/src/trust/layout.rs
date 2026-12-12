//! The plain layout the trust screens share: a panel with a column of text and toggles that
//! scrolls, over a row of buttons that doesn't.

use achart_draw::input::WheelDelta;
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_view::{ControlId, HitShape, Shape, Target, hit_test};

use crate::PhysicalSize;

/// The widest a panel gets, in pixels.
const MAX_PANEL_WIDTH: f32 = 640.0;
/// How wide a character of the built-in font is on average, as a share of the font size. The
/// frontend shapes text and the draw list can't measure it, so the layout wraps lines and sizes
/// buttons by this estimate. Inter's average is about 0.55; the extra keeps text inside.
const CHAR_WIDTH: f32 = 0.6;
/// How many pixels a notch of the mouse wheel scrolls.
const PIXELS_PER_LINE: f32 = 40.0;
/// The height of a line of text, as a multiple of its font size.
const LINE_HEIGHT: f32 = 1.5;

/// A trust screen as drawn: its draw commands and the controls a click can hit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    /// What to draw, over whatever the app drew before.
    pub commands: Vec<Command>,
    /// Each control's shape, with a [`Target::Control`] that the screen's model knows.
    pub controls: Vec<HitShape>,
    /// How far the column of text can scroll, in pixels: 0 when it fits.
    pub max_scroll: f32,
}

impl Screen {
    /// The control under `point`, if any. A press must land on the control, with no tolerance,
    /// so a near miss doesn't approve anything.
    #[must_use]
    pub fn control_at(&self, point: Point) -> Option<ControlId> {
        match hit_test(&self.controls, point, 0.0)?.target {
            Target::Control(id) => Some(id),
            Target::Series { .. } | Target::Drawing(_) | Target::Handle { .. } => None,
        }
    }
}

/// How a line of text reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Body text.
    Normal,
    /// Secondary text, such as a permission's details.
    Muted,
    /// Something the user should stop and read, such as live orders.
    Warning,
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    /// Filled with the accent colour.
    Primary,
    /// Outlined.
    Secondary,
}

/// Builds a [`Screen`]: a panel centred in the window, a column that scrolls by `scroll`
/// pixels, and buttons at the bottom.
pub(crate) struct Panel<'t> {
    theme: &'t Theme,
    /// The column's left edge and width.
    left: f32,
    width: f32,
    /// The part of the window the column shows; rows outside it aren't drawn.
    top: f32,
    bottom: f32,
    /// Where the next row starts, as if the column didn't scroll.
    next: f32,
    scroll: f32,
    /// The panel's outside edges, drawn under everything else.
    frame: Rect,
    /// Whether a row is taller than the column, a row of buttons is wider than it, or a screen
    /// that can't scroll has a column that doesn't fit, so the user can't see all of it.
    too_small: bool,
    commands: Vec<Command>,
    controls: Vec<HitShape>,
}

impl<'t> Panel<'t> {
    /// A panel in a window of `size`, whose column has scrolled `scroll` pixels down.
    pub(crate) fn new(theme: &'t Theme, size: PhysicalSize<u32>, scroll: f32) -> Self {
        let margin = theme.length(LengthToken::LargeSpace);
        let padding = theme.length(LengthToken::LargeSpace);
        // Window sizes are far below where `f32` loses whole pixels.
        #[expect(clippy::cast_precision_loss, reason = "window sizes fit in f32")]
        let (window_width, window_height) = (size.width as f32, size.height as f32);
        let width = (window_width - 2.0 * margin).clamp(0.0, MAX_PANEL_WIDTH);
        let height = (window_height - 2.0 * margin).max(0.0);
        let panel = Rect {
            x: (window_width - width) / 2.0,
            y: margin,
            width,
            height,
        };
        let footer = button_height(theme) + 2.0 * padding;
        let top = panel.y + padding;
        Self {
            theme,
            left: panel.x + padding,
            width: (width - 2.0 * padding).max(0.0),
            top,
            bottom: (panel.y + height - footer).max(top),
            next: top,
            scroll: scroll.max(0.0),
            frame: panel,
            too_small: false,
            commands: Vec::new(),
            controls: Vec::new(),
        }
    }

    /// A heading, in the large text size.
    pub(crate) fn heading(&mut self, text: &str) {
        let size = LengthToken::TextXl;
        for line in wrap(text, self.chars_per_line(size)) {
            self.text_row(line, size, ColorToken::Text);
        }
    }

    /// A paragraph, wrapped to the column's width.
    pub(crate) fn text(&mut self, text: &str, tone: Tone) {
        let color = match tone {
            Tone::Normal => ColorToken::Text,
            Tone::Muted => ColorToken::TextMuted,
            // The market's down colour as text, which reaches 4.5 to 1 where `color.down` only
            // reaches 3.
            Tone::Warning => ColorToken::DownText,
        };
        let size = LengthToken::TextMd;
        for line in wrap(text, self.chars_per_line(size)) {
            self.text_row(line, size, color);
        }
    }

    /// A paragraph indented under a toggle or a heading.
    pub(crate) fn detail(&mut self, text: &str) {
        let indent = self.indent();
        self.left += indent;
        self.width -= indent;
        self.text(text, Tone::Muted);
        self.left -= indent;
        self.width += indent;
    }

    /// A row the user clicks to change a choice: a box, filled when `on`, then `label`, and
    /// `state` in words at the right, so the choice doesn't rest on colour alone.
    pub(crate) fn toggle(&mut self, id: ControlId, on: bool, label: &str, state: &str) {
        let size = LengthToken::TextMd;
        let text_size = self.theme.length(size);
        let indent = self.indent();
        let state_width = text_width(state, text_size);
        let label_chars = chars_that_fit(self.width - indent - state_width, text_size);
        let lines = wrap(label, label_chars);
        let row_height = line_height(self.theme, size) * as_f32(lines.len());
        let Some(row_top) = self.place(row_height) else {
            return;
        };
        let box_size = text_size;
        let box_rect = Rect {
            x: self.left,
            y: row_top + (line_height(self.theme, size) - box_size) / 2.0,
            width: box_size,
            height: box_size,
        };
        if on {
            self.commands.push(fill(box_rect, ColorToken::Accent));
        }
        self.commands.push(outline(box_rect, ColorToken::Border));
        for (index, line) in lines.into_iter().enumerate() {
            let line_top = row_top + line_height(self.theme, size) * as_f32(index);
            self.commands.push(self.text_at(
                Point::new(self.left + indent, line_top),
                line,
                size,
                ColorToken::Text,
            ));
        }
        self.commands.push(self.text_at(
            Point::new(self.left + self.width - state_width, row_top),
            state.into(),
            size,
            ColorToken::TextMuted,
        ));
        self.controls.push(control(
            id,
            Rect {
                x: self.left,
                y: row_top,
                width: self.width,
                height: row_height,
            },
        ));
    }

    /// A row of `buttons` in the column, from its left edge.
    pub(crate) fn buttons(&mut self, buttons: &[(ControlId, &str, ButtonKind)]) {
        let space = self.theme.length(LengthToken::MediumSpace);
        self.fit_buttons(buttons);
        let Some(top) = self.place(button_height(self.theme) + space) else {
            return;
        };
        let mut left = self.left;
        for &(id, label, kind) in buttons {
            let width = button_width(self.theme, label);
            self.button(
                id,
                label,
                kind,
                Rect {
                    x: left,
                    y: top + space,
                    width,
                    height: button_height(self.theme),
                },
            );
            left += width + space;
        }
    }

    /// A small gap between groups of rows.
    pub(crate) fn gap(&mut self) {
        self.next += self.theme.length(LengthToken::MediumSpace);
    }

    /// Finishes the screen with `buttons` at the bottom right, the last one rightmost, and a
    /// note at the bottom left when there is more of the column below what it shows.
    ///
    /// A window too small to show each row and button whole at some scroll gets a screen that
    /// asks the user to make it larger, with no controls, so nothing can be approved unseen.
    pub(crate) fn finish(mut self, buttons: &[(ControlId, &str, ButtonKind)]) -> Screen {
        self.fit_buttons(buttons);
        if self.too_small {
            return self.too_small_screen();
        }
        let max_scroll = (self.next - self.bottom).max(0.0);
        let padding = self.theme.length(LengthToken::LargeSpace);
        let space = self.theme.length(LengthToken::MediumSpace);
        let height = button_height(self.theme);
        let y = self.bottom + padding;
        let widths: f32 = buttons
            .iter()
            .map(|&(_, label, _)| button_width(self.theme, label) + space)
            .sum();
        // Drawn left to right, so the draw order is the reading order.
        let mut left = self.left + self.width - widths + space;
        for &(id, label, kind) in buttons {
            let width = button_width(self.theme, label);
            self.button(
                id,
                label,
                kind,
                Rect {
                    x: left,
                    y,
                    width,
                    height,
                },
            );
            left += width + space;
        }
        if self.scroll < max_scroll {
            let note = self.text_at(
                Point::new(self.left, y),
                "More below: scroll down".into(),
                LengthToken::TextMd,
                ColorToken::TextMuted,
            );
            self.commands.push(note);
        }
        let mut commands = vec![
            fill(self.frame, ColorToken::Surface1),
            outline(self.frame, ColorToken::Border),
        ];
        commands.append(&mut self.commands);
        Screen {
            commands,
            controls: self.controls,
            max_scroll,
        }
    }

    /// Finishes a screen that doesn't scroll, such as a confirmation, as
    /// [`finish`](Self::finish) does. A column that doesn't fit whole makes the panel too small,
    /// so no row of it is left out.
    pub(crate) fn finish_unscrolled(mut self, buttons: &[(ControlId, &str, ButtonKind)]) -> Screen {
        if self.next > self.bottom {
            self.too_small = true;
        }
        self.finish(buttons)
    }

    /// Notes that the panel is too small if `buttons` are wider than the column.
    fn fit_buttons(&mut self, buttons: &[(ControlId, &str, ButtonKind)]) {
        let space = self.theme.length(LengthToken::MediumSpace);
        let widths: f32 = buttons
            .iter()
            .map(|&(_, label, _)| button_width(self.theme, label))
            .sum::<f32>()
            + space * as_f32(buttons.len().saturating_sub(1));
        if widths > self.width {
            self.too_small = true;
        }
    }

    /// The panel with only a note asking for a larger window.
    fn too_small_screen(self) -> Screen {
        let note = self.text_at(
            Point::new(self.frame.x, self.frame.y),
            "Make the window larger to see this".into(),
            LengthToken::TextMd,
            ColorToken::Text,
        );
        Screen {
            commands: vec![
                fill(self.frame, ColorToken::Surface1),
                outline(self.frame, ColorToken::Border),
                note,
            ],
            controls: Vec::new(),
            max_scroll: 0.0,
        }
    }

    fn button(&mut self, id: ControlId, label: &str, kind: ButtonKind, rect: Rect) {
        let (background, text) = match kind {
            ButtonKind::Primary => (ColorToken::Accent, ColorToken::OnAccent),
            ButtonKind::Secondary => (ColorToken::Surface1, ColorToken::Text),
        };
        self.commands.push(fill(rect, background));
        self.commands.push(outline(rect, ColorToken::Border));
        let space = self.theme.length(LengthToken::MediumSpace);
        let size = LengthToken::TextMd;
        let top = rect.y + (rect.height - line_height(self.theme, size)) / 2.0;
        let label = self.text_at(Point::new(rect.x + space, top), label.into(), size, text);
        self.commands.push(label);
        self.controls.push(control(id, rect));
    }

    /// A row of one line of text.
    fn text_row(&mut self, line: String, size: LengthToken, color: ColorToken) {
        if let Some(top) = self.place(line_height(self.theme, size)) {
            let command = self.text_at(Point::new(self.left, top), line, size, color);
            self.commands.push(command);
        }
    }

    /// Takes `height` pixels of the column for the next row, and returns where its top is on
    /// screen, or `None` if any of it is scrolled out of view, so it isn't drawn. A row taller
    /// than the column makes the panel too small.
    fn place(&mut self, height: f32) -> Option<f32> {
        if height > self.bottom - self.top {
            self.too_small = true;
        }
        let top = self.next - self.scroll;
        self.next += height;
        (top >= self.top && top + height <= self.bottom).then_some(top)
    }

    /// Text whose line's top left corner is `top_left`, with its baseline where the font's size
    /// puts it.
    fn text_at(
        &self,
        top_left: Point,
        content: String,
        size: LengthToken,
        color: ColorToken,
    ) -> Command {
        let pixels = self.theme.length(size);
        // The baseline sits about a font size below the top of a line of 1.5 font sizes.
        let baseline = top_left.y + pixels * (LINE_HEIGHT + 1.0) / 2.0 - pixels * 0.25;
        Command::Text {
            origin: Point::new(top_left.x, baseline),
            content,
            size: Length::Token(size),
            color: Paint::Token(color),
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        }
    }

    fn chars_per_line(&self, size: LengthToken) -> usize {
        chars_that_fit(self.width, self.theme.length(size))
    }

    /// How far a toggle's label and an item's details sit from the column's left edge.
    fn indent(&self) -> f32 {
        self.theme.length(LengthToken::TextMd) + self.theme.length(LengthToken::MediumSpace)
    }
}

/// Moves `scroll` by a wheel's `delta`, within 0 to `max`, and says whether it moved. Turning
/// the wheel away from the user moves the content down, which shows what is above it.
pub(crate) fn scroll_by(scroll: &mut f32, delta: WheelDelta, max: f32) -> bool {
    let pixels = match delta {
        WheelDelta::Lines { y, .. } => y * PIXELS_PER_LINE,
        WheelDelta::Pixels { y, .. } => y,
    };
    let moved = (*scroll - pixels).clamp(0.0, max.max(0.0));
    let changed = (moved - *scroll).abs() > 0.0;
    *scroll = moved;
    changed
}

/// `text` split into lines of at most `chars` characters, at spaces where it can. A word longer
/// than a line, such as a long host name, is split inside, so nothing is cut off.
pub(crate) fn wrap(text: &str, chars: usize) -> Vec<String> {
    let chars = chars.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut line_len = 0;
    for word in text.split(' ') {
        let word_len = word.chars().count();
        if line_len > 0 && line_len + 1 + word_len > chars {
            lines.push(core::mem::take(&mut line));
            line_len = 0;
        }
        if line_len > 0 {
            line.push(' ');
            line_len += 1;
        }
        for c in word.chars() {
            if line_len == chars {
                lines.push(core::mem::take(&mut line));
                line_len = 0;
            }
            line.push(c);
            line_len += 1;
        }
    }
    lines.push(line);
    lines
}

fn button_width(theme: &Theme, label: &str) -> f32 {
    text_width(label, theme.length(LengthToken::TextMd))
        + 2.0 * theme.length(LengthToken::MediumSpace)
}

fn button_height(theme: &Theme) -> f32 {
    line_height(theme, LengthToken::TextMd) + theme.length(LengthToken::MediumSpace)
}

fn line_height(theme: &Theme, size: LengthToken) -> f32 {
    theme.length(size) * LINE_HEIGHT
}

/// The width of `text` in pixels at font size `size`, by [`CHAR_WIDTH`]'s estimate.
fn text_width(text: &str, size: f32) -> f32 {
    as_f32(text.chars().count()) * size * CHAR_WIDTH
}

/// How many characters at font size `size` fit in `width` pixels, by [`CHAR_WIDTH`]'s estimate.
fn chars_that_fit(width: f32, size: f32) -> usize {
    let per_char = size * CHAR_WIDTH;
    if per_char <= 0.0 {
        return 1;
    }
    // Saturates: a negative or NaN width gives 0, which `wrap` raises to 1.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a count of characters, rounded down and saturated"
    )]
    let fit = (width / per_char) as usize;
    fit
}

/// `n` as an `f32`, for a count of lines or characters, which are far below where `f32` loses
/// whole numbers.
fn as_f32(n: usize) -> f32 {
    #[expect(clippy::cast_precision_loss, reason = "counts of lines or characters")]
    let n = n as f32;
    n
}

fn fill(rect: Rect, color: ColorToken) -> Command {
    Command::FillRects {
        color: Paint::Token(color),
        rects: vec![rect],
    }
}

fn outline(rect: Rect, color: ColorToken) -> Command {
    let (left, top) = (rect.x, rect.y);
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let start = Point::new(left, top);
    Command::Polyline {
        stroke: Stroke {
            color: Paint::Token(color),
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::SOLID,
        },
        points: vec![
            start,
            Point::new(right, top),
            Point::new(right, bottom),
            Point::new(left, bottom),
            start,
        ],
    }
}

fn control(id: ControlId, rect: Rect) -> HitShape {
    HitShape {
        target: Target::Control(id),
        shape: Shape::Rect(rect),
    }
}

#[cfg(test)]
pub(crate) mod tests;
