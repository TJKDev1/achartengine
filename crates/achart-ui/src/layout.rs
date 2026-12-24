//! Laying a widget tree out: each widget's rectangle in the panel's pixels, and what drawing
//! and input need besides, such as a text's lines or a field's caret.
//!
//! Layout runs in two passes. The first goes bottom up and works out how wide each widget would
//! like to be, once per widget ([`wants`]). The second goes top down with the width each widget
//! gets, and heights come out of it. Every length comes from the theme's [`Lengths`] and every
//! text width from the [`Measure`], through the cache in [`Measures`].
//!
//! The whole tree sits `width.focus` inside the panel, and a scroll area's content as far inside
//! the area, so the focus ring around a widget at an edge isn't clipped.

#[cfg(feature = "row-parts")]
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use achart_draw::Rect;
use achart_draw::text::{Measure, Metrics};
use achart_draw::theme::{FontToken, LengthToken, Lengths, WeightToken};

use crate::draw::shapes::whole;
use crate::edit::{Caret, stops};
use crate::measures::Measures;
use crate::state::{Field, State};
use crate::ui::Roles;
#[cfg(feature = "row-parts")]
use crate::widget::KeyHint;
use crate::widget::{
    Axis, ButtonIcon, ButtonKind, CheckLook, Checkbox, Choices, FieldLook, Gap, Grid, List, Menu,
    MenuTrigger, NumberField, RowHeight, Scroll, Stack, Table, Text, TextField, TextStyle, Track,
    Widget,
};
#[cfg(feature = "decorations")]
use crate::widget::{SwatchField, SwatchTile};

/// How many text sizes wide a text field asks to be.
const FIELD_EMS: f32 = 12.0;
/// How many text sizes wide a number field's box for the number is at least, so the fields of
/// small numbers get one width: 42 pixels in 13 pixel text.
const NUMBER_EMS: f32 = 3.25;
/// How many text sizes wide that box gets for a field with long limits. A longer number scrolls.
const MAX_NUMBER_EMS: f32 = 8.0;
/// How many text sizes wide a swatch field is at least, so short names get fields of one width:
/// 96 pixels in 13 pixel text.
#[cfg(feature = "decorations")]
const SWATCH_FIELD_EMS: f32 = 7.4;
/// Upper limit on a table column's width, in pixels.
pub(crate) const MAX_COLUMN_WIDTH: f32 = 4096.0;

/// The theme's lengths, the measurer and its cache, which every part of layout reads.
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub(crate) lengths: &'a Lengths,
    measure: &'a dyn Measure,
    measures: &'a Measures,
    /// The height of a line of control text, measured once.
    line: f32,
    pub(crate) roles: Roles,
    /// Whether controls are compact.
    compact: bool,
}

/// A widget with its place, and the places of the widgets inside it.
#[derive(Debug)]
pub(crate) struct Laid<'w, M> {
    pub(crate) widget: &'w Widget<'w, M>,
    pub(crate) rect: Rect,
    pub(crate) part: Part,
    pub(crate) children: Vec<Laid<'w, M>>,
}

/// What drawing and input need of a widget besides its rectangle. Offsets in here are relative
/// to the rectangle, so moving a laid widget moves only rectangles.
#[derive(Debug)]
pub(crate) enum Part {
    /// Nothing more.
    None,
    /// A divider standing upright between the groups of a row.
    Upright,
    /// A divider that the card it is in draws, from edge to edge of the card.
    Lifted,
    /// A text's or a checkbox label's lines, each with its width, and the font's ascent and
    /// line height.
    Lines {
        lines: Vec<(String, f32)>,
        ascent: f32,
        line: f32,
    },
    /// The width of a label: a button's, or a dropdown's chosen option.
    Label(f32),
    /// A button with room for its label and shortcut at their natural widths.
    #[cfg(feature = "button-shortcuts")]
    Shortcut { advance: f32, indent: f32 },
    /// Each option's width in a segmented control, from [`option_width`].
    Options(Vec<f32>),
    /// A text or number field.
    Field(FieldPart),
    /// The first row a list shows, and how far the list has scrolled. Only the rows it shows
    /// are read and measured, when they are drawn.
    Rows { first: usize, offset: f32 },
    /// A table's clamped column widths, pinned header height, first visible row and scroll offset.
    Table {
        widths: Vec<f32>,
        header_height: f32,
        first: usize,
        offset: f32,
    },
    /// How far a scroll area has scrolled, and how tall its content is with its padding.
    Scroll { offset: f32, content: f32 },
}

/// What a text or number field shows, and where its caret is.
#[derive(Debug)]
pub(crate) struct FieldPart {
    /// The text being edited: the field's, or what the user typed into a number field.
    pub(crate) text: String,
    /// `text` with the text being composed inserted at the caret.
    pub(crate) shown: String,
    /// `shown` measured.
    pub(crate) metrics: Arc<Metrics>,
    /// Where a caret may stand in `text`.
    pub(crate) stops: Vec<usize>,
    /// The caret in `text`.
    pub(crate) caret: Caret,
    /// The text being composed, if any.
    pub(crate) preedit: Option<Composing>,
    /// How far the text has scrolled left so the caret shows.
    pub(crate) scroll: f32,
    /// The width of the button on each side of a number field, or 0 for a text field.
    pub(crate) button: f32,
    /// The width of a number field's unit and the space after it, or 0.
    pub(crate) unit: f32,
    /// How far the text starts from the left edge of its box: the padding, and a search field's
    /// magnifier. A number starts further in, so it ends at the right.
    pub(crate) lead: f32,
    /// The padding after the text.
    pub(crate) trail: f32,
}

/// Where the text being composed is in a field's `shown` text, and the input method's cursor
/// in it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Composing {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) cursor: Option<(usize, usize)>,
}

/// How wide a widget would like to be, with the same for each widget inside it, in order.
#[derive(Debug)]
pub(crate) struct Wants {
    pub(crate) width: f32,
    children: Vec<Wants>,
}

impl<'a> Ctx<'a> {
    #[cfg(test)]
    pub(crate) fn new(
        lengths: &'a Lengths,
        measure: &'a dyn Measure,
        measures: &'a Measures,
    ) -> Self {
        Self::with_roles(lengths, measure, measures, Roles::default())
    }

    pub(crate) fn with_roles(
        lengths: &'a Lengths,
        measure: &'a dyn Measure,
        measures: &'a Measures,
        roles: Roles,
    ) -> Self {
        let size = lengths.length(LengthToken::TextMd);
        let line = measures
            .get(measure, "", size, (FontToken::Ui, WeightToken::Text))
            .height();
        Self {
            lengths,
            measure,
            measures,
            line,
            roles,
            compact: false,
        }
    }

    /// The same with compact controls, or not.
    pub(crate) fn with_compact(self, compact: bool) -> Self {
        Self { compact, ..self }
    }

    /// Whether controls are compact.
    pub(crate) fn is_compact(&self) -> bool {
        cfg!(feature = "decorations") && self.compact
    }

    /// The size of a button's label.
    pub(crate) fn label_size(&self, kind: ButtonKind) -> LengthToken {
        #[cfg(feature = "decorations")]
        if matches!(kind, ButtonKind::Name | ButtonKind::DimName) {
            return LengthToken::TextMd;
        }
        #[cfg(not(feature = "decorations"))]
        let _ = kind;
        if self.is_compact() {
            LengthToken::TextSm
        } else {
            LengthToken::TextMd
        }
    }

    /// The weight of the label of a button of `kind`.
    pub(crate) fn label_weight(&self, kind: ButtonKind) -> WeightToken {
        match kind {
            ButtonKind::Primary => WeightToken::Label,
            #[cfg(feature = "decorations")]
            ButtonKind::Name => WeightToken::Label,
            #[cfg(feature = "decorations")]
            ButtonKind::Danger | ButtonKind::StrongQuiet => WeightToken::Strong,
            #[cfg(feature = "decorations")]
            ButtonKind::Link | ButtonKind::DimName => WeightToken::Text,
            ButtonKind::Secondary
            | ButtonKind::Quiet
            | ButtonKind::Destructive
            | ButtonKind::On
            | ButtonKind::Off => self.roles.button_weight,
        }
    }

    /// The width of `label` in the open button of a menu, of `kind`.
    fn menu_label(&self, label: &str, kind: ButtonKind) -> f32 {
        self.measure_run(label, LengthToken::TextMd, self.label_weight(kind))
            .advance
    }

    /// The space beside a button's label. A compact link and a name have none, so they line up as
    /// text does.
    fn button_pad(&self, kind: ButtonKind) -> f32 {
        #[cfg(feature = "decorations")]
        if matches!(kind, ButtonKind::Name | ButtonKind::DimName)
            || self.is_compact() && kind == ButtonKind::Link
        {
            return 0.0;
        }
        #[cfg(not(feature = "decorations"))]
        let _ = kind;
        self.pad_x()
    }

    /// How tall a button is.
    pub(crate) fn button_height(&self) -> f32 {
        if self.is_compact() {
            (self.length(LengthToken::ControlHeight) - self.pad_y()).max(self.line)
        } else {
            self.control_height()
        }
    }

    /// How tall a text field is: a little taller than the buttons beside it when compact, since
    /// its text is larger than their labels.
    fn field_height(&self) -> f32 {
        if self.is_compact() {
            self.button_height() + self.pad_y() / 2.0
        } else {
            self.control_height()
        }
    }

    /// The ascent and height of a line of `style` text measured as `metrics`. Small text and tags
    /// use body text's, so they share its baseline.
    #[cfg_attr(
        not(feature = "decorations"),
        expect(clippy::unused_self, reason = "only decorations have small text")
    )]
    fn line_of(&self, style: TextStyle, metrics: &Metrics) -> (f32, f32) {
        #[cfg(feature = "decorations")]
        if matches!(
            style,
            TextStyle::Tag
                | TextStyle::StrongTag
                | TextStyle::DangerTag
                | TextStyle::Small
                | TextStyle::SmallBody
                | TextStyle::SmallStrong
                | TextStyle::Code
        ) {
            let body = self.measure("", TextStyle::Body);
            return (body.ascent, body.height());
        }
        #[cfg(not(feature = "decorations"))]
        let _ = style;
        (metrics.ascent, metrics.height())
    }

    pub(crate) fn length(&self, token: LengthToken) -> f32 {
        self.lengths.length(token)
    }

    pub(crate) fn space(&self, gap: Gap) -> f32 {
        match gap {
            Gap::None => 0.0,
            Gap::Small => self.length(LengthToken::SmallSpace),
            Gap::Medium => self.length(LengthToken::MediumSpace),
            Gap::Large => self.length(LengthToken::LargeSpace),
        }
    }

    /// The space between a control's edge and its label, left and right.
    pub(crate) fn pad_x(&self) -> f32 {
        self.length(LengthToken::MediumSpace)
    }

    /// The space above and below a control's label.
    pub(crate) fn pad_y(&self) -> f32 {
        self.length(LengthToken::SmallSpace)
    }

    /// The width the focus ring takes outside a widget.
    pub(crate) fn ring(&self) -> f32 {
        self.length(LengthToken::FocusWidth).max(0.0)
    }

    /// `content` measured as text in `style`.
    pub(crate) fn measure(&self, content: &str, style: TextStyle) -> Arc<Metrics> {
        let (size, weight) = text_look(style);
        let look = (text_font(style), weight);
        self.measures
            .get(self.measure, content, self.length(size), look)
    }

    pub(crate) fn measure_run(
        &self,
        content: &str,
        size: LengthToken,
        weight: WeightToken,
    ) -> Arc<Metrics> {
        self.measures.get(
            self.measure,
            content,
            self.length(size),
            (FontToken::Ui, weight),
        )
    }

    #[cfg(feature = "row-parts")]
    /// How wide a key's box is: its label in `size.text-xs` with a small space each side, and
    /// at least as wide as a line is high so a one-letter key is square.
    pub(crate) fn key_cap_width(&self, key: &str) -> f32 {
        let label = self
            .measure_run(key, LengthToken::TextXs, WeightToken::Text)
            .advance;
        (label + 2.0 * self.space(Gap::Small)).max(self.line_height())
    }

    #[cfg(feature = "row-parts")]
    /// How wide `keys` are, each in its box, a small space apart.
    pub(crate) fn key_caps_width(&self, keys: &[Cow<'_, str>]) -> f32 {
        let caps: f32 = keys.iter().map(|key| self.key_cap_width(key)).sum();
        caps + self.space(Gap::Small) * float(keys.len().saturating_sub(1))
    }

    #[cfg(feature = "row-parts")]
    /// How wide a [`KeyHint`] is: its keys, a small space, and its label in `size.text-sm`.
    pub(crate) fn key_hint_width(&self, hint: &KeyHint<'_>) -> f32 {
        let label = self
            .measure_run(&hint.label, LengthToken::TextSm, WeightToken::Text)
            .advance;
        self.key_caps_width(&hint.keys) + self.space(Gap::Small) + label
    }

    /// The height of a line of control text: the font's ascent and descent.
    pub(crate) fn line_height(&self) -> f32 {
        self.line
    }

    /// A line and the padding above and below it: the height of a list's, a table's, a menu's
    /// and a dropdown popover's rows, and the least a control may be.
    pub(crate) fn line_box(&self) -> f32 {
        self.line + 2.0 * self.pad_y()
    }

    /// How tall a control is: `size.control`, or [`line_box`](Self::line_box) when its text
    /// needs more, as with a large text scale and a dense theme.
    pub(crate) fn control_height(&self) -> f32 {
        self.length(LengthToken::ControlHeight).max(self.line_box())
    }

    /// The side of the square an icon is drawn in: `size.icon` when finite and positive, or a
    /// line of text.
    pub(crate) fn icon_side(&self) -> f32 {
        Some(self.length(LengthToken::IconSize))
            .filter(|pixels| pixels.is_finite() && *pixels > 0.0)
            .unwrap_or(self.line)
    }

    /// How tall a [`List`] row is: the resolved [`Roles::row_height`](crate::Roles::row_height)
    /// token when finite and positive, or [`line_box`](Self::line_box).
    pub(crate) fn row_height(&self) -> f32 {
        self.roles
            .row_height
            .map(|token| self.length(token))
            .filter(|pixels| pixels.is_finite() && *pixels > 0.0)
            .unwrap_or_else(|| self.line_box())
    }

    /// The side of a checkbox's box, a swatch's square, and the height of a switch.
    pub(crate) fn mark_side(&self) -> f32 {
        self.line
    }

    /// How wide a checkbox's mark is: the box, or the switch twice as wide.
    pub(crate) fn mark_width(&self, look: CheckLook) -> f32 {
        match look {
            CheckLook::Box => self.mark_side(),
            CheckLook::Switch => 2.0 * self.mark_side(),
        }
    }

    /// How far a swatch field's square is from its edges, on three sides.
    #[cfg(feature = "decorations")]
    pub(crate) fn swatch_field_inset(&self) -> f32 {
        self.space(Gap::Small)
    }

    /// How far a swatch field's name starts from its left edge: past the square and the padding.
    #[cfg(feature = "decorations")]
    pub(crate) fn swatch_field_lead(&self) -> f32 {
        self.control_height() - self.swatch_field_inset() + self.pad_x()
    }

    /// The width of a number field's buttons and the side of a swatch tile: a little less than a
    /// control's height.
    pub(crate) fn step_width(&self) -> f32 {
        self.control_height() - self.space(Gap::Small)
    }

    /// The width of a dropdown's arrow.
    pub(crate) fn chevron(&self) -> f32 {
        self.length(LengthToken::MediumSpace)
    }
}

/// How far a text field's text starts from its left edge: the padding, then for a search
/// field a column a line wide for the magnifier, and a gap.
pub(crate) fn field_lead(ctx: Ctx<'_>, look: FieldLook) -> f32 {
    match look {
        FieldLook::Box => ctx.pad_x(),
        FieldLook::Search => ctx.pad_x() + ctx.line_height() + ctx.space(Gap::Medium),
    }
}

/// Minimum width of a table column, in pixels: horizontal padding plus one text line height.
pub(crate) fn min_column_width(ctx: Ctx<'_>) -> f32 {
    let width = 2.0 * ctx.pad_x().max(0.0) + ctx.line_height().max(0.0);
    if width.is_finite() && width > 0.0 {
        width
    } else {
        1.0
    }
}

/// Clamps a table column width into `[min, MAX_COLUMN_WIDTH]`, turning `NaN` into `min`.
pub(crate) fn clamp_column_width(width: f32, min: f32) -> f32 {
    let low = if min.is_finite() && min > 0.0 {
        min
    } else {
        1.0
    };
    let high = MAX_COLUMN_WIDTH.max(low);
    if width.is_nan() {
        low
    } else {
        crate::within(width, low, high)
    }
}

/// Height of a separator row inside a menu popover, in pixels.
pub(crate) fn menu_separator_height(ctx: Ctx<'_>) -> f32 {
    let height = 2.0 * ctx.pad_y().max(0.0) + ctx.length(LengthToken::ThinLineWidth).max(0.0);
    if height.is_finite() && height > 0.0 {
        height
    } else {
        1.0
    }
}

/// The rectangle of column `column`'s heading inside a laid table.
pub(crate) fn table_header_rect(
    table_rect: Rect,
    widths: &[f32],
    header_height: f32,
    column: usize,
) -> Option<Rect> {
    let &width = widths.get(column)?;
    let x = table_rect.x + widths.get(..column)?.iter().sum::<f32>();
    Some(Rect {
        x,
        y: table_rect.y,
        width,
        height: header_height,
    })
}

impl Ctx<'_> {
    #[cfg(feature = "decorations")]
    pub(crate) fn dot_size(self) -> f32 {
        // Round the square to whole pixels without std.
        let side = self.length(LengthToken::TextMd) * 0.4 + 0.5;
        side - side % 1.0
    }

    /// Space before, after and above the lines. The bottom padding matches the top.
    #[cfg_attr(
        not(feature = "decorations"),
        expect(
            clippy::unused_self,
            reason = "only decorations use the theme's spacing"
        )
    )]
    pub(crate) fn text_padding(self, style: TextStyle) -> (f32, f32, f32) {
        match style {
            #[cfg(feature = "decorations")]
            TextStyle::Tag | TextStyle::StrongTag | TextStyle::DangerTag => {
                // Room for the round ends, which cut into the corners of the label's box.
                let pad = 1.5 * self.space(Gap::Small);
                (pad, pad, self.length(LengthToken::ThinLineWidth))
            }
            #[cfg(feature = "decorations")]
            TextStyle::Bullet(_) => (self.dot_size() + 2.0 * self.space(Gap::Small), 0.0, 0.0),
            #[cfg(feature = "decorations")]
            TextStyle::Strong
            | TextStyle::Label
            | TextStyle::Small
            | TextStyle::SmallBody
            | TextStyle::SmallStrong
            | TextStyle::Code
            | TextStyle::Lead
            | TextStyle::Title => (0.0, 0.0, 0.0),
            #[cfg(feature = "row-parts")]
            TextStyle::GroupLabel => (0.0, 0.0, 0.0),
            TextStyle::Body | TextStyle::Heading | TextStyle::Muted | TextStyle::Warning => {
                (0.0, 0.0, 0.0)
            }
        }
    }
}

/// The size and weight of text in `style`.
pub(crate) fn text_look(style: TextStyle) -> (LengthToken, WeightToken) {
    match style {
        TextStyle::Body | TextStyle::Muted | TextStyle::Warning => {
            (LengthToken::TextMd, WeightToken::Text)
        }
        #[cfg(feature = "decorations")]
        TextStyle::Strong => (LengthToken::TextMd, WeightToken::Strong),
        #[cfg(feature = "decorations")]
        TextStyle::Label => (LengthToken::TextMd, WeightToken::Label),
        #[cfg(feature = "row-parts")]
        TextStyle::GroupLabel => (LengthToken::TextMd, WeightToken::Label),
        #[cfg(feature = "decorations")]
        TextStyle::Bullet(_) => (LengthToken::TextMd, WeightToken::Text),
        #[cfg(feature = "decorations")]
        TextStyle::Tag | TextStyle::StrongTag | TextStyle::DangerTag => {
            (LengthToken::TextXs, WeightToken::Text)
        }
        #[cfg(feature = "decorations")]
        TextStyle::Small | TextStyle::SmallBody | TextStyle::Code => {
            (LengthToken::TextSm, WeightToken::Text)
        }
        #[cfg(feature = "decorations")]
        TextStyle::SmallStrong => (LengthToken::TextSm, WeightToken::Strong),
        #[cfg(feature = "decorations")]
        TextStyle::Lead => (LengthToken::TextLg, WeightToken::Label),
        #[cfg(feature = "decorations")]
        TextStyle::Title => (LengthToken::TextXl, WeightToken::Strong),
        TextStyle::Heading => (LengthToken::TextLg, WeightToken::Strong),
    }
}

/// The font of text in `style`.
pub(crate) fn text_font(style: TextStyle) -> FontToken {
    #[cfg(feature = "decorations")]
    if style == TextStyle::Code {
        return FontToken::Mono;
    }
    #[cfg(not(feature = "decorations"))]
    let _ = style;
    FontToken::Ui
}

/// Lays `root` out in a panel `width` pixels wide, `width.focus` inside its edges.
pub(crate) fn lay_out<'w, M>(
    ctx: Ctx<'_>,
    state: &State,
    root: &'w Widget<'w, M>,
    width: f32,
) -> Laid<'w, M> {
    let slot = Slot {
        x: 0.0,
        y: 0.0,
        width,
    };
    let wants = wants(ctx, root);
    Placer { ctx, state }.place(root, &wants, slot.inside(ctx.ring()))
}

impl<M> Laid<'_, M> {
    /// Leaves the dividers directly in this column for its card to draw, and gives the middle of
    /// each, from top to bottom. Other widgets, and the dividers of a column inside, stay as they are.
    pub(crate) fn lift_dividers(&mut self) -> Vec<f32> {
        if !matches!(self.widget, Widget::Stack(stack) if stack.axis == Axis::Column) {
            return Vec::new();
        }
        let dividers = self
            .children
            .iter_mut()
            .filter(|laid| matches!(laid.widget, Widget::Divider));
        dividers
            .map(|laid| {
                laid.part = Part::Lifted;
                laid.rect.y + laid.rect.height / 2.0
            })
            .collect()
    }
}

/// How wide `widget` and each widget inside it would like to be, measuring each once.
pub(crate) fn wants<M>(ctx: Ctx<'_>, widget: &Widget<'_, M>) -> Wants {
    let leaf = |width| Wants {
        width,
        children: Vec::new(),
    };
    match widget {
        Widget::Scroll(scroll) => {
            let child = wants(ctx, &scroll.child);
            Wants {
                width: child.width + 2.0 * ctx.ring(),
                children: alloc::vec![child],
            }
        }
        Widget::Stack(stack) => stack_wants(ctx, stack),
        Widget::Grid(grid) => grid_wants(ctx, grid),
        Widget::Menu(menu) => match &menu.trigger {
            MenuTrigger::Button { .. } => leaf(leaf_width(ctx, widget)),
            MenuTrigger::Context(child) => {
                let child = wants(ctx, child);
                Wants {
                    width: child.width,
                    children: alloc::vec![child],
                }
            }
        },
        Widget::Text(_)
        | Widget::Icon(_)
        | Widget::Button(_)
        | Widget::Checkbox(_)
        | Widget::TextField(_)
        | Widget::NumberField(_)
        | Widget::Segmented(_)
        | Widget::Dropdown(_)
        | Widget::Swatch(_)
        | Widget::List(_)
        | Widget::Table(_)
        | Widget::Fill
        | Widget::Divider => leaf(leaf_width(ctx, widget)),
        #[cfg(feature = "decorations")]
        Widget::SwatchField(_) | Widget::Dot(_) | Widget::SwatchTile(_) => {
            leaf(leaf_width(ctx, widget))
        }
        #[cfg(feature = "row-parts")]
        Widget::KeyHint(_) => leaf(leaf_width(ctx, widget)),
        #[cfg(feature = "button-shortcuts")]
        Widget::ButtonWithShortcut(..) => leaf(leaf_width(ctx, widget)),
    }
}

fn stack_wants<M>(ctx: Ctx<'_>, stack: &Stack<'_, M>) -> Wants {
    let children: Vec<Wants> = stack
        .children
        .iter()
        .map(|child| wants(ctx, child))
        .collect();
    let widths = children.iter().map(|child| child.width);
    let inner = match stack.axis {
        Axis::Row => widths.sum::<f32>() + gaps(ctx.space(stack.gap), children.len()),
        Axis::Column => widths.fold(0.0, f32::max),
    };
    Wants {
        width: inner + 2.0 * ctx.space(stack.padding),
        children,
    }
}

fn grid_wants<M>(ctx: Ctx<'_>, grid: &Grid<'_, M>) -> Wants {
    let children: Vec<Wants> = grid
        .children
        .iter()
        .map(|child| wants(ctx, child))
        .collect();
    let widths = column_widths(ctx, grid, &children);
    Wants {
        width: widths.iter().sum::<f32>() + gaps(ctx.space(grid.gap), widths.len()),
        children,
    }
}

/// The button's width before any shortcut, and the width of its visible label.
fn button_layout<M>(ctx: Ctx<'_>, button: &crate::Button<'_, M>) -> (f32, f32) {
    let before = match button.icon {
        ButtonIcon::None => 0.0,
        ButtonIcon::Before(_) => ctx.icon_side() + ctx.space(Gap::Small),
        ButtonIcon::Only(_) => return (ctx.button_height(), 0.0),
    };
    let label = ctx
        .measure_run(
            &button.label,
            ctx.label_size(button.kind),
            ctx.label_weight(button.kind),
        )
        .advance;
    (before + label + 2.0 * ctx.button_pad(button.kind), label)
}

/// The natural width and text positions when the button gets all the space it asks for.
#[cfg(feature = "button-shortcuts")]
fn shortcut_layout<M>(ctx: Ctx<'_>, button: &crate::Button<'_, M>, shortcut: &str) -> (f32, Part) {
    let (width, label) = button_layout(ctx, button);
    if shortcut.is_empty() || matches!(button.icon, ButtonIcon::Only(_)) {
        return (width, Part::Label(label));
    }
    let gap = ctx.space(Gap::Small);
    let hint = ctx.measure(shortcut, TextStyle::Muted).advance;
    let advance = label + gap + hint;
    let indent = width - ctx.pad_x() + gap;
    (width + gap + hint, Part::Shortcut { advance, indent })
}

/// How wide a widget with no widgets inside it would like to be.
fn leaf_width<M>(ctx: Ctx<'_>, widget: &Widget<'_, M>) -> f32 {
    let pad = ctx.pad_x();
    let label = |content: &str| ctx.measure(content, TextStyle::Body).advance;
    match widget {
        Widget::Text(text) => {
            let (left, right, _) = ctx.text_padding(text.style);
            ctx.measure(&text.content, text.style).advance + left + right
        }
        #[cfg(feature = "row-parts")]
        Widget::KeyHint(hint) => ctx.key_hint_width(hint),
        Widget::Icon(_) => ctx.icon_side(),
        Widget::Button(button) => button_layout(ctx, button).0,
        #[cfg(feature = "button-shortcuts")]
        Widget::ButtonWithShortcut(button, shortcut) => shortcut_layout(ctx, button, shortcut).0,
        Widget::Checkbox(checkbox) => {
            ctx.mark_width(checkbox.look) + ctx.space(Gap::Small) + label(&checkbox.label)
        }
        Widget::TextField(_) | Widget::List(_) => FIELD_EMS * ctx.length(LengthToken::TextMd),
        Widget::Table(table) => {
            if table.columns.is_empty() {
                FIELD_EMS * ctx.length(LengthToken::TextMd)
            } else {
                let min = min_column_width(ctx);
                table
                    .columns
                    .iter()
                    .map(|col| clamp_column_width(col.width, min))
                    .sum()
            }
        }
        Widget::Menu(menu) => match &menu.trigger {
            MenuTrigger::Button { label: text, kind } => {
                ctx.menu_label(text, *kind) + 2.0 * pad + ctx.space(Gap::Small) + ctx.chevron()
            }
            MenuTrigger::Context(_) => 0.0,
        },
        Widget::NumberField(field) => {
            number_width(ctx, field) + 2.0 * ctx.step_width() + unit_width(ctx, field)
        }
        Widget::Segmented(choices) => choices
            .options
            .iter()
            .map(|option| option_width(ctx, option))
            .sum(),
        Widget::Dropdown(choices) => dropdown_width(ctx, choices),
        Widget::Swatch(swatch) => ctx.mark_side() + ctx.space(Gap::Small) + label(&swatch.label),
        #[cfg(feature = "decorations")]
        Widget::SwatchField(field) => swatch_field_width(ctx, field),
        #[cfg(feature = "decorations")]
        Widget::Dot(_) => ctx.icon_side(),
        #[cfg(feature = "decorations")]
        Widget::SwatchTile(tile) => swatch_tile_width(ctx, tile),
        // A line wide in a row; a column gives every widget its whole width anyway.
        Widget::Divider => ctx.length(LengthToken::ThinLineWidth).max(0.0),
        Widget::Scroll(_) | Widget::Stack(_) | Widget::Grid(_) | Widget::Fill => 0.0,
    }
}

/// The width of a number field's box for the number: room for either limit, from [`NUMBER_EMS`]
/// to [`MAX_NUMBER_EMS`], so the field keeps its width while the number changes. A field without
/// a limit gets the most.
fn number_width<M>(ctx: Ctx<'_>, field: &NumberField<'_, M>) -> f32 {
    let size = ctx.length(LengthToken::TextMd);
    if !(field.min.is_finite() && field.max.is_finite()) {
        return whole(MAX_NUMBER_EMS * size);
    }
    let limits = [field.min, field.max].map(|limit| {
        let text = crate::number::format(limit, field.step);
        ctx.measure(&text, TextStyle::Body).advance
    });
    let padded = limits.into_iter().fold(0.0, f32::max) + ctx.pad_x() + ctx.space(Gap::Small);
    whole(crate::within(
        padded,
        NUMBER_EMS * size,
        MAX_NUMBER_EMS * size,
    ))
}

/// The width of a number field's unit, in `size.text-sm`, and the space after it, or 0 without a
/// unit.
fn unit_width<M>(ctx: Ctx<'_>, field: &NumberField<'_, M>) -> f32 {
    if field.unit.is_empty() {
        return 0.0;
    }
    let unit = ctx.measure_run(&field.unit, LengthToken::TextSm, WeightToken::Text);
    whole(unit.advance + ctx.pad_x())
}

/// The square, and the name with padding on both sides if it shows.
#[cfg(feature = "decorations")]
fn swatch_tile_width<M>(ctx: Ctx<'_>, tile: &SwatchTile<'_, M>) -> f32 {
    if !tile.shows_name {
        return ctx.step_width();
    }
    ctx.step_width() + ctx.measure(&tile.name, TextStyle::Body).advance + 2.0 * ctx.pad_x()
}

/// The height of a dot or a swatch tile, which is also the width of its square.
#[cfg(feature = "decorations")]
fn square_side<M>(ctx: Ctx<'_>, widget: &Widget<'_, M>) -> f32 {
    if matches!(widget, Widget::Dot(_)) {
        ctx.icon_side()
    } else {
        ctx.step_width()
    }
}

/// As wide as a dropdown's widest option, so choosing one doesn't move its edge.
fn dropdown_width<M>(ctx: Ctx<'_>, choices: &Choices<'_, M>) -> f32 {
    let widest = choices
        .options
        .iter()
        .map(|option| ctx.measure(option, TextStyle::Body).advance)
        .fold(0.0, f32::max);
    widest + 2.0 * ctx.pad_x() + ctx.space(Gap::Small) + ctx.chevron()
}

/// Room for the square, the name and the chevron, but at least [`SWATCH_FIELD_EMS`].
#[cfg(feature = "decorations")]
fn swatch_field_width<M>(ctx: Ctx<'_>, field: &SwatchField<'_, M>) -> f32 {
    let least = whole(SWATCH_FIELD_EMS * ctx.length(LengthToken::TextMd));
    let name = ctx.measure(&field.name, TextStyle::Body).advance;
    (ctx.swatch_field_lead() + name + ctx.chevron() + 2.0 * ctx.pad_x()).max(least)
}

/// The space `count` widgets leave between them.
fn gaps(gap: f32, count: usize) -> f32 {
    gap * float(count.saturating_sub(1))
}

/// How wide each column of `grid` asks to be, given what its `children` ask. A column with a set
/// width grows only for a widget that doesn't wrap. A column without one is as wide as its widest
/// widget.
fn column_widths<M>(ctx: Ctx<'_>, grid: &Grid<'_, M>, children: &[Wants]) -> Vec<f32> {
    (0..grid.columns.max(1).min(children.len()))
        .map(|column| match set_width(ctx, track(grid, column)) {
            Some(width) => widest(grid, children, column, |child| !bends(child)).max(width),
            None => widest(grid, children, column, |_| true),
        })
        .collect()
}

/// The largest width asked for by the widgets of `column` that `counts` accepts, or 0 if it
/// accepts none.
fn widest<'a, M>(
    grid: &Grid<'a, M>,
    children: &[Wants],
    column: usize,
    counts: impl Fn(&Widget<'a, M>) -> bool,
) -> f32 {
    grid.children
        .iter()
        .zip(children)
        .skip(column)
        .step_by(grid.columns.max(1))
        .filter(|(child, _)| counts(child))
        .map(|(_, wants)| wants.width)
        .fold(0.0, f32::max)
}

/// How wide each column of `grid` is in `room`, with `spacing` between them.
///
/// When the columns ask for more than `room`, a column with a control in it first gives up any set
/// width its controls don't need, so the controls stay in place. If that isn't enough, the columns
/// of only wrapping text get narrower, the widest first. Room left over goes to [`stretch`].
fn fit_columns<M>(
    ctx: Ctx<'_>,
    grid: &Grid<'_, M>,
    children: &[Wants],
    (room, spacing): (f32, f32),
) -> Vec<f32> {
    let mut widths = column_widths(ctx, grid, children);
    // Summed as `grid_wants` does, so a grid as wide as it asked to be lacks exactly nothing.
    let mut lack = widths.iter().sum::<f32>() + spacing - room;
    let wrapping: Vec<bool> = (0..widths.len())
        .map(|column| {
            let is_set = set_width(ctx, track(grid, column)).is_some();
            grid.children
                .iter()
                .skip(column)
                .step_by(grid.columns.max(1))
                .all(|child| if is_set { bends(child) } else { wraps(child) })
        })
        .collect();
    for (column, (width, &only_wraps)) in widths.iter_mut().zip(&wrapping).enumerate() {
        if !only_wraps && set_width(ctx, track(grid, column)).is_some() {
            let spare = *width - widest(grid, children, column, |child| !bends(child));
            let cut = spare.min(lack).max(0.0);
            *width -= cut;
            lack -= cut;
        }
    }
    let shrinkable: Vec<f32> = widths
        .iter()
        .zip(&wrapping)
        .filter_map(|(&width, &only_wraps)| only_wraps.then_some(width))
        .collect();
    let cap = shrink_to(&shrinkable, lack);
    for (width, &only_wraps) in widths.iter_mut().zip(&wrapping) {
        if only_wraps {
            *width = width.min(cap);
        }
    }
    let left_over = room - widths.iter().sum::<f32>() - spacing;
    stretch(grid, &mut widths, left_over.max(0.0));
    widths
}

/// Shares `left_over` among the columns that fill, or gives it to the last if none does.
fn stretch<M>(grid: &Grid<'_, M>, widths: &mut [f32], left_over: f32) {
    let last = widths.len().saturating_sub(1);
    let fills = |column: usize| track(grid, column) == Track::Fill;
    let filling = (0..widths.len()).filter(|&column| fills(column)).count();
    for (column, width) in widths.iter_mut().enumerate() {
        if fills(column) {
            *width += left_over / float(filling);
        } else if filling == 0 && column == last {
            *width += left_over;
        }
    }
}

fn track<M>(grid: &Grid<'_, M>, column: usize) -> Track {
    grid.widths.get(column).copied().unwrap_or_default()
}

/// The width a `Length` or `Ems` track sets, or `None` for one sized by its content. A width that
/// is negative or not a number counts as 0.
fn set_width(ctx: Ctx<'_>, track: Track) -> Option<f32> {
    let width = match track {
        Track::Fit | Track::Fill => return None,
        Track::Length(token) => ctx.length(token),
        Track::Ems(ems) => whole(ems * ctx.length(LengthToken::TextMd)),
    };
    Some(width.max(0.0))
}

/// The least height of `row` in a grid whose rows are `rows` tall. A row of only texts has none,
/// so a note stays close to the field above it.
fn least_height<M>(ctx: Ctx<'_>, rows: RowHeight, row: &[Widget<'_, M>]) -> f32 {
    let only_texts = row.iter().all(|child| matches!(child, Widget::Text(_)));
    match rows {
        RowHeight::Control(space) if !only_texts => ctx.control_height() + 2.0 * ctx.space(space),
        RowHeight::Control(_) | RowHeight::Fit => 0.0,
    }
}

/// `n` as pixels or a count of them.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of widgets, rows and options stay far below 2^24"
)]
pub(crate) const fn float(n: usize) -> f32 {
    n as f32
}

/// The whole number of times `part` fits in `whole`, 0 if `whole` isn't positive.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the cast floors the quotient, and saturates: a negative one or NaN gives 0"
)]
pub(crate) fn fits(whole: f32, part: f32) -> usize {
    (whole / part) as usize
}

struct Placer<'s, 'c> {
    ctx: Ctx<'c>,
    state: &'s State,
}

/// Where a widget goes: its top left corner and the width it gets. Its height comes out of
/// placing it.
#[derive(Clone, Copy, Debug)]
struct Slot {
    x: f32,
    y: f32,
    width: f32,
}

impl Slot {
    const fn rect(self, height: f32) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height,
        }
    }

    /// The slot with `padding` taken off every side.
    fn inside(self, padding: f32) -> Self {
        Self {
            x: self.x + padding,
            y: self.y + padding,
            width: self.width - 2.0 * padding,
        }
    }
}

impl Placer<'_, '_> {
    fn place<'w, M>(&self, widget: &'w Widget<'w, M>, wants: &Wants, slot: Slot) -> Laid<'w, M> {
        let ctx = self.ctx;
        // A control is as wide as it asks to be, unless its slot is narrower.
        let natural = Slot {
            width: wants.width.min(slot.width),
            ..slot
        };
        let leaf = |height: f32, part: Part| laid(widget, natural.rect(height), part);
        let label = |content: &str| Part::Label(ctx.measure(content, TextStyle::Body).advance);
        match widget {
            Widget::Text(text) => self.text(widget, text, slot),
            Widget::Icon(_) => leaf(ctx.icon_side(), Part::None),
            Widget::Button(button) => leaf(
                ctx.button_height(),
                Part::Label(button_layout(ctx, button).1),
            ),
            #[cfg(feature = "button-shortcuts")]
            Widget::ButtonWithShortcut(button, shortcut) => {
                let part = if natural.width < wants.width {
                    Part::Label(button_layout(ctx, button).1)
                } else {
                    shortcut_layout(ctx, button, shortcut).1
                };
                leaf(ctx.control_height(), part)
            }
            Widget::Checkbox(checkbox) => self.checkbox(widget, checkbox, natural),
            Widget::Swatch(_) => leaf(ctx.line_height(), Part::None),
            #[cfg(feature = "decorations")]
            Widget::SwatchField(_) => leaf(ctx.control_height(), Part::None),
            #[cfg(feature = "decorations")]
            Widget::Dot(_) | Widget::SwatchTile(_) => leaf(square_side(ctx, widget), Part::None),
            #[cfg(feature = "row-parts")]
            Widget::KeyHint(_) => leaf(ctx.line_height(), Part::None),
            Widget::Segmented(choices) => leaf(ctx.control_height(), options(ctx, choices)),
            Widget::Dropdown(choices) => {
                let chosen = choices.options.get(choices.selected);
                leaf(ctx.control_height(), label(chosen.map_or("", |c| c)))
            }
            Widget::TextField(field) => {
                let part = self.text_field(field, slot.width);
                laid(widget, slot.rect(ctx.field_height()), Part::Field(part))
            }
            Widget::NumberField(field) => {
                let part = self.number_field(field, natural.width);
                laid(
                    widget,
                    natural.rect(ctx.control_height()),
                    Part::Field(part),
                )
            }
            Widget::List(list) => self.list(widget, list, slot),
            Widget::Table(table) => self.table(widget, table, slot),
            Widget::Menu(menu) => self.menu(widget, menu, wants, slot),
            Widget::Scroll(scroll) => self.scroll(widget, scroll, wants, slot),
            Widget::Stack(stack) => self.stack(widget, stack, wants, slot),
            Widget::Grid(grid) => self.grid(widget, grid, wants, slot),
            Widget::Fill => laid(widget, slot.rect(0.0), Part::None),
            Widget::Divider => {
                let height = ctx.length(LengthToken::ThinLineWidth);
                laid(widget, slot.rect(height), Part::None)
            }
        }
    }

    fn text<'w, M>(&self, widget: &'w Widget<'w, M>, text: &Text<'_>, slot: Slot) -> Laid<'w, M> {
        let metrics = self.ctx.measure(&text.content, text.style);
        let (left, right, top) = self.ctx.text_padding(text.style);
        let lines = wrap(
            &text.content,
            &metrics,
            (slot.width - left - right).max(0.0),
        );
        let (ascent, line) = self.ctx.line_of(text.style, &metrics);
        let mut height = float(lines.len()) * line + 2.0 * top;
        let rule = self.ctx.length(LengthToken::HeadingRuleWidth);
        if text.style == TextStyle::Heading && rule > 0.0 {
            height += self.ctx.space(Gap::Small) + rule;
        }
        let part = Part::Lines {
            lines,
            ascent,
            line,
        };
        laid(widget, slot.rect(height), part)
    }

    /// A checkbox, with its label wrapped beside its mark, as tall as the label's lines.
    fn checkbox<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        checkbox: &Checkbox<'_, M>,
        slot: Slot,
    ) -> Laid<'w, M> {
        let indent = self.ctx.mark_width(checkbox.look) + self.ctx.space(Gap::Small);
        let metrics = self.ctx.measure(&checkbox.label, TextStyle::Body);
        let lines = wrap(&checkbox.label, &metrics, slot.width - indent);
        let label = float(lines.len()) * metrics.height();
        // A switch is a control, so it is `size.control` tall and lines up with the fields
        // beside it. It has no padding of its own, so its label alone sets the least height.
        let height = match checkbox.look {
            CheckLook::Box => label,
            CheckLook::Switch => label.max(self.ctx.length(LengthToken::ControlHeight)),
        };
        let part = Part::Lines {
            lines,
            ascent: metrics.ascent,
            line: metrics.height(),
        };
        laid(widget, slot.rect(height), part)
    }

    fn text_field<M>(&self, field: &TextField<'_, M>, width: f32) -> FieldPart {
        let state = self.state.field(field.key);
        let lead = field_lead(self.ctx, field.look);
        let inner = width - lead - self.ctx.pad_x();
        let mut part = self.field_part(String::from(field.text.as_ref()), state, inner);
        part.lead = lead;
        part
    }

    fn number_field<M>(&self, field: &NumberField<'_, M>, width: f32) -> FieldPart {
        let state = self.state.field(field.key);
        let text = state
            .and_then(|state| state.draft.clone())
            .unwrap_or_else(|| crate::number::format(field.value, field.step));
        // A field too narrow for its buttons is all buttons.
        let button = self.ctx.step_width().min(width / 2.0);
        // Without room for both, the number matters more than its unit.
        let number = number_width(self.ctx, field);
        let unit = Some(unit_width(self.ctx, field))
            .filter(|unit| number + 2.0 * button + unit <= width)
            .unwrap_or(0.0);
        let trail = self.ctx.space(Gap::Small);
        let inner = width - 2.0 * button - unit - self.ctx.pad_x() - trail;
        let part = self.field_part(text, state, inner);
        FieldPart {
            button,
            unit,
            lead: part.lead + (inner - part.metrics.advance).max(0.0),
            trail,
            ..part
        }
    }

    /// The field's text with what is being composed, measured, and scrolled so the caret shows
    /// in `inner` pixels, with a text field's paddings and no buttons.
    fn field_part(&self, text: String, state: Option<&Field>, inner: f32) -> FieldPart {
        let caret = state
            .map_or(Caret::default(), |field| field.caret)
            .within(&text);
        let mut shown = text.clone();
        let mut preedit = None;
        if let Some(composing) = state
            .and_then(|field| field.preedit.as_ref())
            .filter(|p| !p.text.is_empty())
        {
            shown.insert_str(caret.caret, &composing.text);
            preedit = Some(Composing {
                start: caret.caret,
                end: caret.caret + composing.text.len(),
                cursor: composing.cursor,
            });
        }
        let metrics = self.ctx.measure(&shown, TextStyle::Body);
        let stops = stops(&text, &metrics);
        let mut part = FieldPart {
            text,
            shown,
            metrics,
            stops,
            caret,
            preedit,
            scroll: state.map_or(0.0, |field| field.scroll),
            button: 0.0,
            unit: 0.0,
            lead: self.ctx.pad_x(),
            trail: self.ctx.pad_x(),
        };
        part.scroll = scroll_to_caret(&part, inner);
        part
    }

    fn list<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        list: &List<'_, M>,
        slot: Slot,
    ) -> Laid<'w, M> {
        let row = self.ctx.row_height();
        let height = row * float(list.shown);
        let content = row * float(list.rows.len());
        let offset = crate::within(
            self.state.scroll(list.key),
            0.0,
            (content - height).max(0.0),
        );
        let first = fits(offset, row);
        laid(widget, slot.rect(height), Part::Rows { first, offset })
    }

    fn table<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        table: &Table<'_, M>,
        slot: Slot,
    ) -> Laid<'w, M> {
        let min = min_column_width(self.ctx);
        let widths: Vec<f32> = table
            .columns
            .iter()
            .map(|col| clamp_column_width(col.width, min))
            .collect();
        let header_height = if widths.is_empty() {
            0.0
        } else {
            self.ctx.line_box()
        };
        let row = self.ctx.row_height();
        let body_height = row * float(table.shown);
        let content = row * float(table.rows.len());
        let max_offset = if widths.is_empty() || table.shown == 0 {
            0.0
        } else {
            (content - body_height).max(0.0)
        };
        let offset = crate::within(self.state.scroll(table.key), 0.0, max_offset);
        let first = fits(offset, row);
        laid(
            widget,
            slot.rect(header_height + body_height),
            Part::Table {
                widths,
                header_height,
                first,
                offset,
            },
        )
    }

    fn menu<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        menu: &'w Menu<'w, M>,
        wants: &Wants,
        slot: Slot,
    ) -> Laid<'w, M> {
        match &menu.trigger {
            MenuTrigger::Button { label, kind } => {
                let natural = Slot {
                    width: wants.width.min(slot.width),
                    ..slot
                };
                laid(
                    widget,
                    natural.rect(self.ctx.control_height()),
                    Part::Label(self.ctx.menu_label(label, *kind)),
                )
            }
            MenuTrigger::Context(child) => {
                let Some(child_wants) = wants.children.first() else {
                    return laid(widget, slot.rect(0.0), Part::None);
                };
                let placed = self.place(child, child_wants, slot);
                let rect = placed.rect;
                let mut node = laid(widget, rect, Part::None);
                node.children.push(placed);
                node
            }
        }
    }

    fn scroll<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        scroll: &'w Scroll<'w, M>,
        wants: &Wants,
        slot: Slot,
    ) -> Laid<'w, M> {
        let ring = self.ctx.ring();
        let Some(child_wants) = wants.children.first() else {
            return laid(widget, slot.rect(scroll.height), Part::None);
        };
        let mut child = self.place(&scroll.child, child_wants, slot.inside(ring));
        let content = child.rect.height + 2.0 * ring;
        let height = content.min(scroll.height.max(0.0));
        let offset = crate::within(
            self.state.scroll(scroll.key),
            0.0,
            (content - height).max(0.0),
        );
        child.shift(-offset);
        let part = Part::Scroll { offset, content };
        let mut laid = laid(widget, slot.rect(height), part);
        laid.children.push(child);
        laid
    }

    fn stack<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        stack: &'w Stack<'w, M>,
        wants: &Wants,
        slot: Slot,
    ) -> Laid<'w, M> {
        let padding = self.ctx.space(stack.padding);
        let inner = slot.inside(padding);
        let gap = self.ctx.space(stack.gap);
        let children = stack.children.iter().zip(&wants.children);
        let (children, height) = match stack.axis {
            Axis::Row => self.row(children, inner, gap),
            Axis::Column => self.column(children, inner, gap),
        };
        let mut laid = laid(widget, slot.rect(height + 2.0 * padding), Part::None);
        laid.children = children;
        laid
    }

    fn column<'w, 'n, M: 'w>(
        &self,
        children: impl Iterator<Item = (&'w Widget<'w, M>, &'n Wants)>,
        slot: Slot,
        gap: f32,
    ) -> (Vec<Laid<'w, M>>, f32) {
        let mut placed: Vec<Laid<'w, M>> = Vec::new();
        let mut bottom = slot.y;
        for (child, wants) in children {
            let y = if placed.is_empty() {
                slot.y
            } else {
                bottom + gap
            };
            let child = self.place(child, wants, Slot { y, ..slot });
            bottom = child.rect.y + child.rect.height;
            placed.push(child);
        }
        (placed, bottom - slot.y)
    }

    fn row<'w, 'n, M: 'w>(
        &self,
        children: impl Iterator<Item = (&'w Widget<'w, M>, &'n Wants)> + Clone,
        slot: Slot,
        gap: f32,
    ) -> (Vec<Laid<'w, M>>, f32) {
        let count = children.clone().count();
        let growing = children.clone().filter(|(child, _)| grows(child)).count();
        let asked: f32 = children.clone().map(|(_, wants)| wants.width).sum();
        let left_over = slot.width - asked - gaps(gap, count);
        let share = left_over.max(0.0) / float(growing.max(1));
        // A row too narrow for its widgets takes what it lacks from those that wrap.
        let wrapping: Vec<f32> = children
            .clone()
            .filter(|(child, _)| wraps(child))
            .map(|(_, wants)| wants.width)
            .collect();
        let cap = shrink_to(&wrapping, -left_over);
        let mut placed = Vec::with_capacity(count);
        let mut x = slot.x;
        for (child, wants) in children {
            let width = if grows(child) {
                wants.width + share
            } else if wraps(child) {
                wants.width.min(cap)
            } else {
                wants.width
            };
            placed.push(self.place(child, wants, Slot { x, width, ..slot }));
            x += width + gap;
        }
        let height = centre(&mut placed, slot.y, 0.0);
        self.stand_dividers(&mut placed, slot.y, height);
        (placed, height)
    }

    /// Stands each divider of a row upright, as tall as the row less `space.small` above and
    /// below, so the groups it parts read as separate.
    fn stand_dividers<M>(&self, placed: &mut [Laid<'_, M>], top: f32, height: f32) {
        let inset = self.ctx.space(Gap::Small);
        let dividers = placed
            .iter_mut()
            .filter(|laid| matches!(laid.widget, Widget::Divider));
        for divider in dividers {
            divider.rect.y = top + inset;
            divider.rect.height = (height - 2.0 * inset).max(0.0);
            divider.part = Part::Upright;
        }
    }

    fn grid<'w, M>(
        &self,
        widget: &'w Widget<'w, M>,
        grid: &'w Grid<'w, M>,
        wants: &Wants,
        slot: Slot,
    ) -> Laid<'w, M> {
        let gap = self.ctx.space(grid.gap);
        let columns = grid.columns.max(1);
        let spacing = gaps(gap, columns.min(grid.children.len()));
        let widths = fit_columns(self.ctx, grid, &wants.children, (slot.width, spacing));
        let mut placed = Vec::with_capacity(grid.children.len());
        let mut y = slot.y;
        let rows = grid
            .children
            .chunks(columns)
            .zip(wants.children.chunks(columns));
        for (row, row_wants) in rows {
            let mut cells = Vec::with_capacity(row.len());
            let mut x = slot.x;
            for ((child, wants), &width) in row.iter().zip(row_wants).zip(&widths) {
                cells.push(self.place(child, wants, Slot { x, y, width }));
                x += width + gap;
            }
            let least = least_height(self.ctx, grid.rows, row);
            y += centre(&mut cells, y, least) + gap;
            placed.append(&mut cells);
        }
        let height = if placed.is_empty() {
            0.0
        } else {
            y - gap - slot.y
        };
        let mut laid = laid(widget, slot.rect(height), Part::None);
        laid.children = placed;
        laid
    }
}

fn laid<'w, M>(widget: &'w Widget<'w, M>, rect: Rect, part: Part) -> Laid<'w, M> {
    Laid {
        widget,
        rect,
        part,
        children: Vec::new(),
    }
}

fn options<M>(ctx: Ctx<'_>, choices: &Choices<'_, M>) -> Part {
    Part::Options(
        choices
            .options
            .iter()
            .map(|option| option_width(ctx, option))
            .collect(),
    )
}

/// The width of one option of a segmented control, with room for its label at either weight so
/// that choosing it doesn't move the options after it.
fn option_width(ctx: Ctx<'_>, option: &str) -> f32 {
    let advance = |weight| ctx.measure_run(option, LengthToken::TextMd, weight).advance;
    advance(WeightToken::Text).max(advance(WeightToken::Selected)) + 2.0 * ctx.pad_x()
}

/// Whether a row gives `widget` a share of its spare width.
fn grows<M>(widget: &Widget<'_, M>) -> bool {
    match widget {
        Widget::TextField(_)
        | Widget::List(_)
        | Widget::Table(_)
        | Widget::Scroll(_)
        | Widget::Fill => true,
        Widget::Menu(menu) => match &menu.trigger {
            MenuTrigger::Button { .. } => false,
            MenuTrigger::Context(child) => grows(child),
        },
        Widget::Text(_)
        | Widget::Icon(_)
        | Widget::Button(_)
        | Widget::Checkbox(_)
        | Widget::NumberField(_)
        | Widget::Segmented(_)
        | Widget::Dropdown(_)
        | Widget::Swatch(_)
        | Widget::Stack(_)
        | Widget::Grid(_)
        | Widget::Divider => false,
        #[cfg(feature = "decorations")]
        Widget::SwatchField(_) | Widget::Dot(_) | Widget::SwatchTile(_) => false,
        #[cfg(feature = "row-parts")]
        Widget::KeyHint(_) => false,
        #[cfg(feature = "button-shortcuts")]
        Widget::ButtonWithShortcut(..) => false,
    }
}

/// Whether `widget`'s text wraps, so a row or a grid too narrow for it may give it less width
/// than it asks for.
fn wraps<M>(widget: &Widget<'_, M>) -> bool {
    match widget {
        // Keep a tag and its border together beside the next control.
        #[cfg(feature = "decorations")]
        Widget::Text(Text {
            style: TextStyle::Tag | TextStyle::StrongTag | TextStyle::DangerTag,
            ..
        }) => false,
        Widget::Text(_) | Widget::Checkbox(_) => true,
        Widget::Menu(menu) => match &menu.trigger {
            MenuTrigger::Button { .. } => false,
            MenuTrigger::Context(child) => wraps(child),
        },
        Widget::Icon(_)
        | Widget::Button(_)
        | Widget::TextField(_)
        | Widget::NumberField(_)
        | Widget::Segmented(_)
        | Widget::Dropdown(_)
        | Widget::Swatch(_)
        | Widget::List(_)
        | Widget::Table(_)
        | Widget::Scroll(_)
        | Widget::Stack(_)
        | Widget::Grid(_)
        | Widget::Fill
        | Widget::Divider => false,
        #[cfg(feature = "decorations")]
        Widget::SwatchField(_) | Widget::Dot(_) | Widget::SwatchTile(_) => false,
        #[cfg(feature = "row-parts")]
        Widget::KeyHint(_) => false,
        #[cfg(feature = "button-shortcuts")]
        Widget::ButtonWithShortcut(..) => false,
    }
}

/// Whether `widget` may get less width than it asks for in a column of a set width. A checkbox
/// without a label has nothing to wrap, and keeps its place as the column's other controls do.
fn bends<M>(widget: &Widget<'_, M>) -> bool {
    let is_bare = matches!(widget, Widget::Checkbox(checkbox) if checkbox.label.is_empty());
    !is_bare && wraps(widget)
}

/// The widest any of `widths` may be so that together they give up `lack` pixels, taking from
/// the widest first: no limit when nothing lacks, and 0 when they can't give up enough.
pub(crate) fn shrink_to(widths: &[f32], lack: f32) -> f32 {
    if lack <= 0.0 {
        return f32::INFINITY;
    }
    // The few widths of a row go in one by one. The standard sort, which nothing else needs for
    // `f32`s, adds 2.8 KB to a plugin, gzipped.
    let mut sorted = Vec::with_capacity(widths.len());
    for &width in widths {
        let at = sorted.partition_point(|other: &f32| other.total_cmp(&width).is_ge());
        sorted.insert(at, width);
    }
    let mut sum = 0.0;
    for (count, &width) in sorted.iter().enumerate() {
        sum += width;
        let next = sorted.get(count + 1).copied().unwrap_or(0.0);
        // The widest `count + 1` all at `cap` give up `lack`, and none of the rest is wider.
        let cap = (sum - lack) / float(count + 1);
        if cap >= next {
            return cap.max(0.0);
        }
    }
    0.0
}

/// Centres each of `placed` vertically in the height of the tallest, or in `least` if that is
/// more, and returns that height.
fn centre<M>(placed: &mut [Laid<'_, M>], top: f32, least: f32) -> f32 {
    let height = placed
        .iter()
        .map(|child| child.rect.height)
        .fold(least, f32::max);
    for child in placed {
        let dy = top + (height - child.rect.height) / 2.0 - child.rect.y;
        child.shift(dy);
    }
    height
}

impl<M> Laid<'_, M> {
    /// Moves the widget and everything in it down by `dy`.
    pub(crate) fn shift(&mut self, dy: f32) {
        self.rect.y += dy;
        for child in &mut self.children {
            child.shift(dy);
        }
    }

    /// The laid widget with `key`, searching this one and everything in it.
    pub(crate) fn find(&self, key: crate::Key) -> Option<&Self> {
        if self.widget.key() == Some(key) {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(key))
    }

    /// What is shown of the widget with `key`, when `clip` is of this one: less than that inside a
    /// scroll area.
    pub(crate) fn clip_of(&self, key: crate::Key, clip: Rect) -> Option<Rect> {
        if self.widget.key() == Some(key) {
            return Some(clip);
        }
        let clip = if matches!(self.widget, Widget::Scroll(_)) {
            crate::draw::shapes::intersection(clip, self.rect)
        } else {
            clip
        };
        self.children
            .iter()
            .find_map(|child| child.clip_of(key, clip))
    }
}

/// The x of the caret at `offset` from the run's left end: the boundary at `offset`, or the
/// last one before it if the measurer gave none there.
pub(crate) fn x_at(metrics: &Metrics, offset: usize) -> f32 {
    x_before(metrics, upto(metrics, offset))
}

/// How many of the measurer's boundaries are at `offset` or before it. They come in the
/// order of the content, so this is a binary search.
fn upto(metrics: &Metrics, offset: usize) -> usize {
    metrics
        .boundaries
        .partition_point(|boundary| boundary.offset <= offset)
}

/// The x of the last of the first `count` boundaries, or 0 if there are none.
fn x_before(metrics: &Metrics, count: usize) -> f32 {
    count
        .checked_sub(1)
        .and_then(|last| metrics.boundaries.get(last))
        .map_or(0.0, |boundary| boundary.x)
}

/// The scroll that keeps the field's caret in `inner` pixels of text, changing the last scroll
/// as little as it can.
fn scroll_to_caret(part: &FieldPart, inner: f32) -> f32 {
    let caret = x_at(&part.metrics, part.caret_in_shown());
    let most = (part.metrics.advance - inner).max(0.0);
    crate::within(part.scroll, 0.0, most)
        .max(caret - inner)
        .min(caret)
}

impl FieldPart {
    /// Where the caret is in `shown`: after the composed text's cursor, or the caret.
    pub(crate) fn caret_in_shown(&self) -> usize {
        match self.preedit {
            Some(composing) => composing
                .cursor
                .map_or(composing.end, |(_, to)| composing.start + to)
                .min(composing.end),
            None => self.caret.caret,
        }
    }
}

/// `content` broken into lines no wider than `width` at runs of whitespace, each with its
/// width. A word wider than `width`, such as a long host name, is broken where the measurer
/// gives a boundary, so it stays inside; only a character wider than `width` sticks out. In
/// right-to-left text the boundaries' x falls from the start of the content to its end, so a
/// width is the distance between two of them.
///
/// It reads each boundary once and finds each word's first by a binary search, so a long
/// label costs time in proportion to its length: the layout runs on every frame and every
/// input.
pub(crate) fn wrap(content: &str, metrics: &Metrics, width: f32) -> Vec<(String, f32)> {
    let mut pieces = Vec::new();
    for word in words(content) {
        cut(content, word, metrics, width, &mut pieces);
    }
    let mut lines = Vec::new();
    let mut next = pieces.iter().peekable();
    while let Some(&first) = next.next() {
        let mut last = first;
        while let Some(&&piece) = next.peek() {
            if (piece.end_x - first.start_x).abs() > width {
                break;
            }
            last = piece;
            next.next();
        }
        let line = content.get(first.start..last.end).unwrap_or_default();
        lines.push((String::from(line), (last.end_x - first.start_x).abs()));
    }
    if lines.is_empty() {
        lines.push((String::new(), 0.0));
    }
    lines
}

/// A piece of a word that goes on a line whole: its start and end in the content, and the x
/// of each.
#[derive(Clone, Copy)]
struct Piece {
    start: usize,
    end: usize,
    start_x: f32,
    end_x: f32,
}

/// Adds `word`, from its start to its end in `content`, to `pieces` in pieces no wider than
/// `width`, broken at the measurer's boundaries: the word itself if it fits.
fn cut(
    content: &str,
    (start, end): (usize, usize),
    metrics: &Metrics,
    width: f32,
    pieces: &mut Vec<Piece>,
) {
    let first = upto(metrics, start);
    let past = upto(metrics, end);
    let at_start = (start, x_before(metrics, first));
    let (mut from, mut last) = (at_start, at_start);
    let inside = metrics
        .boundaries
        .get(first..past)
        .unwrap_or_default()
        .iter()
        .filter(|boundary| content.is_char_boundary(boundary.offset));
    for boundary in inside {
        if (boundary.x - from.1).abs() > width && last.0 > from.0 {
            pieces.push(Piece {
                start: from.0,
                end: last.0,
                start_x: from.1,
                end_x: last.1,
            });
            from = last;
        }
        last = (boundary.offset, boundary.x);
    }
    pieces.push(Piece {
        start: from.0,
        end,
        start_x: from.1,
        end_x: x_before(metrics, past),
    });
}

/// Each word's start and end: the runs of characters between whitespace.
fn words(content: &str) -> Vec<(usize, usize)> {
    let mut words = Vec::new();
    let mut start = None;
    for (offset, c) in content.char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(offset),
            (true, Some(from)) => {
                words.push((from, offset));
                start = None;
            }
            (false, Some(_)) | (true, None) => {}
        }
    }
    if let Some(from) = start {
        words.push((from, content.len()));
    }
    words
}

#[cfg(test)]
mod tests;
