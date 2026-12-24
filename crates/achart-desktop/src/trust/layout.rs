//! The layout the trust screens share: a panel with a pinned heading (carrying the user's trust
//! mark when set) above a column of rows that scrolls, over a row of buttons that doesn't.
//!
//! Each row is a tree of `achart-ui` widgets, laid out with the theme's lengths and its text
//! measured with the host's shaper (ADR 0063), so text wraps where it really runs out of room
//! and a button is as wide as its label. The panel places the rows one under another, and
//! draws a row only while all of it is in view, so a click never lands on a control the user
//! can only see part of.

use achart_draw::input::WheelDelta;
use achart_draw::semantic::{Node, Role};
use achart_draw::text::{Measure, Run};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Lengths, Theme, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke, raise};
use achart_ui::{Area, CheckLook, Checkbox, Gap, Handler, Key, Stack, TextStyle, Ui, Widget};
use achart_view::{ControlId, HitShape, Shape, Target, hit_test};

use super::mark::TrustMark;
use crate::LogicalSize;

/// The widest a panel gets, in pixels.
const MAX_PANEL_WIDTH: f32 = 640.0;
/// The widest a card gets, in pixels.
const MAX_CARD_WIDTH: f32 = 470.0;
/// How many pixels a notch of the mouse wheel scrolls.
const PIXELS_PER_LINE: f32 = 40.0;
/// What the footer says while there is more of the column below what it shows.
const MORE_BELOW: &str = "More below: scroll down";
/// What a panel too small for its rows or buttons shows in their place.
const TOO_SMALL: &str = "Make the window larger to see this";
/// A width wider than any window, for text laid out on one line.
const ONE_LINE: f32 = 1.0e6;
/// How far past the column a control may reach before it counts as not fitting, and a row
/// past the column's top or bottom before it counts as out of view, for the rounding of a
/// layout's sums.
const SLACK: f32 = 0.01;

/// A trust screen or a dialog as drawn: its draw commands and the controls a click can hit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    /// What to draw, over whatever the app drew before.
    pub commands: Vec<Command>,
    /// Each control's shape, with a [`Target::Control`] that the screen's model knows.
    pub controls: Vec<HitShape>,
    /// How far the column of text can scroll, in pixels: 0 when it fits.
    pub max_scroll: f32,
    /// Where the text field of the row laid out with the keyboard is, if it is in view, so a
    /// click on it can reach the field's own `achart-ui` state.
    pub(crate) field: Option<FieldPlace>,
    /// Where the panel is.
    pub(crate) frame: Span,
    /// Where the log box is, if the screen has one in view.
    pub(crate) log: Option<LogPlace>,
    /// Where each of the panel's [items](Panel::item) is, as far as it is in view.
    pub(crate) items: Vec<(ControlId, Rect)>,
    /// Every control once, from the top, those scrolled out of view too: the order Tab goes in.
    pub(crate) stops: Vec<Stop>,
    /// How far the column has to scroll to show the open question, or its top if it is taller than
    /// the column.
    pub(crate) question_scroll: Option<f32>,
}

/// A control that Tab stops at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stop {
    pub(crate) control: ControlId,
    /// How far the column has to scroll to show the control's whole row, or `None` if the control
    /// is outside the column, where it is always in view.
    pub(crate) scroll: Option<f32>,
}

/// Where a panel starts in the window and how tall it is, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Span {
    pub(crate) top: f32,
    pub(crate) height: f32,
}

/// Where a row's text field is on a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FieldPlace {
    /// The field, in the window's pixels.
    pub(crate) rect: Rect,
    /// What to take from a point in the window's pixels to get it in the pixels the row's
    /// `achart-ui` state lays it out in.
    pub(crate) offset: Point,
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

    /// The item under `point`, if any, by the control that names it.
    pub(crate) fn item_at(&self, point: Point) -> Option<ControlId> {
        let item = self
            .items
            .iter()
            .find(|&&(_, rect)| contains(rect, point))?;
        Some(item.0)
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
    /// Its label alone, as in a line of text.
    Quiet,
    /// Its label underlined, as a link.
    Link,
    /// An × that closes the screen. Its label is what a screen reader says.
    Close,
    /// An arrow that goes back to the screen before. Its label is what a screen reader says.
    Back,
}

/// A button: its control, its label and how it looks.
pub(crate) type ButtonSpec<'a> = (ControlId, &'a str, ButtonKind);

/// A widget tree of the trust screens, whose controls send the id they stand for.
pub(crate) type Tree = Widget<'static, ControlId>;

/// A row laid out at the column's left edge: what draws it, its controls, and its size.
#[derive(Debug, Default)]
struct Laid {
    commands: Vec<Command>,
    controls: Vec<(ControlId, Rect)>,
    height: f32,
    /// Whether a control reaches past the column, as a row of buttons wider than it does.
    overflows: bool,
}

/// A row of the column, laid out, and where it starts below the column's top when the column
/// hasn't scrolled.
#[derive(Debug)]
struct Row {
    laid: Laid,
    top: f32,
    /// How far in from the column's left edge it starts.
    left: f32,
}

/// A trust mark badge laid out at `(0, 0)` with its geometry for placing a heading beside it.
struct Badge {
    laid: Laid,
    width: f32,
    /// Where the heading's first line starts vertically so its baseline matches the symbol's.
    text_top: f32,
}

/// Draw commands and controls collected while placing a panel's pieces.
struct Drawn {
    commands: Vec<Command>,
    controls: Vec<(ControlId, Rect)>,
}

impl Drawn {
    /// Adds `laid`, with its top left corner at `at`.
    fn place(&mut self, laid: &Laid, at: Point) {
        self.commands
            .extend(translated(laid.commands.clone(), at.x, at.y));
        self.controls
            .extend(laid.controls.iter().map(|&(id, rect)| {
                (
                    id,
                    Rect {
                        x: rect.x + at.x,
                        y: rect.y + at.y,
                        ..rect
                    },
                )
            }));
    }
}

/// Whether a card has its footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardFooter {
    Shown,
    /// Left out while all of the column fits the card.
    Hidden,
}

/// Builds a [`Screen`]: a panel centred in the window, a pinned heading (with the user's trust
/// mark when set), a column that scrolls by `scroll` pixels, and buttons at the bottom.
pub(crate) struct Panel<'t> {
    theme: &'t Theme,
    lengths: Lengths,
    measure: &'t dyn Measure,
    ui: Ui,
    /// The user's trust mark, drawn at the start of the pinned heading when set.
    trust_mark: Option<&'t TrustMark>,
    /// The panel's outside edges, drawn under everything else.
    frame: Rect,
    /// The column's left edge and width.
    left: f32,
    width: f32,
    /// The top of the column, and the panel's padding around it and the footer.
    top: f32,
    padding: f32,
    scroll: f32,
    /// The pinned heading row at the top of the panel, with the trust mark if set.
    header: Option<Laid>,
    rows: Vec<Row>,
    /// Where the next row starts below the body's top, as if it didn't scroll.
    next: f32,
    /// Whether toggles and buttons take clicks. Disabled ones are drawn faint and can't be hit.
    enabled: bool,
    /// Whether the row being laid out has the keyboard, for [`focused_row`](Self::focused_row).
    focused: bool,
    /// Groups of rows drawn on a fill with an accent bar, from [`band`](Self::band).
    bands: Vec<decor::Band>,
    /// Groups of rows that are one item of a list, from [`item`](Self::item).
    items: Vec<decor::Item>,
    /// The item drawn on a fill since the pointer is over it.
    hovered_item: Option<ControlId>,
    /// The control drawn with a ring since Tab reached it.
    ringed: Option<ControlId>,
    /// The item drawn with a mark since the keyboard is in it.
    marked_item: Option<ControlId>,
    /// The first and last row, by index, of the question that is open in the column.
    question: Option<(usize, usize)>,
    /// What the footer shows at its left while the column doesn't scroll.
    footer_label: Option<String>,
    /// The toast a card pins above its footer, if any.
    toast: Option<decor::Toast>,
    /// The text field the latest row laid out with the keyboard has, in its pixels.
    laid_field: Option<Rect>,
    /// The row laid out with the keyboard, by index, and where its text field is in it.
    field: Option<(usize, Rect)>,
    /// The row with the log box, by index, and how far the box is scrolled.
    log: Option<(usize, Option<LogAt>)>,
    /// Whether the panel is a [`card`](Self::card).
    is_card: bool,
    /// Whether a card has its footer.
    card_footer: CardFooter,
    /// The least height a card takes.
    least_height: f32,
    /// Where the card was at the last press, while the pointer stays there.
    held: Option<Span>,
    /// How far in from the column's left edge an indented block's rows start.
    inset: f32,
    /// The room at the start of a card's rows for an icon, or 0 when no row has one.
    icon_room: f32,
    /// The control the pointer is over, which is drawn so.
    hovered: Option<ControlId>,
}

impl<'t> Panel<'t> {
    /// A panel in a window of `size`, whose column has scrolled `scroll` pixels down, with
    /// its text measured by `measure` and optional `trust_mark` shown on its heading.
    pub(crate) fn new(
        theme: &'t Theme,
        measure: &'t dyn Measure,
        size: LogicalSize<u32>,
        scroll: f32,
        trust_mark: Option<&'t TrustMark>,
    ) -> Self {
        let padding = theme.length(LengthToken::LargeSpace);
        let frame = panel_rect(theme, size);
        let mut ui = Ui::new();
        ui.set_semantic_tree(true);
        Self {
            theme,
            lengths: Lengths::from_theme(theme),
            measure,
            ui,
            trust_mark,
            frame,
            left: frame.x + padding,
            width: (frame.width - 2.0 * padding).max(0.0),
            top: frame.y + padding,
            padding,
            scroll: scroll.max(0.0),
            header: None,
            rows: Vec::new(),
            next: 0.0,
            enabled: true,
            focused: false,
            bands: Vec::new(),
            items: Vec::new(),
            hovered_item: None,
            ringed: None,
            marked_item: None,
            question: None,
            footer_label: None,
            toast: None,
            laid_field: None,
            field: None,
            log: None,
            is_card: false,
            card_footer: CardFooter::Shown,
            least_height: 0.0,
            held: None,
            inset: 0.0,
            icon_room: 0.0,
            hovered: None,
        }
    }

    /// Draws the toggles and buttons added after this as disabled, and leaves them out of the
    /// screen's controls.
    pub(crate) fn disable_controls(&mut self) {
        self.enabled = false;
    }

    /// A heading.
    ///
    /// The first heading is pinned at the top of the panel with the trust mark badge at its
    /// start when one is set, so the mark stays in view while the body scrolls.
    pub(crate) fn heading(&mut self, text: &str) {
        if self.header.is_some() {
            self.row(&Widget::styled(text.to_owned(), TextStyle::Heading), 0.0);
            return;
        }
        if self.is_card {
            self.heading_with_buttons(text, &[]);
            return;
        }
        let laid = match self.trust_mark {
            Some(mark) => self.heading_with_mark(mark, text),
            None => self.lay(
                &Widget::styled(text.to_owned(), TextStyle::Heading),
                self.width,
                &[],
            ),
        };
        self.header = Some(laid);
    }

    /// A paragraph, wrapped to the column's width.
    pub(crate) fn text(&mut self, text: &str, tone: Tone) {
        let style = match tone {
            Tone::Normal => TextStyle::Body,
            Tone::Muted if self.is_card => TextStyle::Small,
            Tone::Muted => TextStyle::Muted,
            Tone::Warning => TextStyle::Warning,
        };
        self.row(&Widget::styled(text.to_owned(), style), self.row_left());
    }

    /// A secondary paragraph: in line with a toggle's label, or with the names of a card's rows.
    pub(crate) fn detail(&mut self, text: &str) {
        if self.is_card {
            self.text(text, Tone::Muted);
            return;
        }
        let indent = self.indent();
        self.row(&Widget::styled(text.to_owned(), TextStyle::Muted), indent);
    }

    /// A row the user clicks to change a choice: a box, ticked when `on`, then `label`, and
    /// `state` in words at the right, so the choice doesn't rest on colour alone.
    pub(crate) fn toggle(&mut self, id: ControlId, on: bool, label: &str, state: &str) {
        let toggle = Widget::Checkbox(Checkbox {
            key: key_of(1),
            label: label.to_owned().into(),
            checked: on,
            look: CheckLook::Box,
            on_toggle: self.enabled.then(|| Handler::new(move |_| id)),
        });
        let tree = row(
            Gap::Medium,
            vec![
                toggle,
                Widget::Fill,
                Widget::styled(state.to_owned(), TextStyle::Muted),
            ],
        );
        self.row_with(&tree, 0.0, &[id]);
    }

    /// Adds a row of `tree` at the column's left edge, or behind the bar of a block that
    /// [`start_block`](Self::start_block) opened. `ids` are its controls in key order
    /// (`key_of(1)`, `key_of(2)` and on).
    pub(crate) fn custom_row(&mut self, tree: &Tree, ids: &[ControlId]) {
        if self.is_card {
            self.card_row(None, tree, ids);
        } else {
            self.row_with(tree, 0.0, ids);
        }
    }

    /// Adds a row of `tree` as [`custom_row`](Self::custom_row) does, laid out with `ui` and with
    /// the keyboard, so a text field in it shows its caret and what `ui` keeps of it.
    pub(crate) fn focused_row(&mut self, ui: Ui, tree: &Tree, ids: &[ControlId]) {
        let own = std::mem::replace(&mut self.ui, ui);
        self.focused = true;
        let laid = self.lay(tree, self.block_width(), ids);
        self.focused = false;
        self.ui = own;
        if let Some(field) = self.laid_field.take() {
            self.field = Some((self.rows.len(), field));
        }
        self.push_row(laid, self.inset);
    }

    /// The area [`focused_row`](Self::focused_row) lays a row out in. Routing input to the row's
    /// widgets needs the same one.
    pub(crate) fn focused_row_area(&self) -> Area {
        let ring = self.lengths.length(LengthToken::FocusWidth);
        Area {
            width: self.block_width() + ring + ring,
            height: 0.0,
            focused: true,
        }
    }

    /// How wide a row of an indented block is, or of the column when none is open.
    fn block_width(&self) -> f32 {
        (self.width - self.inset).max(0.0)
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
    pub(crate) fn finish(self, buttons: &[ButtonSpec<'_>]) -> Screen {
        self.finish_with(buttons, true)
    }

    /// Finishes a screen that doesn't scroll, such as a confirmation, as
    /// [`finish`](Self::finish) does. A column that doesn't fit whole makes the panel too small,
    /// so no row of it is left out.
    pub(crate) fn finish_unscrolled(self, buttons: &[ButtonSpec<'_>]) -> Screen {
        self.finish_with(buttons, false)
    }

    fn finish_with(mut self, buttons: &[ButtonSpec<'_>], scrolls: bool) -> Screen {
        if self.header.is_none()
            && let Some(mark) = self.trust_mark
        {
            self.header = Some(self.mark_badge(mark).laid);
        }
        let mut footer = self.footer(buttons);
        let Edges {
            body_top,
            bottom,
            toast_top,
            footer_top,
            header_fits,
        } = self.settle(&mut footer, scrolls);
        let column = bottom - body_top;
        let too_small = footer.buttons.overflows
            || footer_top < self.top
            || !header_fits
            || !self.rows_fit(column)
            || (!scrolls && self.next > column);
        if too_small {
            return self.too_small_screen();
        }
        let max_scroll = (self.next - column).max(0.0);
        let scroll = self.scroll.min(max_scroll);
        let mut commands = raised_panel(self.theme, self.frame);
        let items = self.item_places(body_top, bottom, scroll);
        commands.extend(self.hover_fill(&items));
        commands.extend(self.band_commands(body_top, bottom, scroll));
        let mut drawn = Drawn {
            commands,
            controls: Vec::new(),
        };
        if let Some(header) = &self.header {
            drawn.place(header, Point::new(self.left, self.top));
        }
        let (field, log) = self.place_rows(&mut drawn, (body_top, bottom), scroll);
        self.place_toast(&mut drawn, toast_top);
        let more_below = scroll < max_scroll;
        self.place_footer(&mut drawn, &footer, footer_top, more_below);
        if self.is_card {
            drawn.commands.extend(self.card_lines(&footer));
        }
        let ring = self.ring(&drawn.controls);
        drawn.commands.extend(ring);
        raise(&mut drawn.commands, Theme::RAISED_STEP);
        Screen {
            commands: drawn.commands,
            stops: self.stops(&footer, column, max_scroll),
            question_scroll: self.question_scroll(column, max_scroll),
            controls: drawn
                .controls
                .into_iter()
                .map(|(id, rect)| control(id, rect))
                .collect(),
            max_scroll,
            field,
            frame: self.span(),
            items,
            log,
        }
    }

    /// Whether each row fits a column `height` tall.
    fn rows_fit(&self, height: f32) -> bool {
        self.rows
            .iter()
            .all(|row| !row.laid.overflows && row.laid.height <= height)
    }

    /// Places each row wholly in view between `body_top` and `bottom` when the column has
    /// scrolled `scroll` pixels, and returns where the text field of the row with the keyboard and
    /// the log box went, as far as they are in view.
    fn place_rows(
        &self,
        drawn: &mut Drawn,
        (body_top, bottom): (f32, f32),
        scroll: f32,
    ) -> (Option<FieldPlace>, Option<LogPlace>) {
        let (mut field, mut log) = (None, None);
        for (index, row) in self.rows.iter().enumerate() {
            let top = body_top + row.top - scroll;
            // A row any of which is scrolled out of view isn't drawn.
            if top + SLACK >= body_top && top + row.laid.height <= bottom + SLACK {
                let at = Point::new(self.left + row.left, top);
                drawn.place(&row.laid, at);
                field = field.or_else(|| self.field_place(index, at));
                log = log.or_else(|| self.log_place(index, at));
            }
        }
        (field, log)
    }

    /// Places the toast, if there is one, with its words at `top`.
    fn place_toast(&self, drawn: &mut Drawn, top: Option<f32>) {
        if let (Some(toast), Some(top)) = (&self.toast, top) {
            let at = Point::new(self.left + self.toast_indent(), top);
            drawn.commands.push(self.toast_fill(toast, at));
            drawn.place(&toast.laid, at);
        }
    }

    /// Places `footer`, which starts at `footer_top`: its buttons at the bottom right, and at
    /// its left the note that more is below while `more_below`, or else the label.
    fn place_footer(
        &mut self,
        drawn: &mut Drawn,
        footer: &Footer,
        footer_top: f32,
        more_below: bool,
    ) {
        let buttons_top = footer_top + footer.height - footer.buttons.height;
        if more_below {
            let note = self.note();
            // A card's note sits on the buttons' line when it fits beside them.
            let beside = self.is_card && footer.height <= footer.buttons.height;
            let top = if beside {
                buttons_top + (footer.buttons.height - note.height) / 2.0
            } else {
                footer_top
            };
            drawn.place(&note, Point::new(self.left, top));
        } else if let Some(label) = &footer.label {
            // Centred on the buttons' row, so its words sit on the same line as theirs, or on
            // the footer's bottom if it wrapped taller than them.
            let label_top = if label.height <= footer.buttons.height {
                buttons_top + (footer.buttons.height - label.height) / 2.0
            } else {
                footer_top + footer.height - label.height
            };
            drawn.place(label, Point::new(self.left, label_top));
        }
        drawn.place(&footer.buttons, Point::new(self.left, buttons_top));
    }

    /// Where row `index`'s text field is once the row is placed at `at`, if it is the row laid
    /// out with the keyboard.
    fn field_place(&self, index: usize, at: Point) -> Option<FieldPlace> {
        let (row, rect) = self.field?;
        (row == index).then(|| {
            let ring = self.lengths.length(LengthToken::FocusWidth);
            FieldPlace {
                rect: Rect {
                    x: rect.x + at.x,
                    y: rect.y + at.y,
                    ..rect
                },
                offset: Point::new(at.x - ring, at.y - ring),
            }
        })
    }

    /// Where the log box is once row `index` is placed at `at`, if the row is the box.
    fn log_place(&self, index: usize, at: Point) -> Option<LogPlace> {
        let (row, scrolled) = self.log?;
        let height = self.rows.get(index)?.laid.height;
        (row == index).then_some(LogPlace {
            rect: Rect {
                x: at.x,
                y: at.y,
                width: self.width,
                height,
            },
            at: scrolled,
        })
    }

    /// Where the scrollable body starts below any pinned header, and whether the header fits
    /// horizontally and above `bottom`.
    fn header_layout(&self, bottom: f32) -> (f32, bool) {
        let Some(header) = &self.header else {
            return (self.top, true);
        };
        if header.overflows || header.height > bottom - self.top {
            return (bottom, false);
        }
        let gap = if self.rows.is_empty() {
            0.0
        } else {
            self.theme.length(LengthToken::SmallSpace)
        };
        (self.top + header.height + gap, true)
    }

    /// A trust mark badge laid out at `(0, 0)`: a rectangle filled in the mark's colour,
    /// outlined in `color.border` so it stays distinct from `color.surface-1` in every theme,
    /// with the symbol centred inside in a high-contrast ink.
    fn mark_badge(&self, mark: &TrustMark) -> Badge {
        let size = self.theme.length(LengthToken::TextLg);
        let pad_x = self.theme.length(LengthToken::SmallSpace);
        let metrics = self.measure.measure(&Run {
            content: mark.symbol(),
            size,
            font: FontToken::Ui.into(),
            weight: WeightToken::Strong.into(),
        });
        let line = metrics.height().max(size);
        let height = line + pad_x;
        let width = (metrics.advance + 2.0 * pad_x).max(height);
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let text_top = (height - metrics.height()) / 2.0;
        let text_x = (width - metrics.advance) / 2.0;
        let commands = vec![
            Command::FillRects {
                color: Paint::Color(mark.color()),
                rects: vec![rect],
            },
            Command::StrokeRects {
                stroke: Stroke {
                    color: Paint::Token(ColorToken::Border),
                    width: Length::Token(LengthToken::ThinLineWidth),
                    dash: Dash::SOLID,
                },
                rects: vec![rect],
            },
            Command::Text {
                origin: Point::new(text_x, text_top + metrics.ascent),
                content: mark.symbol().to_owned(),
                size: Length::Pixels(size),
                color: Paint::Color(mark.ink(self.theme)),
                font: FontToken::Ui.into(),
                weight: WeightToken::Strong.into(),
            },
        ];
        Badge {
            laid: Laid {
                commands,
                controls: Vec::new(),
                height,
                overflows: width > self.width + SLACK,
            },
            width,
            text_top,
        }
    }

    /// A heading with `mark`'s badge at its start, separated by `space.medium`, with the
    /// heading text wrapping inside the remaining column width.
    fn heading_with_mark(&mut self, mark: &TrustMark, text: &str) -> Laid {
        let heading = Widget::styled(text.to_owned(), TextStyle::Heading);
        self.tree_with_mark(mark, &heading, &[])
    }

    /// `tree`, whose controls are `ids`, with `mark`'s badge at its start, separated by
    /// `space.medium`, and laid out in the remaining column width.
    fn tree_with_mark(&mut self, mark: &TrustMark, tree: &Tree, ids: &[ControlId]) -> Laid {
        let mut badge = self.mark_badge(mark);
        let gap = self.theme.length(LengthToken::MediumSpace);
        let heading_x = badge.width + gap;
        let heading_width = self.width - heading_x;
        if heading_width <= 0.0 {
            badge.laid.overflows = true;
            return badge.laid;
        }
        let heading = self.lay(tree, heading_width, ids);
        // `badge` fits whenever `heading_width > 0`, so only the heading can overflow.
        let overflows = heading.overflows || self.text_overflows(&heading.commands, heading_width);
        let mut commands = badge.laid.commands;
        commands.extend(translated(heading.commands, heading_x, badge.text_top));
        let controls = heading
            .controls
            .into_iter()
            .map(|(id, rect)| {
                let rect = Rect {
                    x: rect.x + heading_x,
                    y: rect.y + badge.text_top,
                    ..rect
                };
                (id, rect)
            })
            .collect();
        Laid {
            commands,
            controls,
            height: badge.laid.height.max(badge.text_top + heading.height),
            overflows,
        }
    }

    /// Whether any text run in `commands` reaches past `width` (beyond [`SLACK`]), catching a
    /// glyph wider than a narrow slot that `achart-ui`'s wrapper must still emit.
    fn text_overflows(&self, commands: &[Command], width: f32) -> bool {
        commands.iter().any(|command| match command {
            Command::Text {
                origin,
                content,
                size,
                font,
                weight,
                ..
            } => {
                let pixels = match size {
                    Length::Pixels(pixels) => *pixels,
                    Length::Token(token) => self.theme.length(*token),
                };
                let advance = self
                    .measure
                    .measure(&Run {
                        content,
                        size: pixels,
                        font: font.clone(),
                        weight: *weight,
                    })
                    .advance;
                origin.x + advance > width + SLACK
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => false,
        })
    }

    /// Where the panel starts and how tall it is.
    fn span(&self) -> Span {
        Span {
            top: self.frame.y,
            height: self.frame.height,
        }
    }

    /// Gives a card the height its rows and `footer` need, and says where the parts of the panel
    /// start and end.
    fn settle(&mut self, footer: &mut Footer, scrolls: bool) -> Edges {
        if !self.is_card {
            return self.edges(footer);
        }
        self.even_footer(footer);
        self.fit_card(footer, scrolls);
        self.card_edges(footer)
    }

    /// Where the parts of a panel that isn't a card start and end above `footer`.
    fn edges(&self, footer: &Footer) -> Edges {
        let footer_top = self.frame.y + self.frame.height - self.padding - footer.height;
        let bottom = (footer_top - self.padding).max(self.top);
        let (body_top, header_fits) = self.header_layout(bottom);
        Edges {
            body_top,
            bottom,
            toast_top: None,
            footer_top,
            header_fits,
        }
    }

    /// The footer: `buttons` at the column's right, and the note beside them if it fits there
    /// on one line, or above them otherwise. Buttons wider than the column overflow it. Its
    /// height leaves room for the note whether or not it shows, so scrolling doesn't move the
    /// column's bottom.
    fn footer(&mut self, buttons: &[ButtonSpec<'_>]) -> Footer {
        let (tree, ids) = button_row(buttons, self.enabled);
        let laid = self.lay(&tree, self.width, &ids);
        let width = laid
            .controls
            .iter()
            .map(|(_, rect)| rect.x + rect.width)
            .fold(0.0, f32::max);
        let left = (self.width - width).max(0.0);
        let laid = moved(laid, left, 0.0);
        let beside = (left - self.theme.length(LengthToken::MediumSpace)).max(0.0);
        let note = self.lay(&self.note_tree(), beside, &[]);
        let mut height = if note.height <= laid.height {
            laid.height
        } else {
            let above = self.lay(&self.note_tree(), self.width, &[]);
            above.height + self.theme.length(LengthToken::SmallSpace) + laid.height
        };
        // The label gets only the room beside the buttons, so it wraps rather than run under
        // them, and the footer grows if it wraps taller than they are.
        let label = self
            .footer_label
            .clone()
            .map(|label| self.lay(&Widget::styled(label, self.secondary_style()), beside, &[]));
        if let Some(label) = &label {
            height = height.max(label.height);
        }
        Footer {
            height,
            buttons: laid,
            label,
        }
    }

    /// The note that there is more of the column below.
    fn note_tree(&self) -> Tree {
        let note = if self.is_card {
            card::MORE_BELOW
        } else {
            MORE_BELOW
        };
        Widget::styled(note, self.secondary_style())
    }

    /// The note that there is more below, laid out at the footer's top left.
    fn note(&mut self) -> Laid {
        self.lay(&self.note_tree(), self.width, &[])
    }

    /// The panel with only a note asking for a larger window, on one line from its top left.
    fn too_small_screen(mut self) -> Screen {
        // As wide as any window, so the note stays on one line.
        let laid = self.lay(&Widget::text(TOO_SMALL), ONE_LINE, &[]);
        let mut drawn = Drawn {
            commands: raised_panel(self.theme, self.frame),
            controls: Vec::new(),
        };
        drawn.place(&laid, Point::new(self.frame.x, self.frame.y));
        raise(&mut drawn.commands, Theme::RAISED_STEP);
        Screen {
            commands: drawn.commands,
            controls: Vec::new(),
            max_scroll: 0.0,
            field: None,
            frame: self.span(),
            log: None,
            items: Vec::new(),
            stops: Vec::new(),
            question_scroll: None,
        }
    }

    /// Adds `tree` as the column's next row, `indent` pixels in from its left edge.
    fn row(&mut self, tree: &Tree, indent: f32) {
        self.row_with(tree, indent, &[]);
    }

    /// Adds `tree`, whose controls are `ids` in the order of their keys, as the next row.
    fn row_with(&mut self, tree: &Tree, indent: f32, ids: &[ControlId]) {
        let laid = self.lay(tree, (self.width - indent).max(0.0), ids);
        self.push_row(moved(laid, indent, 0.0), 0.0);
    }

    /// Adds `laid` as the next row, `left` pixels in from the column's left edge.
    fn push_row(&mut self, laid: Laid, left: f32) {
        let top = self.next;
        self.next += laid.height;
        self.rows.push(Row { laid, top, left });
    }

    /// Lays `tree` out `width` pixels wide, with its top left corner at (0, 0). `ids` are its
    /// controls, keyed 1, 2 and on.
    fn lay(&mut self, tree: &Tree, width: f32, ids: &[ControlId]) -> Laid {
        // The tree sits `width.focus` inside its area, for a focus ring the screens don't draw.
        let ring = self.lengths.length(LengthToken::FocusWidth);
        let area = Area {
            width: width + 2.0 * ring,
            height: 0.0,
            focused: self.focused,
        };
        let hovered = self
            .hovered
            .and_then(|control| (1..).zip(ids).find(|&(_, &id)| id == control))
            .map(|(n, _)| key_of(n));
        self.ui.set_hover(hovered);
        let frame = self.ui.view(tree, area, &self.lengths, self.measure);
        let root = frame
            .semantic
            .as_ref()
            .and_then(|root| root.children.first());
        let height = root.map_or(0.0, |node| node.rect.height);
        let mut controls = Vec::new();
        let mut overflows = false;
        let mut field = None;
        if let Some(node) = root {
            visit(node, &mut |node| {
                let right = node.rect.x + node.rect.width - ring;
                overflows |= right > width + SLACK;
                if node.role == Role::TextField {
                    field = Some(Rect {
                        x: node.rect.x - ring,
                        y: node.rect.y - ring,
                        ..node.rect
                    });
                }
                let id = (matches!(node.role, Role::Button | Role::Checkbox)
                    && !node.states.disabled)
                    .then(|| (1..).zip(ids).find(|&(n, _)| key_of(n).0 == node.id))
                    .flatten();
                if let Some((_, &id)) = id {
                    let rect = Rect {
                        x: node.rect.x - ring,
                        y: node.rect.y - ring,
                        ..node.rect
                    };
                    controls.push((id, rect));
                }
            });
        }
        if self.focused {
            self.laid_field = field;
        }
        Laid {
            commands: translated(frame.commands, -ring, -ring),
            controls,
            height,
            overflows,
        }
    }

    /// How far a toggle's label, and so an item's details, sit from the column's left edge: a
    /// checkbox's box, a line of text square, and the small space after it.
    fn indent(&self) -> f32 {
        let line = self
            .measure
            .measure(&Run {
                content: "",
                size: self.theme.length(LengthToken::TextMd),
                font: FontToken::Ui.into(),
                weight: WeightToken::Text.into(),
            })
            .height();
        line + self.theme.length(LengthToken::SmallSpace)
    }
}

/// Where a panel sits in a window of `size`: centred, the theme's large space from the
/// window's edges, and at most 640 pixels wide. The settings forms sit there too.
pub(crate) fn panel_rect(theme: &Theme, size: LogicalSize<u32>) -> Rect {
    let margin = theme.length(LengthToken::LargeSpace);
    // Window sizes are far below where `f32` loses whole pixels.
    #[expect(clippy::cast_precision_loss, reason = "window sizes fit in f32")]
    let (window_width, window_height) = (size.width as f32, size.height as f32);
    let width = (window_width - 2.0 * margin).max(0.0).min(MAX_PANEL_WIDTH);
    Rect {
        // Half a pixel to the side would blur the panel's icons.
        x: ((window_width - width) / 2.0).floor(),
        y: margin,
        width,
        height: (window_height - 2.0 * margin).max(0.0),
    }
}

/// Where a panel's parts start and end, from the window's top.
struct Edges {
    body_top: f32,
    bottom: f32,
    toast_top: Option<f32>,
    footer_top: f32,
    /// Whether the header fits across the panel and above `bottom`.
    header_fits: bool,
}

/// The footer of a panel, laid out.
#[derive(Debug)]
struct Footer {
    /// The buttons, laid out at the column's right edge.
    buttons: Laid,
    /// How tall the footer is, with room for the note or the label.
    height: f32,
    /// The label at the footer's left, laid out in the room beside the buttons.
    label: Option<Laid>,
}

/// `buttons` side by side from the left, disabled unless `enabled`, and their ids in the order
/// of their keys.
fn button_row(buttons: &[ButtonSpec<'_>], enabled: bool) -> (Tree, Vec<ControlId>) {
    let mut children = Vec::with_capacity(buttons.len());
    let mut ids = Vec::with_capacity(buttons.len());
    for (n, &(id, label, kind)) in (1..).zip(buttons) {
        children.push(Widget::Button(achart_ui::Button {
            key: key_of(n),
            label: label.to_owned().into(),
            icon: match kind {
                ButtonKind::Close => achart_ui::ButtonIcon::Only(achart_ui::Icon::CLOSE),
                ButtonKind::Back => achart_ui::ButtonIcon::Only(achart_ui::Icon::BACK),
                ButtonKind::Primary
                | ButtonKind::Secondary
                | ButtonKind::Quiet
                | ButtonKind::Link => achart_ui::ButtonIcon::None,
            },
            kind: match kind {
                ButtonKind::Primary => achart_ui::ButtonKind::Primary,
                ButtonKind::Secondary => achart_ui::ButtonKind::Secondary,
                ButtonKind::Link => achart_ui::ButtonKind::Link,
                ButtonKind::Quiet | ButtonKind::Close | ButtonKind::Back => {
                    achart_ui::ButtonKind::Quiet
                }
            },
            on_press: enabled.then_some(id),
        }));
        ids.push(id);
    }
    (row(Gap::Medium, children), ids)
}

fn row(gap: Gap, children: Vec<Tree>) -> Tree {
    Widget::Stack(Stack {
        axis: achart_ui::Axis::Row,
        gap,
        padding: Gap::None,
        children,
    })
}

/// The key of a row's `n`th control. A row's tree is laid out on its own, so the keys only
/// tell its own controls apart.
pub(crate) fn key_of(n: u64) -> Key {
    Key::named("trust").child(n)
}

/// `laid` moved by `dx` and `dy`, with its controls.
fn moved(laid: Laid, dx: f32, dy: f32) -> Laid {
    Laid {
        commands: translated(laid.commands, dx, dy),
        controls: laid
            .controls
            .into_iter()
            .map(|(id, rect)| {
                (
                    id,
                    Rect {
                        x: rect.x + dx,
                        y: rect.y + dy,
                        ..rect
                    },
                )
            })
            .collect(),
        ..laid
    }
}

/// Calls `each` on `node` and every node inside it.
pub(crate) fn visit(node: &Node, each: &mut impl FnMut(&Node)) {
    each(node);
    for child in &node.children {
        visit(child, each);
    }
}

/// `laid`, `width` pixels wide, with nothing drawn outside it.
fn clipped(laid: Laid, width: f32) -> Laid {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width,
        height: laid.height,
    };
    Laid {
        commands: vec![Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect,
            commands: laid.commands,
        }],
        ..laid
    }
}

/// `commands` moved by `dx` and `dy`, so a row laid out at the origin lands where the panel
/// puts it and the screen stays a flat list a test can read.
#[expect(clippy::too_many_lines, reason = "one arm for each command")]
pub(crate) fn translated(commands: Vec<Command>, dx: f32, dy: f32) -> Vec<Command> {
    let point = |p: Point| Point::new(p.x + dx, p.y + dy);
    let rect = |r: Rect| Rect {
        x: r.x + dx,
        y: r.y + dy,
        ..r
    };
    commands
        .into_iter()
        .map(|command| match command {
            Command::FillRects { color, rects } => Command::FillRects {
                color,
                rects: rects.into_iter().map(rect).collect(),
            },
            Command::FillTriangles { color, triangles } => Command::FillTriangles {
                color,
                triangles: triangles
                    .into_iter()
                    .map(|corners| corners.map(point))
                    .collect(),
            },
            Command::Segments { stroke, segments } => Command::Segments {
                stroke,
                segments: segments.into_iter().map(|ends| ends.map(point)).collect(),
            },
            Command::Polyline { stroke, points } => Command::Polyline {
                stroke,
                points: points.into_iter().map(point).collect(),
            },
            Command::StrokeRects { stroke, rects } => Command::StrokeRects {
                stroke,
                rects: rects.into_iter().map(rect).collect(),
            },
            Command::Text {
                origin,
                content,
                size,
                color,
                font,
                weight,
            } => Command::Text {
                origin: point(origin),
                content,
                size,
                color,
                font,
                weight,
            },
            Command::Shadow {
                rect: casting,
                radius,
                color,
                offset,
                blur,
            } => Command::Shadow {
                rect: rect(casting),
                radius,
                color,
                offset,
                blur,
            },
            Command::Clip {
                offset,
                rect,
                commands,
            } => Command::Clip {
                offset: point(offset),
                rect,
                commands,
            },
        })
        .collect()
}

/// Moves `scroll` by a wheel's `delta`, within 0 to `max`, and says whether it moved. Turning
/// the wheel away from the user moves the content down, which shows what is above it.
pub(crate) fn scroll_by(scroll: &mut f32, delta: WheelDelta, max: f32) -> bool {
    let moved = (*scroll - wheel_pixels(delta)).max(0.0).min(max.max(0.0));
    let changed = (moved - *scroll).abs() > 0.0;
    *scroll = moved;
    changed
}

/// How many pixels down a wheel's `delta` moves the content.
pub(crate) fn wheel_pixels(delta: WheelDelta) -> f32 {
    match delta {
        WheelDelta::Lines { y, .. } => y * PIXELS_PER_LINE,
        WheelDelta::Pixels { y, .. } => y,
    }
}

pub(crate) fn fill(rect: Rect, color: impl Into<Paint>) -> Command {
    Command::FillRects {
        color: color.into(),
        rects: vec![rect],
    }
}

fn control(id: ControlId, rect: Rect) -> HitShape {
    HitShape {
        target: Target::Control(id),
        shape: Shape::Rect(rect),
    }
}

mod card;
mod decor;
mod focus;
mod log;
mod names;

pub(crate) use card::{RowLines, raised_panel};
pub(crate) use decor::contains;
pub(crate) use log::{LogAt, LogPlace, LogRow};

#[cfg(test)]
pub(crate) mod tests;
