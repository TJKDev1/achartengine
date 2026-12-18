//! Drawing a laid-out tree as draw commands, with theme tokens for every colour and line width.
//!
//! The roles come from ADR 0061: `color.accent` for the main action, `color.border` around
//! controls, `color.hover` under the pointer, `color.focus` at `width.focus` for the focus ring,
//! the selected-row tokens for a list's selection and a dropdown's chosen option, and the
//! selected-option tokens for a segmented control. Text sizes are drawn in the pixels they were
//! measured at, so what was laid out is what is drawn.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::theme::{ColorToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};

use crate::Key;
use crate::layout::{Ctx, FieldPart, Laid, Part, float, text_look, x_at};
use crate::ui::{Hover, Open, Popover, Roles, Spot, field_box};
use crate::widget::{
    Button, ButtonKind, CheckLook, Checkbox, Choices, List, NumberField, Swatch, Text, TextField,
    TextStyle, Widget,
};

/// What drawing needs of `Ui`'s state: what has focus while the panel has it, what the pointer
/// is over, and the open dropdown.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Look {
    pub(crate) focus: Option<Key>,
    pub(crate) hover: Option<Hover>,
    pub(crate) open: Option<Open>,
    pub(crate) roles: Roles,
}

impl Look {
    pub(crate) fn focused(&self, key: Key) -> bool {
        self.focus == Some(key)
    }

    fn hovered(&self, key: Key) -> Option<Spot> {
        self.hover
            .filter(|hover| hover.key == key)
            .map(|hover| hover.spot)
    }
}

/// The commands that draw `laid`, in drawing order.
pub(crate) fn draw<M>(ctx: Ctx<'_>, look: &Look, laid: &Laid<'_, M>) -> Vec<Command> {
    let mut out = Vec::new();
    Painter {
        ctx,
        look,
        out: &mut out,
    }
    .laid(laid);
    out
}

/// The open dropdown's options as a popover under it, or above it when they don't fit below
/// the panel's `height` and do fit above. `None` for a dropdown with no options.
pub(crate) fn popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    (dropdown, highlight): (&Laid<'_, M>, usize),
    height: f32,
) -> Option<Popover> {
    let Widget::Dropdown(choices) = dropdown.widget else {
        return None;
    };
    if choices.options.is_empty() {
        return None;
    }
    let rect = popover_rect(ctx, dropdown.rect, choices.options.len(), height);
    let row = ctx.control_height();
    let mut out = vec![
        fill(Paint::Surface(0), rect),
        outline(ColorToken::Border, LengthToken::ThinLineWidth, rect),
    ];
    let mut painter = Painter {
        ctx,
        look,
        out: &mut out,
    };
    for (i, option) in choices.options.iter().enumerate() {
        let option_rect = Rect {
            y: rect.y + row * float(i),
            height: row,
            ..rect
        };
        let selected = i == choices.selected;
        if selected {
            painter.push(fill(look.roles.selected_row, option_rect));
        } else if i == highlight {
            painter.push(fill(ColorToken::Hover, option_rect));
        }
        let (color, weight) = if selected {
            (look.roles.selected_row_text, WeightToken::Selected)
        } else {
            (look.roles.text, WeightToken::Text)
        };
        painter.label(option, option_rect, ctx.pad_x(), (color, weight));
    }
    Some(Popover {
        rect,
        commands: out,
    })
}

/// Where a dropdown at `field` shows `count` options, in a panel `height` pixels tall.
pub(crate) fn popover_rect(ctx: Ctx<'_>, field: Rect, count: usize, height: f32) -> Rect {
    let total = ctx.control_height() * float(count);
    let below = field.y + field.height;
    let fits_above = field.y - total >= 0.0;
    let y = if below + total > height && fits_above {
        field.y - total
    } else {
        below
    };
    Rect {
        x: field.x,
        y,
        width: field.width,
        height: total,
    }
}

/// A text colour and weight.
type Ink = (ColorToken, WeightToken);

struct Painter<'a, 'c> {
    ctx: Ctx<'c>,
    look: &'a Look,
    out: &'a mut Vec<Command>,
}

impl Painter<'_, '_> {
    fn push(&mut self, command: Command) {
        self.out.push(command);
    }

    fn laid<M>(&mut self, laid: &Laid<'_, M>) {
        let rect = laid.rect;
        match (laid.widget, &laid.part) {
            (
                Widget::Text(text),
                Part::Lines {
                    lines,
                    ascent,
                    line,
                },
            ) => {
                self.text(text, rect, lines, (*ascent, *line));
            }
            (Widget::Button(button), Part::Label(label)) => {
                self.button(button, rect, *label);
            }
            (Widget::Checkbox(checkbox), part @ Part::Lines { .. }) => {
                self.checkbox(checkbox, rect, part);
            }
            (Widget::Swatch(swatch), Part::None) => self.swatch(swatch, rect),
            (Widget::Segmented(choices), Part::Options(widths)) => {
                self.segmented(choices, rect, widths);
            }
            (Widget::Dropdown(choices), Part::Label(_)) => self.dropdown(choices, rect),
            (Widget::TextField(field), Part::Field(part)) => self.text_field(field, rect, part),
            (Widget::NumberField(field), Part::Field(part)) => {
                self.number_field(field, rect, part);
            }
            (Widget::List(list), Part::Rows { first, offset, .. }) => {
                self.list(list, rect, *first, *offset);
            }
            (Widget::Scroll(_), Part::Scroll { offset, content }) => {
                self.scroll(laid, *offset, *content);
            }
            (Widget::Divider, _) => {
                let y = rect.y + rect.height / 2.0;
                let line = [Point::new(rect.x, y), Point::new(rect.x + rect.width, y)];
                self.push(segments(ColorToken::Divider, vec![line]));
            }
            (Widget::Stack(_) | Widget::Grid(_), _) => {
                for child in &laid.children {
                    self.laid(child);
                }
            }
            // A widget never gets another widget's part, and a fill draws nothing.
            (
                Widget::Text(_)
                | Widget::Button(_)
                | Widget::Checkbox(_)
                | Widget::Swatch(_)
                | Widget::Segmented(_)
                | Widget::Dropdown(_)
                | Widget::TextField(_)
                | Widget::NumberField(_)
                | Widget::List(_)
                | Widget::Scroll(_)
                | Widget::Fill,
                _,
            ) => {}
        }
    }

    /// `lines` of `text` from the top of `rect`, with the font's ascent and line height.
    fn text(
        &mut self,
        text: &Text<'_>,
        rect: Rect,
        lines: &[(String, f32)],
        (ascent, line): (f32, f32),
    ) {
        let color = match text.style {
            TextStyle::Body | TextStyle::Heading => self.look.roles.text,
            TextStyle::Muted => ColorToken::TextMuted,
            TextStyle::Warning => ColorToken::DownText,
        };
        let (size, weight) = text_look(text.style);
        let mut top = rect.y;
        for (content, _) in lines {
            let origin = Point::new(rect.x, top + ascent);
            let size = self.ctx.length(size);
            self.push(text_command(content, origin, size, (color, weight)));
            top += line;
        }
        let rule = self.ctx.length(LengthToken::HeadingRuleWidth);
        if text.style == TextStyle::Heading && rule > 0.0 {
            let bar = Rect {
                x: rect.x,
                y: rect.y + rect.height - rule,
                width: rect.width,
                height: rule,
            };
            self.push(fill(ColorToken::HeadingRule, bar));
        }
    }

    fn button<M>(&mut self, button: &Button<'_, M>, rect: Rect, advance: f32) {
        let enabled = button.on_press.is_some();
        let hovered = enabled && self.look.hovered(button.key).is_some();
        let text = match (button.kind, enabled) {
            (_, false) => ColorToken::TextFaint,
            (ButtonKind::Primary, true) => ColorToken::OnAccent,
            (ButtonKind::Secondary | ButtonKind::Quiet, true) => self.look.roles.text,
            (ButtonKind::Destructive, true) => ColorToken::DownText,
        };
        match (button.kind, enabled) {
            (ButtonKind::Primary, true) => {
                let color = if hovered {
                    ColorToken::AccentHover
                } else {
                    ColorToken::Accent
                };
                self.push(fill(color, rect));
            }
            (ButtonKind::Primary | ButtonKind::Secondary | ButtonKind::Destructive, false) => {
                self.push(outline(
                    ColorToken::TextFaint,
                    LengthToken::ThinLineWidth,
                    rect,
                ));
            }
            (ButtonKind::Secondary, true) => {
                self.hover_fill(hovered, rect);
                self.push(outline(
                    ColorToken::Border,
                    LengthToken::ThinLineWidth,
                    rect,
                ));
            }
            (ButtonKind::Destructive, true) => {
                self.hover_fill(hovered, rect);
                self.push(outline(ColorToken::Down, LengthToken::ThinLineWidth, rect));
            }
            (ButtonKind::Quiet, enabled) => self.hover_fill(hovered && enabled, rect),
        }
        let indent = ((rect.width - advance) / 2.0).max(0.0);
        self.label(&button.label, rect, indent, (text, WeightToken::Text));
        self.ring(button.key, rect);
    }

    /// A checkbox's mark beside the first line of its label, and the label's lines from the
    /// top of `rect`.
    fn checkbox<M>(&mut self, checkbox: &Checkbox<'_, M>, rect: Rect, part: &Part) {
        let Part::Lines {
            lines,
            ascent,
            line,
        } = part
        else {
            return;
        };
        let enabled = checkbox.on_toggle.is_some();
        // The mark is a line tall, beside the label's first line.
        let mark = Rect {
            width: self.ctx.mark_width(checkbox.look),
            height: self.ctx.line_height(),
            ..rect
        };
        self.hover_fill(enabled && self.look.hovered(checkbox.key).is_some(), mark);
        match checkbox.look {
            CheckLook::Box => self.tick_box(mark, checkbox.checked, enabled),
            CheckLook::Switch => self.switch(mark, checkbox.checked, enabled),
        }
        let x = rect.x + mark.width + self.ctx.space(crate::Gap::Small);
        let size = self.ctx.length(LengthToken::TextMd);
        let mut top = rect.y;
        for (content, _) in lines {
            let origin = Point::new(x, top + ascent);
            let ink = (self.text_color(enabled), WeightToken::Text);
            self.push(text_command(content, origin, size, ink));
            top += line;
        }
        self.ring(checkbox.key, mark);
    }

    fn tick_box(&mut self, mark: Rect, checked: bool, enabled: bool) {
        if !checked {
            let edge = if enabled {
                ColorToken::Border
            } else {
                ColorToken::TextFaint
            };
            self.push(outline(edge, LengthToken::ThinLineWidth, mark));
            return;
        }
        let body = if enabled {
            ColorToken::Accent
        } else {
            ColorToken::TextFaint
        };
        self.push(fill(body, mark));
        let at = |fx: f32, fy: f32| Point::new(mark.x + fx * mark.width, mark.y + fy * mark.height);
        self.push(Command::Polyline {
            stroke: stroke(ColorToken::OnAccent, LengthToken::LineWidth),
            points: vec![at(0.25, 0.5), at(0.42, 0.68), at(0.75, 0.32)],
        });
    }

    fn switch(&mut self, track: Rect, on: bool, enabled: bool) {
        let inset = self.ctx.length(LengthToken::SmallSpace) / 2.0;
        let side = (track.height - 2.0 * inset).max(0.0);
        let knob_x = if on {
            track.x + track.width - inset - side
        } else {
            track.x + inset
        };
        let knob = Rect {
            x: knob_x,
            y: track.y + inset,
            width: side,
            height: side,
        };
        let (body, knob_color) = match (on, enabled) {
            (true, true) => (ColorToken::Accent, ColorToken::OnAccent),
            (false, true) => (ColorToken::Track, ColorToken::TextMuted),
            (true | false, false) => (ColorToken::Track, ColorToken::TextFaint),
        };
        self.push(fill(body, track));
        if !on {
            let edge = if enabled {
                ColorToken::Border
            } else {
                ColorToken::TextFaint
            };
            self.push(outline(edge, LengthToken::ThinLineWidth, track));
        }
        self.push(fill(knob_color, knob));
    }

    fn swatch<M>(&mut self, swatch: &Swatch<'_, M>, rect: Rect) {
        let enabled = swatch.on_press.is_some();
        // A swatch is a line tall, as its square is.
        let side = rect.height;
        let square = Rect {
            width: side,
            ..rect
        };
        self.hover_fill(enabled && self.look.hovered(swatch.key).is_some(), rect);
        self.push(fill(swatch.paint, square));
        self.push(outline(
            ColorToken::Border,
            LengthToken::ThinLineWidth,
            square,
        ));
        let indent = side + self.ctx.space(crate::Gap::Small);
        self.label(
            &swatch.label,
            rect,
            indent,
            (self.text_color(enabled), WeightToken::Text),
        );
        self.ring(swatch.key, rect);
    }

    fn segmented<M>(&mut self, choices: &Choices<'_, M>, rect: Rect, widths: &[f32]) {
        let enabled = choices.on_select.is_some();
        self.push(fill(ColorToken::Track, rect));
        let pad = self.ctx.pad_x();
        let hovered = self.look.hovered(choices.key);
        let mut x = rect.x;
        for (i, (option, &width)) in choices.options.iter().zip(widths).enumerate() {
            let option_rect = Rect { x, width, ..rect };
            x += width;
            if i == choices.selected {
                self.selected_option(option, option_rect, enabled);
                continue;
            }
            self.hover_fill(enabled && hovered == Some(Spot::Option(i)), option_rect);
            self.label(
                option,
                option_rect,
                pad,
                (self.text_color(enabled), WeightToken::Text),
            );
        }
        self.ring(choices.key, rect);
    }

    fn selected_option(&mut self, option: &str, rect: Rect, enabled: bool) {
        self.push(fill(ColorToken::SelectedOption, rect));
        self.push(outline(
            ColorToken::SelectedOptionEdge,
            LengthToken::ThinLineWidth,
            rect,
        ));
        let text = if enabled {
            ColorToken::SelectedOptionText
        } else {
            ColorToken::TextFaint
        };
        let pad = self.ctx.pad_x();
        self.label(option, rect, pad, (text, WeightToken::Selected));
        let underline = self.ctx.length(LengthToken::SelectedOptionUnderlineWidth);
        if underline > 0.0 {
            let line = self.ctx.line_height();
            let bar = Rect {
                x: rect.x + pad,
                y: rect.y + f32::midpoint(rect.height, line),
                width: rect.width - 2.0 * pad,
                height: underline,
            };
            self.push(fill(ColorToken::SelectedOptionUnderline, bar));
        }
    }

    fn dropdown<M>(&mut self, choices: &Choices<'_, M>, rect: Rect) {
        let enabled = choices.on_select.is_some();
        self.hover_fill(enabled && self.look.hovered(choices.key).is_some(), rect);
        let edge = if enabled {
            ColorToken::Border
        } else {
            ColorToken::TextFaint
        };
        self.push(outline(edge, LengthToken::ThinLineWidth, rect));
        if let Some(chosen) = choices.options.get(choices.selected) {
            let pad = self.ctx.pad_x();
            self.label(
                chosen,
                rect,
                pad,
                (self.text_color(enabled), WeightToken::Text),
            );
        }
        let size = self.ctx.chevron();
        let right = rect.x + rect.width - self.ctx.pad_x();
        let middle = rect.y + rect.height / 2.0;
        self.push(Command::Polyline {
            stroke: stroke(ColorToken::TextMuted, LengthToken::ThinLineWidth),
            points: vec![
                Point::new(right - size, middle - size / 4.0),
                Point::new(right - size / 2.0, middle + size / 4.0),
                Point::new(right, middle - size / 4.0),
            ],
        });
        self.ring(choices.key, rect);
    }

    fn text_field<M>(&mut self, field: &TextField<'_, M>, rect: Rect, part: &FieldPart) {
        let enabled = field.on_change.is_some();
        self.field_text(field.key, rect, part, enabled);
        self.ring(field.key, rect);
    }

    fn number_field<M>(&mut self, field: &NumberField<'_, M>, rect: Rect, part: &FieldPart) {
        let enabled = field.on_change.is_some();
        let text_box = field_box(rect, part);
        self.field_text(field.key, text_box, part, enabled);
        let hovered = self.look.hovered(field.key);
        let side = rect.height;
        for (i, spot) in [Spot::Down, Spot::Up].into_iter().enumerate() {
            let button = Rect {
                x: text_box.x + text_box.width + side * float(i),
                width: side,
                ..rect
            };
            self.hover_fill(enabled && hovered == Some(spot), button);
            self.push(outline(
                ColorToken::Border,
                LengthToken::ThinLineWidth,
                button,
            ));
            self.sign(button, spot == Spot::Up, enabled);
        }
        if !field.unit.is_empty() {
            let indent = text_box.width + 2.0 * side + self.ctx.space(crate::Gap::Small);
            self.label(
                &field.unit,
                rect,
                indent,
                (ColorToken::TextMuted, WeightToken::Text),
            );
        }
        self.ring(field.key, text_box);
    }

    /// A minus, or a plus, in the middle of `button`.
    fn sign(&mut self, button: Rect, plus: bool, enabled: bool) {
        let arm = button.height / 4.0;
        let (cx, cy) = (
            button.x + button.width / 2.0,
            button.y + button.height / 2.0,
        );
        let mut lines = vec![[Point::new(cx - arm, cy), Point::new(cx + arm, cy)]];
        if plus {
            lines.push([Point::new(cx, cy - arm), Point::new(cx, cy + arm)]);
        }
        self.push(Command::Segments {
            stroke: stroke(self.text_color(enabled), LengthToken::ThinLineWidth),
            segments: lines,
        });
    }

    /// A field's outline, and its text clipped inside it.
    fn field_text(&mut self, key: Key, rect: Rect, part: &FieldPart, enabled: bool) {
        let edge = if enabled {
            ColorToken::Border
        } else {
            ColorToken::TextFaint
        };
        self.hover_fill(enabled && self.look.hovered(key) == Some(Spot::Text), rect);
        self.push(outline(edge, LengthToken::ThinLineWidth, rect));
        let pad = self.ctx.pad_x();
        let inside = self.field_inside(key, rect, part, enabled);
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                x: rect.x + pad / 2.0,
                width: (rect.width - pad).max(0.0),
                ..rect
            },
            commands: inside,
        });
    }

    /// A field's text with the selection, the text being composed and, while it has focus, the
    /// caret.
    fn field_inside(&self, key: Key, rect: Rect, part: &FieldPart, enabled: bool) -> Vec<Command> {
        let line = self.ctx.line_height();
        let left = rect.x + self.ctx.pad_x() - part.scroll;
        let top = rect.y + (rect.height - line) / 2.0;
        let x = |offset: usize| left + x_at(&part.metrics, offset);
        let mut inside = Vec::new();
        let focused = self.look.focused(key);
        let (start, end) = part.caret.selection();
        if focused && start != end && part.preedit.is_none() {
            let highlight = Rect {
                x: x(start),
                y: top,
                width: x(end) - x(start),
                height: line,
            };
            inside.push(fill(self.look.roles.selected_row, highlight));
        }
        let origin = Point::new(left, top + part.metrics.ascent);
        let size = self.ctx.length(LengthToken::TextMd);
        let ink = (self.text_color(enabled), WeightToken::Text);
        inside.push(text_command(&part.shown, origin, size, ink));
        if let Some(composing) = part.preedit {
            let y = top + line;
            let underline = [
                Point::new(x(composing.start), y),
                Point::new(x(composing.end), y),
            ];
            inside.push(segments(self.look.roles.text, vec![underline]));
        }
        if focused {
            let caret = Rect {
                x: x(part.caret_in_shown()),
                y: top,
                width: self.ctx.length(LengthToken::ThinLineWidth),
                height: line,
            };
            inside.push(fill(self.look.roles.text, caret));
        }
        inside
    }

    fn list<M>(&mut self, list: &List<'_, M>, rect: Rect, first: usize, offset: f32) {
        let enabled = list.on_select.is_some();
        let row = self.ctx.row_height();
        let hovered = self.look.hovered(list.key);
        let mark = self.ctx.length(LengthToken::SelectedRowMarkWidth);
        let mut inside = Vec::new();
        let mut rules = Vec::new();
        for i in list.shown_rows(first) {
            let content = list.rows.row(i);
            let row_rect = Rect {
                y: rect.y + row * float(i) - offset,
                height: row,
                ..rect
            };
            let selected = list.selected == Some(i);
            let mut painter = Painter {
                ctx: self.ctx,
                look: self.look,
                out: &mut inside,
            };
            if selected {
                painter.push(fill(self.look.roles.selected_row, row_rect));
                if mark > 0.0 {
                    painter.push(fill(
                        ColorToken::SelectedRowMark,
                        Rect {
                            width: mark,
                            ..row_rect
                        },
                    ));
                }
            } else {
                let over = matches!(hovered, Some(Spot::Row { key, .. }) if key == list.row_key(i));
                painter.hover_fill(enabled && over, row_rect);
            }
            let (color, weight) = match (selected, enabled) {
                (_, false) => (ColorToken::TextFaint, WeightToken::Text),
                (true, true) => (self.look.roles.selected_row_text, WeightToken::Selected),
                (false, true) => (self.look.roles.text, WeightToken::Text),
            };
            painter.label(&content, row_rect, self.ctx.pad_x(), (color, weight));
            let bottom = row_rect.y + row;
            rules.push([
                Point::new(rect.x, bottom),
                Point::new(rect.x + rect.width, bottom),
            ]);
        }
        inside.push(segments(ColorToken::ListRule, rules));
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect,
            commands: inside,
        });
        self.ring(list.key, rect);
    }

    fn scroll<M>(&mut self, laid: &Laid<'_, M>, offset: f32, content: f32) {
        let rect = laid.rect;
        let mut inside = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut inside,
        };
        for child in &laid.children {
            painter.laid(child);
        }
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect,
            commands: inside,
        });
        if content > rect.height {
            let width = self.ctx.length(LengthToken::SmallSpace);
            let thumb = Rect {
                x: rect.x + rect.width - width,
                y: rect.y + rect.height * offset / content,
                width,
                height: rect.height * rect.height / content,
            };
            self.push(fill(ColorToken::Border, thumb));
        }
    }

    /// `content` on one line in `rect`, `indent` pixels from its left, centred vertically.
    fn label(&mut self, content: &str, rect: Rect, indent: f32, (color, weight): Ink) {
        let metrics = self.ctx.measure_run(content, LengthToken::TextMd, weight);
        let top = rect.y + (rect.height - metrics.height()) / 2.0;
        let origin = Point::new(rect.x + indent, top + metrics.ascent);
        let size = self.ctx.length(LengthToken::TextMd);
        self.push(text_command(content, origin, size, (color, weight)));
    }

    fn hover_fill(&mut self, hovered: bool, rect: Rect) {
        if hovered {
            self.push(fill(ColorToken::Hover, rect));
        }
    }

    /// The focus ring just outside `rect`, if the widget with `key` has focus.
    fn ring(&mut self, key: Key, rect: Rect) {
        if !self.look.focused(key) {
            return;
        }
        let width = self.ctx.length(LengthToken::FocusWidth);
        let around = Rect {
            x: rect.x - width,
            y: rect.y - width,
            width: rect.width + 2.0 * width,
            height: rect.height + 2.0 * width,
        };
        self.push(outline(ColorToken::Focus, LengthToken::FocusWidth, around));
    }

    fn text_color(&self, enabled: bool) -> ColorToken {
        if enabled {
            self.look.roles.text
        } else {
            ColorToken::TextFaint
        }
    }
}

fn fill(color: impl Into<Paint>, rect: Rect) -> Command {
    Command::FillRects {
        color: color.into(),
        rects: vec![rect],
    }
}

fn stroke(color: ColorToken, width: LengthToken) -> Stroke {
    Stroke {
        color: color.into(),
        width: Length::Token(width),
        dash: Dash::SOLID,
    }
}

fn outline(color: ColorToken, width: LengthToken, rect: Rect) -> Command {
    Command::StrokeRects {
        stroke: stroke(color, width),
        rects: vec![rect],
    }
}

fn segments(color: ColorToken, lines: Vec<[Point; 2]>) -> Command {
    Command::Segments {
        stroke: stroke(color, LengthToken::ThinLineWidth),
        segments: lines,
    }
}

fn text_command(content: &str, origin: Point, size: f32, (color, weight): Ink) -> Command {
    Command::Text {
        origin,
        content: content.into(),
        size: Length::Pixels(size),
        color: color.into(),
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(weight),
    }
}
