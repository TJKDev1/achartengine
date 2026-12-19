//! Drawing a laid-out tree as draw commands, with theme tokens for every colour and line width.
//!
//! The roles come from ADR 0061: `color.accent` for the main action, `color.border` around
//! controls, `color.hover` under the pointer, `color.focus` at `width.focus` for the focus ring,
//! the selected-row tokens for a list's selection and a dropdown's chosen option, and the
//! selected-option tokens for a segmented control. Text sizes are drawn in the pixels they were
//! measured at, so what was laid out is what is drawn.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::semantic::Sort;
use achart_draw::theme::{ColorToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};

use crate::Key;
use crate::icon::{self, Icon};
use crate::layout::{
    Ctx, FieldPart, Laid, Part, float, menu_separator_height, table_header_rect, text_look, x_at,
};
use crate::ui::{Area, Hover, MenuAnchor, Open, Popover, Roles, Spot, field_box};
use crate::widget::{
    Button, ButtonKind, CheckLook, Checkbox, Choices, FieldLook, Gap, List, Menu, MenuAction,
    MenuItem, MenuTrigger, NumberField, RowEnd, RowParts, Swatch, Table, Text, TextField,
    TextStyle, Widget,
};

/// What drawing needs of `Ui`'s state: what has focus while the panel has it, what the pointer
/// is over, the open popover and any active column resize drag.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Look {
    pub(crate) focus: Option<Key>,
    pub(crate) hover: Option<Hover>,
    pub(crate) open: Option<Open>,
    pub(crate) resizing: Option<(Key, usize)>,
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

/// The open dropdown or menu as a popover on surface step 2.
pub(crate) fn popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    laid: &Laid<'_, M>,
    open: Open,
    area: Area,
) -> Option<Popover> {
    match open {
        Open::Dropdown { highlight, .. } => {
            dropdown_popover(ctx, look, laid, highlight, area.height)
        }
        Open::Menu {
            anchor, highlight, ..
        } => menu_popover(ctx, look, laid, (anchor, highlight), area),
    }
}

/// The open dropdown's options as a popover under it, or above it when they don't fit below
/// the panel's `height` and do fit above. `None` for a dropdown with no options.
fn dropdown_popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    dropdown: &Laid<'_, M>,
    highlight: usize,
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

/// The open menu's entries as a popover on surface step 2, clamped to `area`.
fn menu_popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    laid: &Laid<'_, M>,
    (anchor, highlight): (MenuAnchor, Option<usize>),
    area: Area,
) -> Option<Popover> {
    let Widget::Menu(menu) = laid.widget else {
        return None;
    };
    let rect = menu_popover_rect(ctx, menu, laid.rect, anchor, area)?;
    let mut out = vec![
        fill(Paint::Surface(0), rect),
        outline(ColorToken::Border, LengthToken::ThinLineWidth, rect),
    ];
    let mut painter = Painter {
        ctx,
        look,
        out: &mut out,
    };
    let mut y = rect.y;
    for (i, item) in menu.items.iter().enumerate() {
        let height = menu_item_height(ctx, item);
        let item_rect = Rect { y, height, ..rect };
        match item {
            MenuItem::Separator => {
                let mid = y + height / 2.0;
                let line = [
                    Point::new(rect.x, mid),
                    Point::new(rect.x + rect.width, mid),
                ];
                painter.push(segments(ColorToken::Divider, vec![line]));
            }
            MenuItem::Action(action) => {
                painter.menu_action(action, item_rect, highlight == Some(i));
            }
        }
        y += height;
    }
    Some(Popover {
        rect,
        commands: out,
    })
}

/// The height of one entry in a menu popover.
pub(crate) fn menu_item_height<M>(ctx: Ctx<'_>, item: &MenuItem<'_, M>) -> f32 {
    match item {
        MenuItem::Action(_) => ctx.control_height(),
        MenuItem::Separator => menu_separator_height(ctx),
    }
}

/// Where `menu`'s popover opens inside `area`, clamped so it stays within the panel viewport.
pub(crate) fn menu_popover_rect<M>(
    ctx: Ctx<'_>,
    menu: &Menu<'_, M>,
    anchor_rect: Rect,
    anchor: MenuAnchor,
    area: Area,
) -> Option<Rect> {
    if menu.items.is_empty() {
        return None;
    }
    let pad = ctx.pad_x();
    let gap = ctx.space(Gap::Large);
    let mut natural_width = match anchor {
        MenuAnchor::Widget => anchor_rect.width.max(0.0),
        MenuAnchor::Point(_) => 2.0 * pad,
    };
    let mut height = 0.0;
    for item in &menu.items {
        height += menu_item_height(ctx, item);
        if let MenuItem::Action(action) = item {
            let label = ctx.measure(&action.label, TextStyle::Body).advance;
            let shortcut = if action.shortcut.is_empty() {
                0.0
            } else {
                gap + ctx.measure(&action.shortcut, TextStyle::Muted).advance
            };
            natural_width = natural_width.max(label + shortcut + 2.0 * pad);
        }
    }
    let panel_w = finite_non_neg(area.width);
    let panel_h = finite_non_neg(area.height);
    let width = natural_width.min(panel_w);
    let (x, y) = menu_popover_origin(anchor, anchor_rect, (width, height), (panel_w, panel_h));
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn menu_popover_origin(
    anchor: MenuAnchor,
    anchor_rect: Rect,
    (width, height): (f32, f32),
    (panel_w, panel_h): (f32, f32),
) -> (f32, f32) {
    match anchor {
        MenuAnchor::Widget => (
            place_axis(
                anchor_rect.x,
                anchor_rect.x + anchor_rect.width - width,
                width,
                panel_w,
            ),
            place_axis(
                anchor_rect.y + anchor_rect.height,
                anchor_rect.y - height,
                height,
                panel_h,
            ),
        ),
        MenuAnchor::Point(point) => (
            place_axis(point.x, point.x - width, width, panel_w),
            place_axis(point.y, point.y - height, height, panel_h),
        ),
    }
}

fn place_axis(primary: f32, fallback: f32, size: f32, limit: f32) -> f32 {
    let max = (limit - size).max(0.0);
    let raw = if primary + size <= limit {
        primary
    } else if fallback >= 0.0 {
        fallback
    } else {
        max
    };
    raw.clamp(0.0, max)
}

fn finite_non_neg(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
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

/// Which of the row grid's optional columns a list keeps: an icon column when any row it shows
/// has an icon, and a chevron column when any has a chevron.
#[derive(Clone, Copy, Debug)]
struct RowColumns {
    icon: bool,
    chevron: bool,
}

impl RowColumns {
    fn of(parts: &[RowParts<'_>]) -> Self {
        Self {
            icon: parts.iter().any(|parts| parts.icon.is_some()),
            chevron: parts.iter().any(|parts| parts.chevron),
        }
    }
}

/// How much of its slot, `space.medium` wide, a row's on-dot fills, so it doesn't touch the
/// next part.
const DOT_FILL: f32 = 0.75;

/// How one list row is drawn: its text's ink, the colour of its secondary parts, whether it is
/// selected and the list's columns.
#[derive(Clone, Copy, Debug)]
struct RowLook {
    ink: Ink,
    muted: ColorToken,
    selected: bool,
    columns: RowColumns,
}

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
        match laid.widget {
            Widget::Text(text) => self.text_part(text, rect, &laid.part),
            Widget::Button(button) => {
                if let Part::Label(label) = laid.part {
                    self.button(button, rect, label);
                }
            }
            Widget::Checkbox(checkbox) => self.checkbox(checkbox, rect, &laid.part),
            Widget::Swatch(swatch) => self.swatch(swatch, rect),
            Widget::Segmented(choices) => {
                if let Part::Options(widths) = &laid.part {
                    self.segmented(choices, rect, widths);
                }
            }
            Widget::Dropdown(choices) => self.dropdown(choices, rect),
            Widget::TextField(field) => {
                if let Part::Field(part) = &laid.part {
                    self.text_field(field, rect, part);
                }
            }
            Widget::NumberField(field) => {
                if let Part::Field(part) = &laid.part {
                    self.number_field(field, rect, part);
                }
            }
            Widget::List(list) => {
                if let Part::Rows { first, offset } = laid.part {
                    self.list(list, rect, first, offset);
                }
            }
            Widget::Table(table) => self.table(table, rect, &laid.part),
            Widget::Menu(menu) => match &menu.trigger {
                MenuTrigger::Button { .. } => self.menu_button(menu, rect),
                MenuTrigger::Context(_) => self.children(&laid.children),
            },
            Widget::Scroll(_) => {
                if let Part::Scroll { offset, content } = laid.part {
                    self.scroll(laid, offset, content);
                }
            }
            Widget::Divider => {
                let y = rect.y + rect.height / 2.0;
                let line = [Point::new(rect.x, y), Point::new(rect.x + rect.width, y)];
                self.push(segments(ColorToken::Divider, vec![line]));
            }
            Widget::Stack(_) | Widget::Grid(_) => self.children(&laid.children),
            Widget::Fill => {}
        }
    }

    fn text_part(&mut self, text: &Text<'_>, rect: Rect, part: &Part) {
        if let Part::Lines {
            lines,
            ascent,
            line,
        } = part
        {
            self.text(text, rect, lines, (*ascent, *line));
        }
    }

    fn children<M>(&mut self, children: &[Laid<'_, M>]) {
        for child in children {
            self.laid(child);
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
        let text = self.button_chrome(button.kind, enabled, hovered, rect);
        let indent = ((rect.width - advance) / 2.0).max(0.0);
        self.label(&button.label, rect, indent, (text, WeightToken::Text));
        self.ring(button.key, rect);
    }

    fn button_chrome(
        &mut self,
        kind: ButtonKind,
        enabled: bool,
        hovered: bool,
        rect: Rect,
    ) -> ColorToken {
        let text = match (kind, enabled) {
            (_, false) => ColorToken::TextFaint,
            (ButtonKind::Primary, true) => ColorToken::OnAccent,
            (ButtonKind::Secondary | ButtonKind::Quiet, true) => self.look.roles.text,
            (ButtonKind::Destructive, true) => ColorToken::DownText,
        };
        match (kind, enabled) {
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
        text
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
        let x = rect.x + mark.width + self.ctx.space(Gap::Small);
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
        let indent = side + self.ctx.space(Gap::Small);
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
        match field.look {
            FieldLook::Box => {
                self.field_text(field.key, rect, part, enabled);
                self.ring(field.key, rect);
            }
            FieldLook::Search => {
                self.magnifier(rect);
                self.field_inside_clipped(field.key, rect, part, enabled);
            }
        }
        if part.shown.is_empty() && !field.placeholder.is_empty() {
            let color = if enabled {
                ColorToken::TextMuted
            } else {
                ColorToken::TextFaint
            };
            let clip = (rect.width - part.lead - self.ctx.pad_x()).max(0.0);
            self.clipped_label(
                &field.placeholder,
                rect,
                (part.lead, clip),
                (color, WeightToken::Text),
            );
        }
    }

    /// A magnifier in `color.text-muted` filling a square one line high after the field's left
    /// padding.
    fn magnifier(&mut self, rect: Rect) {
        let side = self.ctx.line_height();
        let square = Rect {
            x: rect.x + self.ctx.pad_x(),
            y: rect.y + (rect.height - side) / 2.0,
            width: side,
            height: side,
        };
        self.out
            .extend(Icon::Search.commands(square, ColorToken::TextMuted));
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
            let indent = text_box.width + 2.0 * side + self.ctx.space(Gap::Small);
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
        self.field_inside_clipped(key, rect, part, enabled);
    }

    /// A field's text, clipped to the field less half its padding on each side.
    fn field_inside_clipped(&mut self, key: Key, rect: Rect, part: &FieldPart, enabled: bool) {
        let pad = self.ctx.pad_x();
        let inside = self.field_inside(key, rect, part, enabled);
        let start = part.lead - pad / 2.0;
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                x: rect.x + start,
                width: (rect.width - start - pad / 2.0).max(0.0),
                ..rect
            },
            commands: inside,
        });
    }

    /// A field's text with the selection, the text being composed and, while it has focus, the
    /// caret.
    fn field_inside(&self, key: Key, rect: Rect, part: &FieldPart, enabled: bool) -> Vec<Command> {
        let line = self.ctx.line_height();
        let left = rect.x + part.lead - part.scroll;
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
        let mut inside = Vec::new();
        let mut rules = Vec::new();
        // Each shown row's parts, read once: the columns depend on all of them.
        let shown = list.shown_rows(first);
        let parts: Vec<RowParts<'_>> = shown.clone().map(|i| list.rows.parts(i)).collect();
        let columns = RowColumns::of(&parts);
        let muted = if enabled {
            ColorToken::TextMuted
        } else {
            ColorToken::TextFaint
        };
        for (i, row_parts) in shown.zip(&parts) {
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
                painter.selected_row(row_rect);
            } else {
                let over = matches!(hovered, Some(Spot::Row { key, .. }) if key == list.row_key(i));
                painter.hover_fill(enabled && over, row_rect);
            }
            let (color, weight) = match (selected, enabled) {
                (_, false) => (ColorToken::TextFaint, WeightToken::Text),
                (true, true) => (self.look.roles.selected_row_text, WeightToken::Selected),
                (false, true) => (self.look.roles.text, WeightToken::Text),
            };
            let look = RowLook {
                ink: (color, weight),
                muted,
                selected,
                columns,
            };
            painter.list_row(&content, row_parts, row_rect, look);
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

    /// A selected list row's fill, with the selected row's mark down its left edge when the
    /// theme gives the mark a width.
    fn selected_row(&mut self, rect: Rect) {
        self.push(fill(self.look.roles.selected_row, rect));
        let mark = self.ctx.length(LengthToken::SelectedRowMarkWidth);
        if mark > 0.0 {
            self.push(fill(
                ColorToken::SelectedRowMark,
                Rect {
                    width: mark,
                    ..rect
                },
            ));
        }
    }

    fn table<M>(&mut self, table: &Table<'_, M>, rect: Rect, part: &Part) {
        let Part::Table {
            widths,
            header_height,
            first,
            offset,
        } = part
        else {
            return;
        };
        let (header_height, first, offset) = (*header_height, *first, *offset);
        let clip_rect = Rect {
            width: rect.width.max(0.0),
            ..rect
        };
        if !widths.is_empty() {
            let header_rect = Rect {
                height: header_height,
                ..clip_rect
            };
            let inside = self.table_header(table, header_rect, widths);
            self.push(Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect: header_rect,
                commands: inside,
            });
        }
        let body_rect = Rect {
            y: clip_rect.y + header_height,
            height: (clip_rect.height - header_height).max(0.0),
            ..clip_rect
        };
        let inside = self.table_body(table, body_rect, widths, (first, offset));
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: body_rect,
            commands: inside,
        });
        self.ring(table.key, rect);
        for column in 0..widths.len() {
            let key = table.header_key(column);
            let Some(cell) = self
                .look
                .focused(key)
                .then(|| table_header_rect(rect, widths, header_height, column))
                .flatten()
            else {
                continue;
            };
            let right = (cell.x + cell.width).min(clip_rect.x + clip_rect.width);
            if right > cell.x {
                self.ring(
                    key,
                    Rect {
                        width: right - cell.x,
                        ..cell
                    },
                );
            }
        }
    }

    fn table_header<M>(
        &self,
        table: &Table<'_, M>,
        header_rect: Rect,
        widths: &[f32],
    ) -> Vec<Command> {
        let mut inside = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut inside,
        };
        let mut x = header_rect.x;
        let mut dividers = Vec::new();
        let mut active_dividers = Vec::new();
        for (column, &col_w) in widths.iter().enumerate() {
            let cell = Rect {
                x,
                y: header_rect.y,
                width: col_w,
                height: header_rect.height,
            };
            x += col_w;
            painter.table_header_cell(table, column, cell);
            let edge = [
                Point::new(cell.x + cell.width, header_rect.y),
                Point::new(cell.x + cell.width, header_rect.y + header_rect.height),
            ];
            let resizing = table.column_resizable(column)
                && (self.look.hovered(table.key) == Some(Spot::Resize(column))
                    || self.look.resizing == Some((table.key, column)));
            if resizing {
                active_dividers.push(edge);
            } else {
                dividers.push(edge);
            }
        }
        if !dividers.is_empty() {
            painter.push(segments(ColorToken::Divider, dividers));
        }
        if !active_dividers.is_empty() {
            painter.push(segments(ColorToken::Accent, active_dividers));
        }
        let bottom = header_rect.y + header_rect.height;
        painter.push(segments(
            ColorToken::Border,
            vec![[
                Point::new(header_rect.x, bottom),
                Point::new(header_rect.x + header_rect.width, bottom),
            ]],
        ));
        inside
    }

    fn table_header_cell<M>(&mut self, table: &Table<'_, M>, column: usize, cell: Rect) {
        let Some(col) = table.columns.get(column) else {
            return;
        };
        let sortable = table.column_sortable(column);
        self.hover_fill(
            sortable && self.look.hovered(table.key) == Some(Spot::Header(column)),
            cell,
        );
        let pad = self.ctx.pad_x();
        let reserve = if col.sort == Sort::None {
            0.0
        } else {
            self.ctx.space(Gap::Small) + self.ctx.chevron()
        };
        self.clipped_label(
            &col.heading,
            cell,
            (pad, (cell.width - 2.0 * pad - reserve).max(0.0)),
            (self.look.roles.text, WeightToken::Strong),
        );
        if col.sort != Sort::None {
            self.sort_chevron(cell, col.sort);
        }
    }

    fn table_body<M>(
        &self,
        table: &Table<'_, M>,
        body_rect: Rect,
        widths: &[f32],
        (first, offset): (usize, f32),
    ) -> Vec<Command> {
        let mut inside = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut inside,
        };
        let row = self.ctx.row_height();
        let mut rules = Vec::new();
        for i in table.shown_rows(first) {
            let row_rect = Rect {
                y: body_rect.y + row * float(i) - offset,
                height: row,
                ..body_rect
            };
            painter.table_row(table, i, row_rect, widths);
            let bottom = row_rect.y + row;
            rules.push([
                Point::new(body_rect.x, bottom),
                Point::new(body_rect.x + body_rect.width, bottom),
            ]);
        }
        if !rules.is_empty() {
            painter.push(segments(ColorToken::ListRule, rules));
        }
        inside
    }

    fn table_row<M>(&mut self, table: &Table<'_, M>, index: usize, row_rect: Rect, widths: &[f32]) {
        let selectable = table.on_select.is_some();
        let interactive =
            selectable || table.has_sortable_columns() || table.has_resizable_columns();
        let selected = table.selected == Some(index);
        if selected {
            self.push(fill(self.look.roles.selected_row, row_rect));
            let mark = self.ctx.length(LengthToken::SelectedRowMarkWidth);
            if mark > 0.0 {
                self.push(fill(
                    ColorToken::SelectedRowMark,
                    Rect {
                        width: mark,
                        ..row_rect
                    },
                ));
            }
        } else {
            let hovered = self.look.hovered(table.key);
            let over =
                matches!(hovered, Some(Spot::Row { key, .. }) if key == table.row_key(index));
            self.hover_fill(selectable && over, row_rect);
        }
        let ink = match (selected, interactive) {
            (_, false) => (ColorToken::TextFaint, WeightToken::Text),
            (true, true) => (self.look.roles.selected_row_text, WeightToken::Selected),
            (false, true) => (self.look.roles.text, WeightToken::Text),
        };
        let pad = self.ctx.pad_x();
        let mut x = row_rect.x;
        for (column, &col_w) in widths.iter().enumerate() {
            let content = table.rows.cell(index, column);
            let cell = Rect {
                x,
                y: row_rect.y,
                width: col_w,
                height: row_rect.height,
            };
            self.clipped_label(&content, cell, (pad, (col_w - 2.0 * pad).max(0.0)), ink);
            x += col_w;
        }
    }

    fn sort_chevron(&mut self, cell: Rect, sort: Sort) {
        let size = self.ctx.chevron();
        let right = cell.x + cell.width - self.ctx.pad_x();
        let middle = cell.y + cell.height / 2.0;
        let (outer_y, tip_y) = match sort {
            Sort::Ascending => (middle + size / 4.0, middle - size / 4.0),
            Sort::Descending => (middle - size / 4.0, middle + size / 4.0),
            Sort::None => return,
        };
        let chevron = Command::Polyline {
            stroke: stroke(self.look.roles.text, LengthToken::ThinLineWidth),
            points: vec![
                Point::new(right - size, outer_y),
                Point::new(right - size / 2.0, tip_y),
                Point::new(right, outer_y),
            ],
        };
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: cell,
            commands: vec![chevron],
        });
    }

    fn menu_button<M>(&mut self, menu: &Menu<'_, M>, rect: Rect) {
        let MenuTrigger::Button { label, kind } = &menu.trigger else {
            return;
        };
        let enabled = !menu.items.is_empty();
        let hovered = enabled && self.look.hovered(menu.key).is_some();
        let text = self.button_chrome(*kind, enabled, hovered, rect);
        let pad = self.ctx.pad_x();
        self.label(label, rect, pad, (text, WeightToken::Text));
        let size = self.ctx.chevron();
        let right = rect.x + rect.width - pad;
        let middle = rect.y + rect.height / 2.0;
        let chevron_color = match (*kind, enabled) {
            (_, false) => ColorToken::TextFaint,
            (ButtonKind::Primary, true) => ColorToken::OnAccent,
            (ButtonKind::Secondary | ButtonKind::Quiet | ButtonKind::Destructive, true) => {
                ColorToken::TextMuted
            }
        };
        self.push(Command::Polyline {
            stroke: stroke(chevron_color, LengthToken::ThinLineWidth),
            points: vec![
                Point::new(right - size, middle - size / 4.0),
                Point::new(right - size / 2.0, middle + size / 4.0),
                Point::new(right, middle - size / 4.0),
            ],
        });
        self.ring(menu.key, rect);
    }

    fn menu_action<M>(&mut self, action: &MenuAction<'_, M>, rect: Rect, highlighted: bool) {
        let enabled = action.on_select.is_some();
        self.hover_fill(enabled && highlighted, rect);
        let pad = self.ctx.pad_x();
        let shortcut_w = if action.shortcut.is_empty() {
            0.0
        } else {
            self.ctx.measure(&action.shortcut, TextStyle::Muted).advance
        };
        let reserve = if action.shortcut.is_empty() {
            0.0
        } else {
            self.ctx.space(Gap::Large) + shortcut_w
        };
        let label_clip_w = (rect.width - 2.0 * pad - reserve).max(0.0);
        self.clipped_label(
            &action.label,
            rect,
            (pad, label_clip_w),
            (self.text_color(enabled), WeightToken::Text),
        );
        if !action.shortcut.is_empty() {
            let shortcut_color = if enabled {
                ColorToken::TextMuted
            } else {
                ColorToken::TextFaint
            };
            let indent = (rect.width - pad - shortcut_w).max(pad);
            self.clipped_label(
                &action.shortcut,
                rect,
                (indent, (rect.width - pad - indent).max(0.0)),
                (shortcut_color, WeightToken::Text),
            );
        }
    }

    /// Draws `content` inside `rect` starting at `indent` and clipped to `clip_width` pixels.
    fn clipped_label(
        &mut self,
        content: &str,
        rect: Rect,
        (indent, clip_width): (f32, f32),
        ink: Ink,
    ) {
        let mut inside = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut inside,
        };
        painter.label(content, rect, indent, ink);
        let clip_x = rect.x + indent.max(0.0);
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                x: clip_x,
                y: rect.y,
                width: clip_width.max(0.0),
                height: rect.height.max(0.0),
            },
            commands: inside,
        });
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

    /// One list row on the grid `icon · text + hint · end · chevron`: the icon and chevron in
    /// the columns `look` keeps and the end's parts right-aligned, then the text and hint in
    /// what is left.
    fn list_row(&mut self, content: &str, parts: &RowParts<'_>, rect: Rect, look: RowLook) {
        let (left, right) = self.row_edges(parts, rect, look);
        let mut text = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut text,
        };
        painter.row_text((content, &parts.hint), rect, left, look);
        if right < rect.x + rect.width - self.ctx.pad_x() {
            self.push(Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect: Rect {
                    x: left,
                    width: (right - left).max(0.0),
                    ..rect
                },
                commands: text,
            });
        } else {
            // Nothing at the end to keep clear: the list's own clip is enough.
            self.out.extend(text);
        }
    }

    /// Draws a row's icon, chevron and end, and returns where its text may go, left to right.
    fn row_edges(&mut self, parts: &RowParts<'_>, rect: Rect, look: RowLook) -> (f32, f32) {
        let gap = self.ctx.space(Gap::Medium);
        let side = self.ctx.line_height();
        let square = |x: f32| Rect {
            x,
            y: rect.y + (rect.height - side) / 2.0,
            width: side,
            height: side,
        };
        let mut left = rect.x + self.ctx.pad_x();
        if look.columns.icon {
            if let Some(icon) = parts.icon {
                self.out.extend(icon.commands(square(left), look.muted));
            }
            left += side + gap;
        }
        let mut right = rect.x + rect.width - self.ctx.pad_x();
        if look.columns.chevron {
            right -= side;
            if parts.chevron {
                self.chevron(square(right), look.muted);
            }
            right -= gap;
        }
        let end_width = self.row_end_width(parts, look.selected);
        if end_width > 0.0 {
            // A row too narrow for its end lets the end start at the text's edge, so the end
            // never covers the icon; the text then gets no room.
            let start = (right - end_width).max(left);
            self.row_end(parts, rect, start, look);
            right = (start - gap).max(left);
        }
        (left, right)
    }

    /// A row's text in its ink, then its hint, smaller and muted.
    fn row_text(&mut self, (content, hint): (&str, &str), rect: Rect, left: f32, look: RowLook) {
        let advance = self.sized_label(content, rect, left, (LengthToken::TextMd, look.ink));
        if !hint.is_empty() {
            let gap = self.ctx.space(Gap::Medium);
            let ink = (look.muted, WeightToken::Text);
            self.sized_label(hint, rect, left + advance + gap, (LengthToken::TextSm, ink));
        }
    }

    /// How wide a row's end is: its parts and the gaps between them.
    fn row_end_width(&self, parts: &RowParts<'_>, selected: bool) -> f32 {
        let gap = self.ctx.space(Gap::Medium);
        let widths: Vec<f32> = parts
            .end
            .iter()
            .filter_map(|part| self.end_part_width(part, selected))
            .collect();
        let count = float(widths.len());
        widths.iter().sum::<f32>() + gap * (count - 1.0).max(0.0)
    }

    /// How wide one end part is, or `None` when it draws nothing: text shown only on the
    /// selected row when the row isn't selected, or no keys.
    fn end_part_width(&self, part: &RowEnd<'_>, selected: bool) -> Option<f32> {
        match part {
            RowEnd::Text(text) => Some(self.small_advance(text)),
            RowEnd::Selected(text) => selected.then(|| self.small_advance(text)),
            RowEnd::Keys(keys) if keys.is_empty() => None,
            RowEnd::Keys(keys) => {
                let small = self.ctx.space(Gap::Small);
                let caps: f32 = keys.iter().map(|key| self.key_cap_width(key)).sum();
                Some(caps + small * float(keys.len().saturating_sub(1)))
            }
            RowEnd::Dot => Some(self.ctx.space(Gap::Medium)),
        }
    }

    fn small_advance(&self, text: &str) -> f32 {
        self.ctx
            .measure_run(text, LengthToken::TextSm, WeightToken::Text)
            .advance
    }

    fn key_label_advance(&self, key: &str) -> f32 {
        self.ctx
            .measure_run(key, LengthToken::TextXs, WeightToken::Text)
            .advance
    }

    /// A key's box: its label in `size.text-xs` with a small space each side, and at least as
    /// wide as a line is high so a one-letter key is square.
    fn key_cap_width(&self, key: &str) -> f32 {
        (self.key_label_advance(key) + 2.0 * self.ctx.space(Gap::Small)).max(self.ctx.line_height())
    }

    /// A row's end parts, left to right from `x`.
    fn row_end(&mut self, parts: &RowParts<'_>, rect: Rect, mut x: f32, look: RowLook) {
        let gap = self.ctx.space(Gap::Medium);
        let muted = (look.muted, WeightToken::Text);
        for part in &parts.end {
            let Some(width) = self.end_part_width(part, look.selected) else {
                continue;
            };
            match part {
                RowEnd::Text(text) | RowEnd::Selected(text) => {
                    self.sized_label(text, rect, x, (LengthToken::TextSm, muted));
                }
                RowEnd::Keys(keys) => self.key_caps(keys, rect, x, look.muted),
                RowEnd::Dot => {
                    let centre = Point::new(x + width / 2.0, rect.y + rect.height / 2.0);
                    self.push(icon::dot(centre, width * DOT_FILL, look.ink.0));
                }
            }
            x += width + gap;
        }
    }

    /// Each key in a box outlined in `color.divider`, its label centred in `muted`, from `x`.
    fn key_caps(&mut self, keys: &[Cow<'_, str>], rect: Rect, mut x: f32, muted: ColorToken) {
        let side = self.ctx.line_height();
        for key in keys {
            let cap = Rect {
                x,
                y: rect.y + (rect.height - side) / 2.0,
                width: self.key_cap_width(key),
                height: side,
            };
            self.push(outline(
                ColorToken::Divider,
                LengthToken::ThinLineWidth,
                cap,
            ));
            let start = cap.x + (cap.width - self.key_label_advance(key)) / 2.0;
            let ink = (LengthToken::TextXs, (muted, WeightToken::Text));
            self.sized_label(key, cap, start, ink);
            x += cap.width + self.ctx.space(Gap::Small);
        }
    }

    /// A `›` half as tall as `square`, centred in it.
    fn chevron(&mut self, square: Rect, color: ColorToken) {
        let centre = Point::new(
            square.x + square.width / 2.0,
            square.y + square.height / 2.0,
        );
        let half_height = square.height / 4.0;
        let half_width = half_height / 2.0;
        self.push(Command::Polyline {
            stroke: stroke(color, LengthToken::ThinLineWidth),
            points: vec![
                Point::new(centre.x - half_width, centre.y - half_height),
                Point::new(centre.x + half_width, centre.y),
                Point::new(centre.x - half_width, centre.y + half_height),
            ],
        });
    }

    /// `content` in `size` on one line in `rect`, from `x` in the panel's pixels (`rect.x` and
    /// up), centred vertically; returns its advance.
    fn sized_label(
        &mut self,
        content: &str,
        rect: Rect,
        x: f32,
        (size, (color, weight)): (LengthToken, Ink),
    ) -> f32 {
        let metrics = self.ctx.measure_run(content, size, weight);
        let top = rect.y + (rect.height - metrics.height()) / 2.0;
        let origin = Point::new(x, top + metrics.ascent);
        let pixels = self.ctx.length(size);
        self.push(text_command(content, origin, pixels, (color, weight)));
        metrics.advance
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
