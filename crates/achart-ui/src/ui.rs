//! `Ui`: what the widgets keep between trees, and the view a tree draws.

use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::semantic::Node;
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, LengthToken, Lengths, WeightToken};
use achart_draw::{Command, Point, Rect};

use crate::Key;
use crate::draw::{Look, draw, popover};
use crate::edit::Caret;
use crate::layout::{Ctx, FieldPart, Laid, Part, lay_out, x_at};
use crate::measures::Measures;
use crate::semantic::semantic;
use crate::state::State;
use crate::widget::{MenuItem, Widget};

/// What the widgets of one panel keep from one tree to the next: focus, hover, the pressed
/// widget, the open dropdown or menu, active table column resize, scroll offsets, and text
/// fields' carets and undo histories, each by the widget's key.
///
/// A panel keeps one `Ui` and builds its widget tree from its own state whenever the host asks
/// for a View or sends an Input. [`view`](Self::view) lays the tree out and draws it, and
/// [`input`](Self::input) and [`text`](Self::text) turn an event into the panel's messages,
/// which the panel applies to its state before it builds the next tree. Both lay the tree out
/// with the theme's lengths and measure text with the measurer they are given, so the same tree,
/// lengths and measurer give the same draw list on every machine.
///
/// A widget whose key isn't in the tree any more loses what `Ui` kept for it.
///
/// `Ui` also keeps the runs of text it measured, so a View measures each run once and an event
/// over an unchanged tree measures nothing. It forgets them when the lengths change; a panel
/// calls [`forget_measures`](Self::forget_measures) on each Theme message, since the fonts may
/// have changed too.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ui {
    pub(crate) state: State,
    pub(crate) measures: Measures,
    /// Whether [`view`](Self::view) builds the semantic tree.
    semantic: bool,
    /// Theme roles used when laying out and drawing widgets.
    pub(crate) roles: Roles,
    /// Whether the controls are compact, from [`Ui::set_compact`].
    pub(crate) compact: bool,
    pub(crate) focus: Option<Key>,
    pub(crate) hover: Option<Hover>,
    pub(crate) pressed: Option<Key>,
    pub(crate) open: Option<Open>,
    pub(crate) resize: Option<Resize>,
    pub(crate) touch: Option<Touch>,
    pub(crate) area: Area,
    /// Where popovers may open instead of the area; `None` means the area. See
    /// [`Ui::set_popover_bounds`].
    popover_bounds: Option<Rect>,
    pub(crate) cursor: Cursor,
}

/// Theme roles that [`Ui`] draws and lays out its controls with (ADR 0061, ADR 0075).
///
/// [`Default`] uses the standard widget roles (`color.text`, `color.selected-row`,
/// `color.selected-row-text`, and the default control height for [`List`](crate::List) and
/// [`Table`](crate::Table) rows).
/// The command palette replaces them with its own tokens so a theme can restyle the palette
/// alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roles {
    /// Body text, headings, control labels, field text, preedit underlines, and carets.
    pub text: ColorToken,
    /// Selected row fill in lists, tables and dropdown popovers, and text field selection
    /// highlights.
    pub selected_row: ColorToken,
    /// Selected row text in lists, tables and dropdown popovers, and a text field's selected text.
    pub selected_row_text: ColorToken,
    /// Optional length token for [`List`](crate::List) and [`Table`](crate::Table) row height.
    /// `None`, or a non-finite or non-positive resolved length, falls back to the default control
    /// height (`size.text-md` line height plus twice `space.small`).
    pub row_height: Option<LengthToken>,
    /// The weight of a [`List`](crate::List) or [`Table`](crate::Table) row's text:
    /// `weight.label` for a list of names.
    ///
    /// A list row whose `RowParts::muted` is set isn't a name, so there it is in `weight.text`.
    pub row_weight: WeightToken,
    /// The weight of a selected row's text. In a list where text follows the row's own, such as a
    /// hint, the same weight as [`row_weight`](Self::row_weight) keeps that text in place.
    pub selected_row_weight: WeightToken,
    /// The weight of a plain button's or a toggle's label. A kind that says its own weight, such
    /// as [`Primary`](crate::ButtonKind::Primary), keeps it.
    pub button_weight: WeightToken,
}

impl Default for Roles {
    fn default() -> Self {
        Self {
            text: ColorToken::Text,
            selected_row: ColorToken::SelectedRow,
            selected_row_text: ColorToken::SelectedRowText,
            row_height: None,
            row_weight: WeightToken::Text,
            selected_row_weight: WeightToken::Selected,
            button_weight: WeightToken::Text,
        }
    }
}

/// The panel's area as the host's View request gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    /// The width, in pixels.
    pub width: f32,
    /// The height, in pixels.
    pub height: f32,
    /// Whether the panel has keyboard focus. Without it no focus ring, caret or popover shows.
    pub focused: bool,
}

/// What a widget tree draws: a View's answer, less the title.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// The draw list, in the panel's pixels.
    pub commands: Vec<Command>,
    /// The focused text field and its caret, where the host puts the input method's window.
    pub text_area: Option<TextArea>,
    /// The open dropdown's or menu's list, drawn above everything on surface step 2.
    pub popover: Option<Popover>,
    /// The laid-out tree's height in pixels, with the focus ring's room above and below. A box
    /// around the panel can fit its content with it: it is less than the area's height when the
    /// content is short, and more when the content overflows.
    pub height: f32,
    /// What the widgets are, for screen readers (#132): a group the size of the panel, holding
    /// a node for each widget. `None` unless [`Ui::set_semantic_tree`] asked for it, since
    /// nothing reads it before #132.
    pub semantic: Option<Node>,
}

/// The focused text field's rectangle and its caret's, in the panel's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextArea {
    /// The field.
    pub field: Rect,
    /// The caret.
    pub caret: Rect,
}

/// A list drawn above the panel and everything else: an open dropdown's options or an open menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Popover {
    /// Where it is, in the panel's pixels. It may reach outside the panel.
    pub rect: Rect,
    /// What it draws, in the panel's pixels, on surface step 2. Its shadow reaches past `rect`, so a
    /// host that clips it to the window or not at all shows the shadow whole.
    pub commands: Vec<Command>,
}

/// What an input event did.
#[derive(Clone, Debug, PartialEq)]
pub struct Response<M> {
    /// The panel's messages the widgets sent, in order.
    pub messages: Vec<M>,
    /// Whether a widget used the event. A key nothing used goes on to the host's keymap.
    pub used: bool,
    /// Whether the panel needs drawing again.
    pub redraw: bool,
    /// The pointer's cursor.
    pub cursor: Cursor,
    /// Text a copy or a cut took from a text field, for the clipboard. A plugin panel puts it
    /// there with the SDK's `host::write_clipboard`, which needs the `clipboard` permission. A
    /// paste needs nothing from the panel: the host sends the clipboard's text as committed text.
    pub copied: Option<String>,
}

/// The pointer's cursor over a widget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    /// The arrow.
    #[default]
    Arrow,
    /// A hand, over something a click acts on.
    Hand,
    /// A text beam, over text the user can edit.
    Text,
    /// A left-right arrow, over the edge of a table column the user can resize.
    ResizeLeftRight,
}

/// The widget under the pointer, and which part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hover {
    pub(crate) key: Key,
    pub(crate) spot: Spot,
}

/// A part of a widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    /// The widget as a whole.
    Whole,
    /// A segmented control's option.
    Option(usize),
    /// A list or table row: its index, and its key, which hover follows when rows move.
    Row { index: usize, key: Key },
    /// A table column's heading.
    Header(usize),
    /// A table column's right resize edge.
    Resize(usize),
    /// A number field's button that steps down.
    Down,
    /// A number field's button that steps up.
    Up,
    /// A field's text.
    Text,
}

/// The open popover: either a dropdown's list or a menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Open {
    /// An open dropdown's options, and the option the keyboard is on.
    Dropdown { key: Key, highlight: usize },
    /// An open menu, its anchor, highlighted item and the focus to restore when it closes.
    Menu {
        key: Key,
        anchor: MenuAnchor,
        highlight: Option<usize>,
        restore_focus: Option<Key>,
    },
}

impl Open {
    pub(crate) const fn key(self) -> Key {
        match self {
            Self::Dropdown { key, .. } | Self::Menu { key, .. } => key,
        }
    }
}

/// Where an open menu's popover opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuAnchor {
    /// Anchored to the menu's trigger button.
    Widget,
    /// Anchored at the pointer position of a secondary click.
    Point(Point),
}

/// An active drag of a table column's right edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Resize {
    pub(crate) key: Key,
    pub(crate) column: usize,
    pub(crate) start_x: f32,
    pub(crate) start_width: f32,
}

/// The active touch finger and how it is acting on the tree.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Touch {
    pub(crate) finger: u64,
    pub(crate) mode: TouchMode,
}

/// What the active touch finger is doing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TouchMode {
    /// Acting as the main mouse button.
    Press,
    /// Started inside one or more overflowing scrollables, below the drag threshold.
    Pending(PendingTouch),
    /// Dragging to scroll `targets` (innermost first) without momentum.
    Scrolling { last_y: f32, targets: Vec<Key> },
    /// Held until lift after its pending scrollables left the tree, so a replacement widget
    /// isn't pressed and no second finger takes over.
    Ignored,
}

/// A touch that started inside an overflowing list, table body or scroll area and hasn't moved
/// past the drag threshold yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingTouch {
    pub(crate) start: Point,
    /// Overflowing scrollable keys under `start`, innermost first.
    pub(crate) targets: Vec<Key>,
    /// Whether `start` landed on an enabled text or number field's text box.
    pub(crate) on_field_text: bool,
}

impl<M> Response<M> {
    /// An event nothing used.
    pub(crate) fn unused(cursor: Cursor) -> Self {
        Self {
            messages: Vec::new(),
            used: false,
            redraw: false,
            cursor,
            copied: None,
        }
    }
}

impl Ui {
    /// A `Ui` with nothing focused, hovered or scrolled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The widget with keyboard focus, if any.
    #[must_use]
    pub fn focus(&self) -> Option<Key> {
        self.focus
    }

    /// The widget under the pointer, if any, such as the colour whose name a picker shows.
    #[must_use]
    pub fn hovered(&self) -> Option<Key> {
        self.hover.map(|hover| hover.key)
    }

    /// Whether the input method is composing text in a field. Every key is its own then, so a view
    /// that gives keys a meaning before it passes them on leaves them alone.
    #[must_use]
    pub fn is_composing(&self) -> bool {
        let field = self.focus.and_then(|key| self.state.field(key));
        field.is_some_and(|field| field.preedit.is_some())
    }

    /// Forgets a press or a touch that hasn't ended. A view calls it when it opens something over
    /// the widgets, which then takes the release.
    pub fn cancel_press(&mut self) {
        self.pressed = None;
        self.touch = None;
        self.resize = None;
    }

    /// Where the caret stands in the text field with `key`, as a byte offset into its text, or
    /// `None` while it selects some text. A field the user hasn't touched has its caret at 0.
    /// A view reads it to give a key a meaning only at the end of the text, as a command
    /// palette's → opens the selected row there and moves the caret elsewhere.
    #[must_use]
    pub fn caret(&self, key: Key) -> Option<usize> {
        let caret = self
            .state
            .field(key)
            .map_or(Caret::at(0), |field| field.caret);
        (!caret.has_selection()).then_some(caret.caret)
    }

    /// Puts the caret of the text field with `key` at byte `offset` of its text, with nothing
    /// selected. A panel does this when the field comes back into its tree after a view without
    /// it, such as a palette level, dropped what it held. An offset past the text, or inside a
    /// character, takes the caret back to the end of the text or the start of that character.
    pub fn set_caret(&mut self, key: Key, offset: usize) {
        self.state.field_mut(key).caret = Caret::at(offset);
    }

    /// Gives keyboard focus to the widget with `key`, or to none. A panel does this to put the
    /// caret in a field when it opens.
    ///
    /// No event is being handled, so no message can go out: a number field losing focus drops
    /// what the user typed into it rather than sending it, and composing ends.
    pub fn set_focus(&mut self, key: Option<Key>) {
        if self.focus != key {
            if let Some(old) = self.focus
                && let Some(field) = self.state.existing_field_mut(old)
            {
                if field.draft.take().is_some() {
                    field.history.clear();
                } else {
                    field.history.break_run();
                }
            }
            self.state.end_composing();
            self.open = None;
            if self.resize.take().is_some() {
                self.cursor = Cursor::Arrow;
            }
        }
        self.focus = key;
    }

    /// Lets an open dropdown's or menu's popover open anywhere in `bounds`, in this `Ui`'s
    /// pixels. `None`, the default, keeps popovers inside the area the `Ui` views.
    ///
    /// A popover opens below its button and flips above only when it doesn't fit below. A
    /// strip one control tall, such as a shell's top bar, passes the window below it, so its
    /// menus open there instead of over their buttons. [`Popover::rect`] may then lie outside
    /// the area, and the host draws it on top. Bounds that aren't finite or have no size count
    /// as `None`. Set them again whenever the window resizes.
    ///
    /// A popover starts at its control's left edge. One wider than its control moves left where it
    /// would leave the bounds.
    pub fn set_popover_bounds(&mut self, bounds: Option<Rect>) {
        self.popover_bounds = bounds;
    }

    /// Where a popover may open: the bounds [`set_popover_bounds`](Self::set_popover_bounds)
    /// gave, or the area.
    pub(crate) fn popover_room(&self) -> Rect {
        let usable = |rect: &Rect| {
            [rect.x, rect.y, rect.width, rect.height]
                .iter()
                .all(|v| v.is_finite())
                && rect.width > 0.0
                && rect.height > 0.0
        };
        self.popover_bounds.filter(usable).unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: self.area.width,
            height: self.area.height,
        })
    }

    /// Whether [`view`](Self::view) builds the semantic tree, which it doesn't by default.
    pub fn set_semantic_tree(&mut self, build: bool) {
        self.semantic = build;
    }

    /// The theme roles this `Ui` draws and lays out controls with.
    #[must_use]
    pub const fn roles(&self) -> Roles {
        self.roles
    }

    /// Replaces the theme roles this `Ui` draws and lays out controls with.
    pub fn set_roles(&mut self, roles: Roles) {
        self.roles = roles;
    }

    /// Draws compact controls, for a dense list with a button on each row: buttons
    /// `space.small` lower than `size.control` with their labels at `size.text-sm`, and quiet
    /// ones muted until the pointer is over them. Text fields are half of `space.small` taller than
    /// the buttons and filled with `color.background`, and links lose their padding and hover
    /// fill.
    #[cfg(feature = "decorations")]
    pub fn set_compact(&mut self, compact: bool) {
        self.compact = compact;
    }

    /// Draws the button with `key` as if the pointer were over it, for a view that lays out each
    /// of its rows on its own and finds what the pointer is over itself.
    #[cfg(feature = "decorations")]
    pub fn set_hover(&mut self, key: Option<Key>) {
        self.hover = key.map(|key| Hover {
            key,
            spot: Spot::Whole,
        });
    }

    /// Forgets every run of text measured so far, so the next View measures again. A panel
    /// calls it on each Theme message.
    pub fn forget_measures(&mut self) {
        self.measures.clear();
    }

    /// Lays `root` out in `area` and draws it.
    ///
    /// The area is kept for the input that follows, since an Input request carries no size.
    pub fn view<M>(
        &mut self,
        root: &Widget<'_, M>,
        area: Area,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Frame {
        self.view_with(root, area, (lengths, measure), None)
    }

    /// As [`view`](Self::view). With `dividers`, a [`Card`](crate::Card) draws those of the outer
    /// column itself, and gets the middle of each.
    pub(crate) fn view_with<M>(
        &mut self,
        root: &Widget<'_, M>,
        area: Area,
        (lengths, measure): (&Lengths, &dyn Measure),
        dividers: Option<&mut Vec<f32>>,
    ) -> Frame {
        self.area = area;
        let mut measures = core::mem::take(&mut self.measures);
        measures.begin(lengths, measure);
        measures.begin_view();
        let ctx =
            Ctx::with_roles(lengths, measure, &measures, self.roles).with_compact(self.compact);
        let mut laid = self.lay_out(ctx, root);
        // Input lays out without this, since a divider takes none and has no key.
        if let Some(dividers) = dividers {
            *dividers = laid.lift_dividers();
        }
        let look = self.look();
        let bounds = self.popover_room();
        let popover = self.open_popover(&laid).and_then(|(widget, open)| {
            let shown = Rect {
                x: 0.0,
                y: 0.0,
                width: area.width,
                height: area.height,
            };
            let clip = laid.clip_of(open.key(), shown)?;
            popover(ctx, &look, widget, open, (bounds, clip))
        });
        let frame = Frame {
            commands: draw(ctx, &look, &laid),
            text_area: self.text_area(ctx, &laid),
            popover,
            height: laid.rect.height + 2.0 * ctx.ring(),
            semantic: self
                .semantic
                .then(|| semantic(ctx, &look, &laid, (area, bounds))),
        };
        measures.end_view();
        self.measures = measures;
        frame
    }

    /// Where the widget with `key` is in `root`, laid out as the last [`view`](Self::view) did, in
    /// the panel's pixels. A host opens a card of its own beside it.
    pub fn rect_of<M>(
        &mut self,
        root: &Widget<'_, M>,
        key: Key,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Option<Rect> {
        let mut measures = core::mem::take(&mut self.measures);
        measures.begin(lengths, measure);
        let ctx = Ctx::with_roles(lengths, measure, &measures, self.roles);
        let rect = self.lay_out(ctx, root).find(key).map(|laid| laid.rect);
        self.measures = measures;
        rect
    }

    /// Lays `root` out at the last area's width, and forgets what it kept for widgets the tree
    /// no longer holds.
    pub(crate) fn lay_out<'w, M>(&mut self, ctx: Ctx<'_>, root: &'w Widget<'w, M>) -> Laid<'w, M> {
        let laid = lay_out(ctx, &self.state, root, self.area.width);
        self.settle(&laid);
        laid
    }

    /// What drawing needs: focus and the open popover only while the panel has focus.
    pub(crate) fn look(&self) -> Look {
        Look {
            focus: self.focus.filter(|_| self.area.focused),
            hover: self.hover,
            open: self.open.filter(|_| self.area.focused),
            resizing: self.resize.map(|resize| (resize.key, resize.column)),
            roles: self.roles,
        }
    }

    /// Keeps each field's scroll and each scrolling widget's offset as layout clamped them,
    /// and drops what belongs to widgets that are gone.
    fn settle<M>(&mut self, laid: &Laid<'_, M>) {
        let mut seen = Vec::new();
        remember(&mut self.state, laid, &mut seen);
        seen.sort_unstable();
        let present = |key: Key| seen.binary_search(&key).is_ok();
        self.state.keep(present);
        self.settle_open(laid, &present);
        if self.focus.is_some_and(|key| !present(key)) {
            self.focus = None;
        }
        if self.hover.is_some_and(|hover| !present(hover.key)) {
            self.hover = None;
        }
        if self.pressed.is_some_and(|key| !present(key)) {
            self.pressed = None;
        }
        if let Some(resize) = self.resize {
            let valid = laid.find(resize.key).is_some_and(|node| {
                matches!(node.widget, Widget::Table(table) if table.column_resizable(resize.column))
            });
            if !valid {
                self.resize = None;
                self.cursor = Cursor::Arrow;
            }
        }
        if let Some(touch) = &mut self.touch {
            match &mut touch.mode {
                TouchMode::Press | TouchMode::Ignored => {}
                TouchMode::Pending(pending) => {
                    pending.targets.retain(|&key| present(key));
                    if pending.targets.is_empty() {
                        touch.mode = TouchMode::Ignored;
                    }
                }
                TouchMode::Scrolling { targets, .. } => {
                    targets.retain(|&key| present(key));
                }
            }
        }
    }

    fn settle_open<M>(&mut self, laid: &Laid<'_, M>, present: &impl Fn(Key) -> bool) {
        let Some(open) = self.open else {
            return;
        };
        match open {
            Open::Dropdown { key, .. } => {
                if !present(key) {
                    self.open = None;
                }
            }
            Open::Menu {
                key,
                anchor,
                mut highlight,
                mut restore_focus,
            } => {
                if restore_focus.is_some_and(|prior| !present(prior)) {
                    restore_focus = None;
                }
                let valid = laid.find(key).and_then(|node| {
                    let Widget::Menu(menu) = node.widget else {
                        return None;
                    };
                    (!menu.items.is_empty()).then_some(menu)
                });
                let Some(menu) = valid else {
                    self.open = None;
                    self.focus = restore_focus;
                    return;
                };
                if highlight.is_some_and(|i| !menu.items.get(i).is_some_and(MenuItem::is_enabled)) {
                    highlight = None;
                }
                self.open = Some(Open::Menu {
                    key,
                    anchor,
                    highlight,
                    restore_focus,
                });
            }
        }
    }

    fn open_popover<'a, 'w, M>(&self, laid: &'a Laid<'w, M>) -> Option<(&'a Laid<'w, M>, Open)> {
        let open = self.look().open?;
        laid.find(open.key()).map(|widget| (widget, open))
    }

    /// The focused field's rectangle and caret, while the panel has focus.
    fn text_area<M>(&self, ctx: Ctx<'_>, laid: &Laid<'_, M>) -> Option<TextArea> {
        let focused = laid.find(self.look().focus?)?;
        let Part::Field(field) = &focused.part else {
            return None;
        };
        let text_box = field_box(focused.rect, field);
        let x =
            text_box.x + field.lead - field.scroll + x_at(&field.metrics, field.caret_in_shown());
        let line = ctx.line_height();
        Some(TextArea {
            field: text_box,
            caret: Rect {
                x,
                y: text_box.y + (text_box.height - line) / 2.0,
                width: ctx.length(LengthToken::ThinLineWidth),
                height: line,
            },
        })
    }
}

/// Where a field's text goes: all of a text field, and a number field between its buttons, less
/// its unit.
pub(crate) fn field_box(rect: Rect, field: &FieldPart) -> Rect {
    Rect {
        x: rect.x + field.button,
        width: (rect.width - 2.0 * field.button - field.unit).max(0.0),
        ..rect
    }
}

fn remember<M>(state: &mut State, laid: &Laid<'_, M>, seen: &mut Vec<Key>) {
    if let Some(key) = laid.widget.key() {
        seen.push(key);
        match &laid.part {
            Part::Field(field) => {
                let kept = state.field_mut(key);
                kept.scroll = field.scroll;
                kept.caret = field.caret;
                kept.history.sync(&field.text);
            }
            Part::Rows { offset, .. } | Part::Scroll { offset, .. } => {
                state.set_scroll(key, *offset);
            }
            Part::Table { offset, .. } => {
                state.set_scroll(key, *offset);
                if let Widget::Table(table) = laid.widget
                    && table.on_sort.is_some()
                {
                    let headers = table
                        .columns
                        .iter()
                        .enumerate()
                        .filter(|(_, col)| col.sortable)
                        .map(|(column, _)| table.header_key(column));
                    seen.extend(headers);
                }
            }
            #[cfg(feature = "button-shortcuts")]
            Part::Shortcut { .. } => {}
            Part::None
            | Part::Upright
            | Part::Lifted
            | Part::Lines { .. }
            | Part::Label(_)
            | Part::Options(_) => {}
        }
    }
    for child in &laid.children {
        remember(state, child, seen);
    }
}
