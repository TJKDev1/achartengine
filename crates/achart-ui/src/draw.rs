//! Drawing a laid-out tree as draw commands, with theme tokens for every colour and line width.
//!
//! The roles come from ADR 0061: `color.accent` for the main action, `color.border` around
//! controls, `color.hover` under the pointer, `color.focus` at `width.focus` for the focus ring,
//! the selected-row tokens for a list's selection and a dropdown's chosen option, and the
//! selected-option tokens for a segmented control. Text sizes are drawn in the pixels they were
//! measured at, so what was laid out is what is drawn.
//!
//! The helpers that most widgets call, here and in [`shapes`], aren't inlined. A plugin links every
//! widget's code, so a copy in each of them would add to its size (#699).

#[cfg(feature = "row-parts")]
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::semantic::Sort;
use achart_draw::theme::{ColorToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Command, Font, Length, Paint, Point, Rect, Weight};

use crate::Key;
use crate::icon::Icon;
use crate::layout::{
    Ctx, FieldPart, Laid, Part, float, menu_separator_height, table_header_rect, text_font,
    text_look, x_at,
};
use crate::ui::{Hover, MenuAnchor, Open, Popover, Roles, Spot, field_box};
#[cfg(feature = "row-parts")]
use crate::widget::KeyHint;
use crate::widget::{
    Button, ButtonIcon, ButtonKind, CheckLook, Checkbox, Choices, FieldLook, Gap, List, Menu,
    MenuAction, MenuItem, MenuTrigger, NumberField, Picture, Swatch, Table, Text, TextField,
    TextStyle, Widget,
};
#[cfg(feature = "decorations")]
use crate::widget::{Dot, SwatchField, SwatchTile};

use shapes::{
    Corners, Opener, fill, focus_ring, inset, raised_ground, rounded_fill, rounded_outline,
    square_focus_ring, stroke,
};

#[cfg(feature = "row-parts")]
mod rows;
pub(crate) mod shapes;

pub(crate) use shapes::whole;

/// Without the `row-parts` feature, as a plugin links the crate, a list row is its text alone.
#[cfg(not(feature = "row-parts"))]
mod rows {
    use core::ops::Range;

    use achart_draw::Rect;

    use super::{Painter, RowLook};
    use crate::widget::List;

    pub(super) struct RowGrid;

    impl RowGrid {
        pub(super) const fn of<M>(_list: &List<'_, M>, _shown: Range<usize>) -> Self {
            Self
        }

        /// The row's text, a padding in from the left of `rect`.
        #[expect(
            clippy::unused_self,
            reason = "the same call as the row grid's, which reads its parts"
        )]
        pub(super) fn draw_row(
            &self,
            painter: &mut Painter<'_, '_>,
            (_, content): (usize, &str),
            rect: Rect,
            look: RowLook,
        ) {
            let left = rect.x + painter.ctx.pad_x();
            painter.row_text((content, ""), rect, left, look);
        }
    }
}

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

    /// The control with `key` in `rect`, of which its view shows what is in `clip`, for the shadow
    /// of the popover open from it.
    fn opener(&self, ctx: Ctx<'_>, key: Key, (rect, clip): (Rect, Rect)) -> Opener {
        let ring = if self.focused(key) { ctx.ring() } else { 0.0 };
        Opener { rect, ring, clip }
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

/// The open dropdown or menu as a popover on surface step 2, inside `room`. `clip` is what its view
/// shows of `laid`.
pub(crate) fn popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    laid: &Laid<'_, M>,
    open: Open,
    (room, clip): (Rect, Rect),
) -> Option<Popover> {
    match open {
        Open::Dropdown { highlight, .. } => {
            dropdown_popover(ctx, look, laid, highlight, (room, clip))
        }
        Open::Menu {
            anchor, highlight, ..
        } => menu_popover(ctx, look, laid, (anchor, highlight), (room, clip)),
    }
}

/// The open dropdown's options as a popover under it, or above it when they don't fit below
/// in `room` and do fit above. `None` for a dropdown with no options.
fn dropdown_popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    dropdown: &Laid<'_, M>,
    highlight: usize,
    (room, clip): (Rect, Rect),
) -> Option<Popover> {
    let Widget::Dropdown(choices) = dropdown.widget else {
        return None;
    };
    if choices.options.is_empty() {
        return None;
    }
    let rect = popover_rect(ctx, dropdown.rect, choices, room);
    let rows = popover_rows(ctx, rect);
    let row = ctx.line_box();
    let opener = look.opener(ctx, choices.key, (dropdown.rect, clip));
    let mut out = raised_ground(ctx, rect, Some(opener));
    let mut painter = Painter {
        ctx,
        look,
        out: &mut out,
    };
    for (i, option) in choices.options.iter().enumerate() {
        let option_rect = Rect {
            y: rows.y + row * float(i),
            height: row,
            ..rows
        };
        let selected = i == choices.selected;
        if selected {
            painter.list_row_fill(look.roles.selected_row.into(), option_rect);
        } else if i == highlight {
            painter.list_row_fill(ColorToken::Hover.into(), option_rect);
        }
        let (color, weight) = if selected {
            (look.roles.selected_row_text, WeightToken::Selected)
        } else {
            (look.roles.text, WeightToken::Text)
        };
        let pad = ctx.pad_x();
        if selected {
            painter.icon(Icon::TICK, option_rect, pad, color);
        }
        let left = pad + tick_column(ctx);
        let room = (option_rect.width - left - pad).max(0.0);
        painter.clipped_label(option, option_rect, (left, room), (color, weight));
    }
    Some(Popover {
        rect,
        commands: out,
    })
}

/// The open menu's entries as a popover on surface step 2, clamped to `room`.
fn menu_popover<M>(
    ctx: Ctx<'_>,
    look: &Look,
    laid: &Laid<'_, M>,
    (anchor, highlight): (MenuAnchor, Option<usize>),
    (room, clip): (Rect, Rect),
) -> Option<Popover> {
    let Widget::Menu(menu) = laid.widget else {
        return None;
    };
    let rect = menu_popover_rect(ctx, menu, laid.rect, anchor, room)?;
    let rows = popover_rows(ctx, rect);
    let opener = match anchor {
        MenuAnchor::Widget => Some(look.opener(ctx, menu.key, (laid.rect, clip))),
        MenuAnchor::Point(_) => None,
    };
    let mut out = raised_ground(ctx, rect, opener);
    let mut painter = Painter {
        ctx,
        look,
        out: &mut out,
    };
    let mut y = rows.y;
    for (i, item) in menu.items.iter().enumerate() {
        let height = menu_item_height(ctx, item);
        let item_rect = Rect { y, height, ..rows };
        match item {
            MenuItem::Separator => {
                let mid = y + height / 2.0;
                let line = [
                    Point::new(rows.x, mid),
                    Point::new(rows.x + rows.width, mid),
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

/// The space between a control and what opens from it, a popover's list or a card. The control's
/// focus ring lies in it.
pub(crate) fn popover_gap(ctx: Ctx<'_>) -> f32 {
    1.5 * ctx.space(Gap::Small).max(0.0)
}

/// The width of the column before a dropdown's options, which holds the chosen one's tick, with the
/// space after it.
fn tick_column(ctx: Ctx<'_>) -> f32 {
    ctx.icon_side() + ctx.space(Gap::Medium)
}

/// The space between the edge of a popover's list and its rows.
fn popover_pad(ctx: Ctx<'_>) -> f32 {
    ctx.space(Gap::Small).max(0.0)
}

/// Where the rows of a popover in `rect` lie.
pub(crate) fn popover_rows(ctx: Ctx<'_>, rect: Rect) -> Rect {
    inset(rect, popover_pad(ctx))
}

/// The height of one entry in a menu popover.
pub(crate) fn menu_item_height<M>(ctx: Ctx<'_>, item: &MenuItem<'_, M>) -> f32 {
    match item {
        MenuItem::Action(_) => ctx.line_box(),
        MenuItem::Separator => menu_separator_height(ctx),
    }
}

/// Where `menu`'s popover opens: below its button, or right of and below a secondary click,
/// flipping to the other side only when it doesn't fit, and clamped inside `room`.
pub(crate) fn menu_popover_rect<M>(
    ctx: Ctx<'_>,
    menu: &Menu<'_, M>,
    anchor_rect: Rect,
    anchor: MenuAnchor,
    room: Rect,
) -> Option<Rect> {
    if menu.items.is_empty() {
        return None;
    }
    let pad = ctx.pad_x();
    let gap = ctx.space(Gap::Large);
    let around = 2.0 * popover_pad(ctx);
    let mut natural_width = match anchor {
        MenuAnchor::Widget => anchor_rect.width.max(0.0),
        MenuAnchor::Point(_) => 2.0 * pad + around,
    };
    let mut height = around;
    for item in &menu.items {
        height += menu_item_height(ctx, item);
        if let MenuItem::Action(action) = item {
            let label = ctx.measure(&action.label, TextStyle::Body).advance;
            let shortcut = if action.shortcut.is_empty() {
                0.0
            } else {
                gap + ctx.measure(&action.shortcut, TextStyle::Muted).advance
            };
            natural_width = natural_width.max(label + shortcut + 2.0 * pad + around);
        }
    }
    let width = natural_width.min(finite_non_neg(room.width));
    let origin = (anchor, anchor_rect);
    let (x, y) = menu_popover_origin(origin, (width, height), room, popover_gap(ctx));
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn menu_popover_origin(
    (anchor, anchor_rect): (MenuAnchor, Rect),
    (width, height): (f32, f32),
    room: Rect,
    gap: f32,
) -> (f32, f32) {
    let across = (room.x, room.x + finite_non_neg(room.width));
    let down = (room.y, room.y + finite_non_neg(room.height));
    match anchor {
        MenuAnchor::Widget => (
            place_axis(
                (anchor_rect.x, anchor_rect.x + anchor_rect.width - width),
                width,
                across,
            ),
            place_axis(
                (
                    anchor_rect.y + anchor_rect.height + gap,
                    anchor_rect.y - gap - height,
                ),
                height,
                down,
            ),
        ),
        MenuAnchor::Point(point) => (
            place_axis((point.x, point.x - width), width, across),
            place_axis((point.y, point.y - height), height, down),
        ),
    }
}

/// Where something `size` long starts between `start` and `end`. `primary` is the start it
/// prefers, such as below a button, and `fallback` the start on the other side, above it: it
/// takes `primary` when it ends by `end`, else `fallback` when that starts at or after `start`,
/// else as far along as it fits.
pub(crate) fn place_axis(
    (primary, fallback): (f32, f32),
    size: f32,
    (start, end): (f32, f32),
) -> f32 {
    let max = (end - size).max(start);
    let raw = if primary + size <= end {
        primary
    } else if fallback >= start {
        fallback
    } else {
        max
    };
    crate::within(raw, start, max)
}

fn finite_non_neg(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Where a dropdown at `field` shows its options: a gap below it, or above it when they don't fit
/// below in `room` and do fit above. The list is as wide as the field, or wider if an option with
/// its tick needs more.
pub(crate) fn popover_rect<M>(
    ctx: Ctx<'_>,
    field: Rect,
    choices: &Choices<'_, M>,
    room: Rect,
) -> Rect {
    let around = 2.0 * popover_pad(ctx);
    let height = ctx.line_box() * float(choices.options.len()) + around;
    let gap = popover_gap(ctx);
    let below = field.y + field.height + gap;
    let above = field.y - gap - height;
    let y = if below + height > room.y + room.height && above >= room.y {
        above
    } else {
        below
    };
    // In the chosen option's weight, so the list keeps its width whichever is chosen.
    let widest = choices
        .options
        .iter()
        .map(|option| {
            ctx.measure_run(option, LengthToken::TextMd, WeightToken::Selected)
                .advance
        })
        .fold(0.0, f32::max);
    let asked = widest + tick_column(ctx) + 2.0 * ctx.pad_x() + around;
    let width = asked.min(finite_non_neg(room.width)).max(field.width);
    let across = (room.x, room.x + finite_non_neg(room.width));
    let x = place_axis((field.x, field.x + field.width - width), width, across);
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// A text colour and weight.
type Ink = (ColorToken, WeightToken);

/// How one list row is drawn: its text's ink, the colour of its secondary parts and whether it
/// is selected.
#[derive(Clone, Copy, Debug)]
struct RowLook {
    ink: Ink,
    muted: ColorToken,
    /// Read only by the row grid's end, which shows some text on the selected row alone.
    #[cfg_attr(not(feature = "row-parts"), expect(dead_code, reason = "no row grid"))]
    selected: bool,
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
            Widget::Icon(picture) => self.picture(*picture, rect),
            #[cfg(feature = "row-parts")]
            Widget::KeyHint(hint) => self.key_hint(hint, rect),
            Widget::Button(button) => {
                if let Part::Label(label) = laid.part {
                    self.button(button, rect, label);
                }
            }
            #[cfg(feature = "button-shortcuts")]
            Widget::ButtonWithShortcut(button, shortcut) => {
                self.button_with_shortcut(button, shortcut, rect, &laid.part);
            }
            Widget::Checkbox(checkbox) => self.checkbox(checkbox, rect, &laid.part),
            Widget::Swatch(swatch) => self.swatch(swatch, rect),
            #[cfg(feature = "decorations")]
            Widget::SwatchField(field) => self.swatch_field(field, rect),
            #[cfg(feature = "decorations")]
            Widget::Dot(dot) => self.dot(dot, rect),
            #[cfg(feature = "decorations")]
            Widget::SwatchTile(tile) => self.swatch_tile(tile, rect),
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
            Widget::Divider => self.divider(rect, &laid.part),
            Widget::Stack(_) | Widget::Grid(_) => self.children(&laid.children),
            Widget::Fill => {}
        }
    }

    /// A line across the middle of `rect`, or down it when the divider stands in a row. One that a
    /// card draws is left out.
    fn divider(&mut self, rect: Rect, part: &Part) {
        if matches!(part, Part::Lifted) {
            return;
        }
        let line = if matches!(part, Part::Upright) {
            let x = rect.x + rect.width / 2.0;
            [Point::new(x, rect.y), Point::new(x, rect.y + rect.height)]
        } else {
            let y = rect.y + rect.height / 2.0;
            [Point::new(rect.x, y), Point::new(rect.x + rect.width, y)]
        };
        self.push(segments(ColorToken::Divider, vec![line]));
    }

    /// An icon widget, at the left of `rect` and centred down it.
    fn picture(&mut self, picture: Picture, rect: Rect) {
        let color = self.style_color(picture.style);
        self.icon(picture.icon, rect, 0.0, color);
    }

    /// `icon` `size.icon` square, `indent` from the left of `rect` and centred down it.
    fn icon(&mut self, icon: Icon, rect: Rect, indent: f32, color: ColorToken) {
        let width = self.ctx.icon_side();
        let column = Rect {
            x: rect.x + indent,
            width,
            ..rect
        };
        self.icon_in(icon, column, color);
    }

    /// `icon` `size.icon` square in the middle of `rect`, and at most as tall. `rect` may be a
    /// little narrower than the icon, as the line-wide column of a list row is in small text.
    fn icon_in(&mut self, icon: Icon, rect: Rect, color: ColorToken) {
        let side = self.ctx.icon_side().min(rect.height);
        let square = Rect {
            x: rect.x + (rect.width - side) / 2.0,
            y: rect.y + (rect.height - side) / 2.0,
            width: side,
            height: side,
        };
        self.out.extend(icon.commands(square, color));
    }

    fn text_part(&mut self, text: &Text<'_>, rect: Rect, part: &Part) {
        if let Part::Lines {
            lines,
            ascent,
            line,
        } = part
        {
            #[cfg(feature = "decorations")]
            let start = self.out.len();
            self.text(text, rect, lines, (*ascent, *line));
            // Wrapping still emits a whole glyph when the dot or border leaves no room.
            #[cfg(feature = "decorations")]
            if matches!(
                text.style,
                TextStyle::Bullet(_) | TextStyle::Tag | TextStyle::StrongTag | TextStyle::DangerTag
            ) {
                let (left, right, _) = self.ctx.text_padding(text.style);
                if lines
                    .iter()
                    .any(|(_, width)| left + width + right > rect.width)
                {
                    let commands = self.out.split_off(start);
                    self.push(Command::Clip {
                        offset: Point::new(0.0, 0.0),
                        rect,
                        commands,
                    });
                }
            }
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
        let color = self.style_color(text.style);
        let (size, weight) = text_look(text.style);
        let (left, _, padding) = self.ctx.text_padding(text.style);
        let mut top = rect.y + padding;
        #[cfg(feature = "decorations")]
        if let TextStyle::Bullet(dot) = text.style {
            let diameter = self.ctx.dot_size();
            // Centre the dot on the first line's lowercase letters.
            let centre = top + ascent - self.ctx.length(size) * 0.3;
            self.push(rounded_fill(
                self.ctx,
                dot,
                Rect {
                    x: rect.x,
                    y: centre - diameter / 2.0,
                    width: diameter,
                    height: diameter,
                },
                (LengthToken::LargeRadius, Corners::All),
            ));
        }
        for (content, _) in lines {
            let origin = Point::new(rect.x + left, top + ascent);
            let size = self.ctx.length(size);
            let mut command = text_command(content, origin, size, (color, weight));
            if let Command::Text { font, .. } = &mut command {
                *font = Font::Token(text_font(text.style));
            }
            self.push(command);
            top += line;
        }
        #[cfg(feature = "decorations")]
        if let Some(edge) = tag_edge(text.style) {
            let width = lines.iter().map(|(_, width)| *width).fold(0.0, f32::max);
            self.push(rounded_outline(
                self.ctx,
                (edge, LengthToken::ThinLineWidth),
                Rect {
                    width: width + 2.0 * left,
                    ..rect
                },
                (LengthToken::LargeRadius, Corners::All),
            ));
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

    #[cfg(feature = "button-shortcuts")]
    fn button_with_shortcut<M>(
        &mut self,
        button: &Button<'_, M>,
        shortcut: &str,
        rect: Rect,
        part: &Part,
    ) {
        if let Part::Label(label) = *part {
            self.button(button, rect, label);
        } else if let Part::Shortcut { advance, indent } = *part {
            let label = self.button(button, rect, advance);
            // Only the label's colour is checked for contrast against a button's fill.
            let color = match (button.kind, button.on_press.is_some()) {
                (_, false) | (ButtonKind::Primary, true) => label,
                #[cfg(feature = "decorations")]
                (ButtonKind::Danger, true) => label,
                #[cfg(feature = "decorations")]
                (
                    ButtonKind::Link
                    | ButtonKind::StrongQuiet
                    | ButtonKind::Name
                    | ButtonKind::DimName,
                    true,
                ) => ColorToken::TextMuted,
                (ButtonKind::On, true) => {
                    if self.ctx.length(LengthToken::SelectedOptionUnderlineWidth) > 0.0 {
                        ColorToken::TextMuted
                    } else {
                        label
                    }
                }
                (
                    ButtonKind::Secondary
                    | ButtonKind::Quiet
                    | ButtonKind::Destructive
                    | ButtonKind::Off,
                    true,
                ) => ColorToken::TextMuted,
            };
            self.label(shortcut, rect, indent, (color, WeightToken::Text));
        }
    }

    fn button<M>(&mut self, button: &Button<'_, M>, rect: Rect, advance: f32) -> ColorToken {
        let enabled = button.on_press.is_some();
        let hovered = enabled && self.look.hovered(button.key).is_some();
        let text = self.button_chrome(button.kind, enabled, hovered, rect);
        let side = self.ctx.icon_side();
        match button.icon {
            ButtonIcon::None => {
                let indent = ((rect.width - advance) / 2.0).max(0.0);
                self.button_label(&button.label, rect, indent, (text, button.kind));
                #[cfg(feature = "decorations")]
                if hovered && matches!(button.kind, ButtonKind::Name | ButtonKind::DimName) {
                    self.underline((&button.label, button.kind), rect, indent, text);
                }
            }
            ButtonIcon::Before(icon) => {
                let gap = self.ctx.space(Gap::Small);
                let indent = ((rect.width - side - gap - advance) / 2.0).max(0.0);
                self.icon(icon, rect, indent, text);
                let after = indent + side + gap;
                self.button_label(&button.label, rect, after, (text, button.kind));
            }
            ButtonIcon::Only(icon) => {
                // A toolbar's quiet icons, and toggles that are off, stay muted until the pointer
                // is over one.
                let quiet = matches!(button.kind, ButtonKind::Quiet | ButtonKind::Off);
                let color = if quiet && enabled && !hovered {
                    ColorToken::TextMuted
                } else {
                    text
                };
                self.icon(icon, rect, (rect.width - side) / 2.0, color);
            }
        }
        self.ring(button.key, rect, Corners::All);
        text
    }

    fn button_label(
        &mut self,
        label: &str,
        rect: Rect,
        indent: f32,
        (color, kind): (ColorToken, ButtonKind),
    ) {
        let weight = self.ctx.label_weight(kind);
        let size = self.ctx.label_size(kind);
        let baseline = self.label_baseline((label, kind), rect);
        let origin = Point::new(rect.x + indent, baseline);
        let pixels = self.ctx.length(size);
        self.push(text_command(label, origin, pixels, (color, weight)));
        #[cfg(feature = "decorations")]
        if kind == ButtonKind::Link {
            self.underline((label, kind), rect, indent, color);
        }
    }

    /// The baseline of a button's `label` in `rect`, which is centred on its own height. A compact
    /// label and a name take body text's instead, so they share the baseline of text beside them.
    fn label_baseline(&self, (label, kind): (&str, ButtonKind), rect: Rect) -> f32 {
        let weight = self.ctx.label_weight(kind);
        #[cfg(feature = "decorations")]
        let is_name = matches!(kind, ButtonKind::Name | ButtonKind::DimName);
        #[cfg(not(feature = "decorations"))]
        let is_name = false;
        let measured = if self.ctx.is_compact() || is_name {
            ""
        } else {
            label
        };
        let metrics = self.ctx.measure_run(measured, LengthToken::TextMd, weight);
        rect.y + (rect.height - metrics.height()) / 2.0 + metrics.ascent
    }

    /// A line under a button's label, `indent` from the left of `rect`.
    #[cfg(feature = "decorations")]
    fn underline(
        &mut self,
        (label, kind): (&str, ButtonKind),
        rect: Rect,
        indent: f32,
        color: ColorToken,
    ) {
        let weight = self.ctx.label_weight(kind);
        let size = self.ctx.label_size(kind);
        let advance = self.ctx.measure_run(label, size, weight).advance;
        let x = rect.x + indent;
        let y = self.label_baseline((label, kind), rect) + self.ctx.length(size) * 0.15;
        self.push(segments(
            color,
            vec![[Point::new(x, y), Point::new(x + advance, y)]],
        ));
    }

    fn button_chrome(
        &mut self,
        kind: ButtonKind,
        enabled: bool,
        hovered: bool,
        rect: Rect,
    ) -> ColorToken {
        match (kind, enabled) {
            #[cfg(feature = "decorations")]
            (ButtonKind::Danger, true) => {
                self.control_fill(ColorToken::Danger, rect, Corners::All);
                ColorToken::OnAccent
            }
            #[cfg(feature = "decorations")]
            // Dimmed, but still red, so the user sees what it will be once it works. The fill is
            // translucent, and one coat is too faint to read as red.
            (ButtonKind::Danger, false) => {
                self.control_fill(ColorToken::DownFill, rect, Corners::All);
                self.control_fill(ColorToken::DownFill, rect, Corners::All);
                ColorToken::TextMuted
            }
            #[cfg(feature = "decorations")]
            (ButtonKind::Link, true) if self.ctx.is_compact() => {
                if hovered {
                    ColorToken::TextMuted
                } else {
                    self.look.roles.text
                }
            }
            #[cfg(feature = "decorations")]
            (ButtonKind::Name, true) => self.look.roles.text,
            #[cfg(feature = "decorations")]
            (ButtonKind::DimName, true) => ColorToken::TextMuted,
            #[cfg(feature = "decorations")]
            (ButtonKind::Link | ButtonKind::StrongQuiet, enabled) => {
                self.quiet_button(rect, enabled, hovered)
            }
            (ButtonKind::Primary, true) => {
                let color = if hovered {
                    ColorToken::AccentHover
                } else {
                    ColorToken::Accent
                };
                self.control_fill(color, rect, Corners::All);
                ColorToken::OnAccent
            }
            (ButtonKind::Secondary, true) => {
                self.control_hover(hovered, rect, Corners::All);
                self.control_edge(ColorToken::Border, rect, Corners::All);
                self.look.roles.text
            }
            (ButtonKind::Destructive, true) => {
                self.control_hover(hovered, rect, Corners::All);
                self.control_edge(ColorToken::Down, rect, Corners::All);
                ColorToken::DownText
            }
            (ButtonKind::On, true) => {
                self.on_button(rect);
                ColorToken::SelectedOptionText
            }
            (ButtonKind::Quiet, true) if self.ctx.is_compact() && !hovered => ColorToken::TextMuted,
            (ButtonKind::Quiet | ButtonKind::Off, enabled) => {
                self.quiet_button(rect, enabled, hovered)
            }
            (_, false) => {
                self.control_edge(control_edge_color(false), rect, Corners::All);
                ColorToken::TextFaint
            }
        }
    }

    fn quiet_button(&mut self, rect: Rect, enabled: bool, hovered: bool) -> ColorToken {
        self.control_hover(hovered && enabled, rect, Corners::All);
        if enabled {
            self.look.roles.text
        } else {
            ColorToken::TextFaint
        }
    }

    fn on_button(&mut self, rect: Rect) {
        let width = self.ctx.length(LengthToken::SelectedOptionUnderlineWidth);
        if width > 0.0 {
            // An icon-only button has no label to underline. Mark the whole bottom edge.
            let height = width.min(rect.height);
            let bar = Rect {
                y: rect.y + rect.height - height,
                height,
                ..rect
            };
            self.push(fill(ColorToken::SelectedOptionUnderline, bar));
        } else {
            self.selected_chrome(rect, Corners::All, true);
        }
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
        // A switch is taller than its label, so the mark and the label sit in its middle.
        let rect = Rect {
            y: rect.y + ((rect.height - float(lines.len()) * line) / 2.0).max(0.0),
            ..rect
        };
        let mark = Rect {
            width: self.ctx.mark_width(checkbox.look),
            height: self.ctx.line_height(),
            ..rect
        };
        let hovered = enabled && self.look.hovered(checkbox.key).is_some();
        self.control_hover(hovered, mark, Corners::All);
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
        self.ring(checkbox.key, mark, Corners::All);
    }

    fn tick_box(&mut self, mark: Rect, checked: bool, enabled: bool) {
        if !checked {
            self.control_edge(control_edge_color(enabled), mark, Corners::All);
            return;
        }
        let body = if enabled {
            ColorToken::Accent
        } else {
            ColorToken::TextFaint
        };
        self.control_fill(body, mark, Corners::All);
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
        self.control_fill(body, track, Corners::All);
        if !on {
            self.control_edge(control_edge_color(enabled), track, Corners::All);
        }
        self.control_fill(knob_color, knob, Corners::All);
    }

    fn swatch<M>(&mut self, swatch: &Swatch<'_, M>, rect: Rect) {
        let enabled = swatch.on_press.is_some();
        // A swatch is a line tall, as its square is.
        let side = rect.height;
        let square = Rect {
            width: side,
            ..rect
        };
        let hovered = enabled && self.look.hovered(swatch.key).is_some();
        self.control_hover(hovered, rect, Corners::All);
        self.control_fill(swatch.paint, square, Corners::All);
        self.control_edge(control_edge_color(enabled), square, Corners::All);
        let indent = side + self.ctx.space(Gap::Small);
        self.label(
            &swatch.label,
            rect,
            indent,
            (self.text_color(enabled), WeightToken::Text),
        );
        self.ring(swatch.key, rect, Corners::All);
    }

    /// A dropdown's outline and chevron around a square of the colour and its name. The square is
    /// as far from the top and bottom as from the left.
    #[cfg(feature = "decorations")]
    fn swatch_field<M>(&mut self, field: &SwatchField<'_, M>, rect: Rect) {
        let enabled = field.on_press.is_some();
        let hovered = enabled && self.look.hovered(field.key).is_some();
        self.control_hover(hovered, rect, Corners::All);
        self.control_edge(control_edge_color(enabled), rect, Corners::All);
        let inset = self.ctx.swatch_field_inset();
        let side = (rect.height - 2.0 * inset).max(0.0);
        let square = Rect {
            x: rect.x + inset,
            y: rect.y + inset,
            width: side,
            height: side,
        };
        self.control_fill(field.paint, square, Corners::All);
        // The outline keeps the square visible when its colour is the background's. `Hover` is
        // translucent, so any other colour still shows through.
        self.control_edge(ColorToken::Hover, square, Corners::All);
        let indent = self.ctx.swatch_field_lead();
        let ink = (self.text_color(enabled), WeightToken::Text);
        self.label(&field.name, rect, indent, ink);
        self.down_chevron(rect);
        self.ring(field.key, rect, Corners::All);
    }

    /// A square of the colour at the left of `rect`, its tick, and its name if that shows.
    #[cfg(feature = "decorations")]
    fn swatch_tile<M>(&mut self, tile: &SwatchTile<'_, M>, rect: Rect) {
        let hovered = self.look.hovered(tile.key).is_some();
        let square = Rect {
            width: rect.height,
            ..rect
        };
        self.control_hover(hovered && tile.shows_name, rect, Corners::All);
        self.control_fill(tile.paint, square, Corners::All);
        // A faint edge at rest, as a swatch field has, and a solid one under the pointer.
        let edge = if hovered && !tile.shows_name {
            self.look.roles.text
        } else {
            ColorToken::Hover
        };
        self.control_edge(edge, square, Corners::All);
        if let Some(color) = tile.tick {
            let at = |x: f32, y: f32| {
                Point::new(square.x + square.width * x, square.y + square.height * y)
            };
            self.push(Command::Polyline {
                stroke: achart_draw::Stroke {
                    color,
                    ..stroke(ColorToken::Text, LengthToken::LineWidth)
                },
                points: vec![at(0.3, 0.52), at(0.44, 0.66), at(0.7, 0.36)],
            });
        }
        if tile.shows_name {
            let indent = square.width + self.ctx.pad_x();
            let ink = (self.look.roles.text, WeightToken::Text);
            self.label(&tile.name, rect, indent, ink);
        }
        self.ring(tile.key, rect, Corners::All);
    }

    /// A dot in the middle of `rect`. Its focus ring lies inside `rect`, because a form puts dots
    /// at its edge.
    #[cfg(feature = "decorations")]
    fn dot<M>(&mut self, dot: &Dot<'_, M>, rect: Rect) {
        let round = (LengthToken::LargeRadius, Corners::All);
        let enabled = dot.on_press.is_some();
        let hovered = enabled && self.look.hovered(dot.key).is_some();
        let focused = self.look.focused(dot.key);
        if hovered {
            self.push(rounded_fill(self.ctx, ColorToken::Hover, rect, round));
        }
        let grown = self.ctx.length(LengthToken::MediumSpace);
        let (side, color) = if hovered || focused {
            (grown, self.look.roles.text)
        } else {
            (grown * 0.75, ColorToken::TextMuted)
        };
        let color = if enabled && !dot.faint {
            color
        } else {
            ColorToken::TextFaint
        };
        let mark = Rect {
            x: rect.x + (rect.width - side) / 2.0,
            y: rect.y + (rect.height - side) / 2.0,
            width: side,
            height: side,
        };
        self.push(rounded_fill(self.ctx, color, mark, round));
        if focused {
            let ring = (ColorToken::Focus, LengthToken::FocusWidth);
            self.push(rounded_outline(self.ctx, ring, rect, round));
        }
    }

    fn segmented<M>(&mut self, choices: &Choices<'_, M>, rect: Rect, widths: &[f32]) {
        let enabled = choices.on_select.is_some();
        self.control_fill(ColorToken::Track, rect, Corners::All);
        let hovered = self.look.hovered(choices.key);
        let mut x = rect.x;
        for (i, (option, &width)) in choices.options.iter().zip(widths).enumerate() {
            let option_rect = Rect { x, width, ..rect };
            let corners = Corners::of_part(i, widths.len());
            x += width;
            if i == choices.selected {
                self.selected_option(option, (option_rect, corners), enabled);
                continue;
            }
            self.control_hover(
                enabled && hovered == Some(Spot::Option(i)),
                option_rect,
                corners,
            );
            let ink = (self.text_color(enabled), WeightToken::Text);
            self.centred_label(option, option_rect, ink);
        }
        self.ring(choices.key, rect, Corners::All);
    }

    fn selected_chrome(&mut self, rect: Rect, corners: Corners, enabled: bool) {
        self.control_fill(ColorToken::SelectedOption, rect, corners);
        let edge = if enabled {
            ColorToken::SelectedOptionEdge
        } else {
            control_edge_color(false)
        };
        self.control_edge(edge, rect, corners);
    }

    fn selected_option(&mut self, option: &str, (rect, corners): (Rect, Corners), enabled: bool) {
        self.selected_chrome(rect, corners, enabled);
        let text = if enabled {
            ColorToken::SelectedOptionText
        } else {
            ColorToken::TextFaint
        };
        self.centred_label(option, rect, (text, WeightToken::Selected));
        let underline = self.ctx.length(LengthToken::SelectedOptionUnderlineWidth);
        if underline > 0.0 {
            let pad = self.ctx.pad_x();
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
        let hovered = enabled && self.look.hovered(choices.key).is_some();
        self.control_hover(hovered, rect, Corners::All);
        self.control_edge(control_edge_color(enabled), rect, Corners::All);
        if let Some(chosen) = choices.options.get(choices.selected) {
            let pad = self.ctx.pad_x();
            self.label(
                chosen,
                rect,
                pad,
                (self.text_color(enabled), WeightToken::Text),
            );
        }
        self.down_chevron(rect);
        self.ring(choices.key, rect, Corners::All);
    }

    /// The chevron at the right end of a control in `rect` that opens something below it.
    fn down_chevron(&mut self, rect: Rect) {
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
    }

    fn text_field<M>(&mut self, field: &TextField<'_, M>, rect: Rect, part: &FieldPart) {
        let enabled = field.on_change.is_some();
        match field.look {
            FieldLook::Box => {
                if self.ctx.is_compact() {
                    self.control_fill(ColorToken::Background, rect, Corners::All);
                }
                self.field_text(field.key, rect, part, enabled);
                self.ring(field.key, rect, Corners::All);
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

    /// A magnifier in `color.text-muted` in the middle of a column one line wide after the
    /// field's left padding.
    fn magnifier(&mut self, rect: Rect) {
        let column = Rect {
            x: rect.x + self.ctx.pad_x(),
            width: self.ctx.line_height(),
            ..rect
        };
        self.icon_in(Icon::SEARCH, column, ColorToken::TextMuted);
    }

    /// One outline round minus, the number with its unit, and plus.
    fn number_field<M>(&mut self, field: &NumberField<'_, M>, rect: Rect, part: &FieldPart) {
        let enabled = field.on_change.is_some();
        let hovered = self.look.hovered(field.key).filter(|_| enabled);
        self.control_hover(hovered.is_some(), rect, Corners::All);
        let right = rect.x + rect.width - part.button;
        for (spot, x, corners) in [
            (Spot::Down, rect.x, Corners::Left),
            (Spot::Up, right, Corners::Right),
        ] {
            let button = Rect {
                x,
                width: part.button,
                ..rect
            };
            let over = hovered == Some(spot);
            self.control_hover(over, button, corners);
            let color = if over || !enabled {
                self.text_color(enabled)
            } else {
                ColorToken::TextMuted
            };
            self.sign(button, spot == Spot::Up, color);
        }
        let divider = |x| [Point::new(x, rect.y), Point::new(x, rect.y + rect.height)];
        let dividers = vec![divider(rect.x + part.button), divider(right)];
        self.push(segments(ColorToken::Divider, dividers));
        self.control_edge(control_edge_color(enabled), rect, Corners::All);
        let text_box = field_box(rect, part);
        self.field_inside_clipped(field.key, text_box, part, enabled);
        if part.unit > 0.0 {
            let color = if enabled {
                ColorToken::TextMuted
            } else {
                ColorToken::TextFaint
            };
            let ink = (LengthToken::TextSm, (color, WeightToken::Text));
            self.sized_label(&field.unit, rect, text_box.x + text_box.width, ink);
        }
        self.ring(field.key, rect, Corners::All);
    }

    /// A minus, or a plus, in the middle of `button`, as large as [`Icon::PLUS`], whose arms are
    /// 4.5 long on its grid of 16.
    fn sign(&mut self, button: Rect, plus: bool, color: ColorToken) {
        let arm = self.ctx.icon_side() * 4.5 / 16.0;
        let (cx, cy) = (
            button.x + button.width / 2.0,
            button.y + button.height / 2.0,
        );
        let mut lines = vec![[Point::new(cx - arm, cy), Point::new(cx + arm, cy)]];
        if plus {
            lines.push([Point::new(cx, cy - arm), Point::new(cx, cy + arm)]);
        }
        self.push(segments(color, lines));
    }

    /// A field's outline, and its text clipped inside it.
    fn field_text(&mut self, key: Key, rect: Rect, part: &FieldPart, enabled: bool) {
        let hovered = enabled && self.look.hovered(key).is_some();
        self.control_hover(hovered, rect, Corners::All);
        self.control_edge(control_edge_color(enabled), rect, Corners::All);
        self.field_inside_clipped(key, rect, part, enabled);
    }

    /// A field's text in its box `rect`, clipped to the box less half its padding on each side.
    fn field_inside_clipped(&mut self, key: Key, rect: Rect, part: &FieldPart, enabled: bool) {
        let pad = self.ctx.pad_x();
        let inside = self.field_inside(key, rect, part, enabled);
        let start = part.lead - pad / 2.0;
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                x: rect.x + start,
                width: (rect.width - start - part.trail / 2.0).max(0.0),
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
        let focused = self.look.focused(key);
        let highlights = focused && part.caret.has_selection() && part.preedit.is_none();
        let origin = Point::new(left, top + part.metrics.ascent);
        let mut inside = if highlights {
            self.selected_field_text(rect, part, (origin, top), enabled)
        } else {
            vec![self.field_label(&part.shown, origin, self.text_color(enabled))]
        };
        if let Some(composing) = part.preedit {
            let y = top + line;
            let underline = [
                Point::new(x(composing.start), y),
                Point::new(x(composing.end), y),
            ];
            inside.push(segments(self.look.roles.text, vec![underline]));
        }
        if focused {
            let at = part.caret_in_shown();
            let caret = Rect {
                x: x(at),
                y: top,
                width: self.ctx.length(LengthToken::ThinLineWidth),
                height: line,
            };
            // The caret reaches right, so at the start of a selection it lies on the highlight.
            let color = if highlights && at == part.caret.selection().0 {
                self.look.roles.selected_row_text
            } else {
                self.look.roles.text
            };
            inside.push(fill(color, caret));
        }
        inside
    }

    /// The highlight of a field's selection, and the text with the selected part in the selected
    /// row's colour. The text starts at `origin`, in a line whose top is at `top`.
    ///
    /// Each part is the whole text, clipped, so the glyphs stay where they are when a selection
    /// starts or ends between two that kern. At an end of the text the selected part runs on to
    /// the field's edge, so a glyph that leans out isn't cut. Right-to-left text starts at the
    /// right.
    fn selected_field_text(
        &self,
        rect: Rect,
        part: &FieldPart,
        (origin, top): (Point, f32),
        enabled: bool,
    ) -> Vec<Command> {
        let (start, end) = part.caret.selection();
        let x = |offset| origin.x + x_at(&part.metrics, offset);
        let edge = rect.x + rect.width;
        // In right-to-left text the selection's start is to the right of its end.
        let mut ends = [start, end];
        ends.sort_by(|&one, &other| x(one).total_cmp(&x(other)));
        let [first, last] = ends;
        let highlight = Rect {
            x: x(first),
            y: top,
            width: x(last) - x(first),
            height: self.ctx.line_height(),
        };
        let mut commands = vec![fill(self.look.roles.selected_row, highlight)];
        let color = self.text_color(enabled);
        let at_end = |offset| offset == 0 || offset == part.shown.len();
        let from = if at_end(first) { rect.x } else { x(first) };
        let to = if at_end(last) { edge } else { x(last) };
        for (color, left, right) in [
            (color, rect.x, from),
            (self.look.roles.selected_row_text, from, to),
            (color, to, edge),
        ] {
            if left < right {
                commands.push(Command::Clip {
                    offset: Point::new(0.0, 0.0),
                    rect: Rect {
                        x: left,
                        width: right - left,
                        ..rect
                    },
                    commands: vec![self.field_label(&part.shown, origin, color)],
                });
            }
        }
        commands
    }

    /// A field's text in `color`, with its baseline starting at `origin`.
    fn field_label(&self, content: &str, origin: Point, color: ColorToken) -> Command {
        let size = self.ctx.length(LengthToken::TextMd);
        text_command(content, origin, size, (color, WeightToken::Text))
    }

    fn list<M>(&mut self, list: &List<'_, M>, rect: Rect, first: usize, offset: f32) {
        let enabled = list.on_select.is_some();
        let row = self.ctx.row_height();
        let hovered = self.look.hovered(list.key);
        let mut inside = Vec::new();
        let mut rules = Vec::new();
        let shown = list.shown_rows(first);
        let grid = rows::RowGrid::of(list, shown.clone());
        for i in shown {
            let content = list.rows.row(i);
            let row_rect = Rect {
                y: rect.y + row * float(i) - offset,
                height: row,
                ..rect
            };
            let mut painter = Painter {
                ctx: self.ctx,
                look: self.look,
                out: &mut inside,
            };
            let over = matches!(hovered, Some(Spot::Row { key, .. }) if key == list.row_key(i));
            let selected = list.selected == Some(i);
            let look = painter.row_ground(row_rect, selected, enabled, enabled && over);
            grid.draw_row(&mut painter, (i, &content), row_rect, look);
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
        self.square_ring(list.key, rect);
    }

    /// A list row's fill, the selected row's or the hover's, and the colours of its text and
    /// its secondary parts.
    fn row_ground(&mut self, rect: Rect, selected: bool, enabled: bool, hovered: bool) -> RowLook {
        if selected {
            self.selected_row(rect);
        } else {
            self.hover_fill(hovered, rect);
        }
        let ink = match (selected, enabled) {
            (_, false) => (ColorToken::TextFaint, self.look.roles.row_weight),
            (true, true) => (
                self.look.roles.selected_row_text,
                self.look.roles.selected_row_weight,
            ),
            (false, true) => (self.look.roles.text, self.look.roles.row_weight),
        };
        let muted = if enabled {
            ColorToken::TextMuted
        } else {
            ColorToken::TextFaint
        };
        RowLook {
            ink,
            muted,
            selected,
        }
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
        self.square_ring(table.key, rect);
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
                self.square_ring(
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
            (_, false) => (ColorToken::TextFaint, self.look.roles.row_weight),
            (true, true) => (
                self.look.roles.selected_row_text,
                self.look.roles.selected_row_weight,
            ),
            (false, true) => (self.look.roles.text, self.look.roles.row_weight),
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
        self.button_label(label, rect, pad, (text, *kind));
        let size = self.ctx.chevron();
        let right = rect.x + rect.width - pad;
        let middle = rect.y + rect.height / 2.0;
        let chevron_color = match (*kind, enabled) {
            (_, false) => ColorToken::TextFaint,
            #[cfg(feature = "decorations")]
            (ButtonKind::Danger, true) => ColorToken::OnAccent,
            (ButtonKind::Primary, true) => ColorToken::OnAccent,
            #[cfg(feature = "decorations")]
            (ButtonKind::Link | ButtonKind::StrongQuiet, true) => ColorToken::TextMuted,
            (
                ButtonKind::Secondary
                | ButtonKind::Quiet
                | ButtonKind::Destructive
                | ButtonKind::Off,
                true,
            ) => ColorToken::TextMuted,
            (ButtonKind::On, true) => ColorToken::SelectedOptionText,
            #[cfg(feature = "decorations")]
            (ButtonKind::Name, true) => self.look.roles.text,
            #[cfg(feature = "decorations")]
            (ButtonKind::DimName, true) => ColorToken::TextMuted,
        };
        self.push(Command::Polyline {
            stroke: stroke(chevron_color, LengthToken::ThinLineWidth),
            points: vec![
                Point::new(right - size, middle - size / 4.0),
                Point::new(right - size / 2.0, middle + size / 4.0),
                Point::new(right, middle - size / 4.0),
            ],
        });
        self.ring(menu.key, rect, Corners::All);
    }

    fn menu_action<M>(&mut self, action: &MenuAction<'_, M>, rect: Rect, highlighted: bool) {
        let enabled = action.on_select.is_some();
        if enabled && highlighted {
            self.list_row_fill(ColorToken::Hover.into(), rect);
        }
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
    #[inline(never)]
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

    /// `content` on one line in the middle of `rect`.
    fn centred_label(&mut self, content: &str, rect: Rect, (color, weight): Ink) {
        let advance = self
            .ctx
            .measure_run(content, LengthToken::TextMd, weight)
            .advance;
        self.label(content, rect, (rect.width - advance) / 2.0, (color, weight));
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

    #[cfg(feature = "row-parts")]
    fn key_label_advance(&self, key: &str) -> f32 {
        self.ctx
            .measure_run(key, LengthToken::TextXs, WeightToken::Text)
            .advance
    }

    #[cfg(feature = "row-parts")]
    /// A key hint's keys in their boxes, then its label, in `color.text-muted`.
    fn key_hint(&mut self, hint: &KeyHint<'_>, rect: Rect) {
        let muted = ColorToken::TextMuted;
        self.key_caps(&hint.keys, rect, rect.x, muted);
        let x = rect.x + self.ctx.key_caps_width(&hint.keys) + self.ctx.space(Gap::Small);
        let ink = (LengthToken::TextSm, (muted, WeightToken::Text));
        self.sized_label(&hint.label, rect, x, ink);
    }

    #[cfg(feature = "row-parts")]
    /// Each key in a box outlined in `color.divider`, its label centred in `muted`, from `x`.
    fn key_caps(&mut self, keys: &[Cow<'_, str>], rect: Rect, mut x: f32, muted: ColorToken) {
        let side = self.ctx.line_height();
        for key in keys {
            let cap = Rect {
                x,
                y: rect.y + (rect.height - side) / 2.0,
                width: self.ctx.key_cap_width(key),
                height: side,
            };
            self.control_edge(ColorToken::Divider, cap, Corners::All);
            let start = cap.x + (cap.width - self.key_label_advance(key)) / 2.0;
            let ink = (LengthToken::TextXs, (muted, WeightToken::Text));
            self.sized_label(key, cap, start, ink);
            x += cap.width + self.ctx.space(Gap::Small);
        }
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

    /// `rect`, a control or a part of one, filled with `color`, its `corners` rounded by
    /// `radius.small`.
    fn control_fill(&mut self, color: impl Into<Paint>, rect: Rect, corners: Corners) {
        let rounding = (LengthToken::SmallRadius, corners);
        self.push(rounded_fill(self.ctx, color, rect, rounding));
    }

    /// The thin outline of a control or a part of one, rounded as [`control_fill`] is.
    ///
    /// [`control_fill`]: Self::control_fill
    fn control_edge(&mut self, color: ColorToken, rect: Rect, corners: Corners) {
        let line = (color, LengthToken::ThinLineWidth);
        let rounding = (LengthToken::SmallRadius, corners);
        self.push(rounded_outline(self.ctx, line, rect, rounding));
    }

    fn control_hover(&mut self, hovered: bool, rect: Rect, corners: Corners) {
        if hovered {
            self.control_fill(ColorToken::Hover, rect, corners);
        }
    }

    /// The fill of a row in a popover's list. Its top and its bottom each move onto a whole pixel,
    /// so the fills of two rows meet and don't overlap where a row isn't a whole number of pixels
    /// high.
    fn list_row_fill(&mut self, color: Paint, rect: Rect) {
        let y = whole(rect.y);
        let height = whole(rect.y + rect.height) - y;
        self.control_fill(color, Rect { y, height, ..rect }, Corners::All);
    }

    /// The focus ring just outside a list, a table or one of its headings, which stay square.
    fn square_ring(&mut self, key: Key, rect: Rect) {
        if self.look.focused(key) {
            self.push(square_focus_ring(self.ctx, rect));
        }
    }

    /// The focus ring just outside a control in `rect`, if the widget with `key` has focus.
    fn ring(&mut self, key: Key, rect: Rect, corners: Corners) {
        if self.look.focused(key) {
            self.push(focus_ring(self.ctx, rect, corners));
        }
    }

    /// The colour of text, or an icon, in `style`.
    fn style_color(&self, style: TextStyle) -> ColorToken {
        match style {
            TextStyle::Body | TextStyle::Heading => self.look.roles.text,
            #[cfg(feature = "decorations")]
            TextStyle::Strong
            | TextStyle::Label
            | TextStyle::Lead
            | TextStyle::Title
            | TextStyle::StrongTag
            | TextStyle::SmallBody
            | TextStyle::Bullet(_) => self.look.roles.text,
            #[cfg(feature = "row-parts")]
            TextStyle::GroupLabel => ColorToken::TextMuted,
            #[cfg(feature = "decorations")]
            TextStyle::Tag | TextStyle::Small | TextStyle::SmallStrong | TextStyle::Code => {
                ColorToken::TextMuted
            }
            TextStyle::Muted => ColorToken::TextMuted,
            #[cfg(feature = "decorations")]
            TextStyle::DangerTag => ColorToken::DownText,
            TextStyle::Warning => ColorToken::DownText,
        }
    }

    fn text_color(&self, enabled: bool) -> ColorToken {
        if enabled {
            self.look.roles.text
        } else {
            ColorToken::TextFaint
        }
    }
}

/// The colour of a control's outline. A disabled control has the faint one of the lines between
/// groups, because `color.text-faint` stands out more than `color.border` does.
const fn control_edge_color(enabled: bool) -> ColorToken {
    if enabled {
        ColorToken::Border
    } else {
        ColorToken::Divider
    }
}

/// The outline of a tag, or `None` for text in another style.
#[cfg(feature = "decorations")]
fn tag_edge(style: TextStyle) -> Option<ColorToken> {
    match style {
        TextStyle::Tag => Some(ColorToken::Border),
        TextStyle::StrongTag => Some(ColorToken::TextMuted),
        TextStyle::DangerTag => Some(ColorToken::Danger),
        TextStyle::Body
        | TextStyle::Strong
        | TextStyle::Label
        | TextStyle::Lead
        | TextStyle::Title
        | TextStyle::Bullet(_)
        | TextStyle::Muted
        | TextStyle::Small
        | TextStyle::SmallBody
        | TextStyle::SmallStrong
        | TextStyle::Code
        | TextStyle::Heading
        | TextStyle::Warning => None,
        #[cfg(feature = "row-parts")]
        TextStyle::GroupLabel => None,
    }
}

#[inline(never)]
pub(crate) fn segments(color: ColorToken, lines: Vec<[Point; 2]>) -> Command {
    Command::Segments {
        stroke: stroke(color, LengthToken::ThinLineWidth),
        segments: lines,
    }
}

/// Text in the interface's font with its baseline starting at `origin`, `size` pixels tall.
#[inline(never)]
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
