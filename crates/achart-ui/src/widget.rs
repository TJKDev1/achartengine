//! The widgets a panel builds its tree from.
//!
//! Each widget is a plain struct with public fields, wrapped in [`Widget`]. The constructors on
//! [`Widget`] cover the common case, and a panel sets the remaining fields on the struct when it
//! needs them. A widget that reacts to the user carries the message to send, or a function that
//! makes it from the new value; a widget without one is disabled, drawn faint and skipped by
//! Tab.
//!
//! A tree borrows from the panel's state for as long as it lives, `'a`: its text is a
//! [`Cow`], so a label the panel keeps costs no copy, and a [`List`] reads its rows through
//! [`Rows`] only as far as it shows them.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_draw::Paint;
use achart_draw::semantic::Sort;
use achart_draw::theme::LengthToken;

use crate::{Icon, Key};

/// Makes a panel's message from a widget's new value, such as a text field's text. It may
/// borrow what the tree borrows, such as the name of the setting a form's field edits.
pub struct Handler<'a, T, M>(Box<dyn Fn(T) -> M + 'a>);

impl<'a, T, M> Handler<'a, T, M> {
    /// A handler that calls `make`.
    pub fn new(make: impl Fn(T) -> M + 'a) -> Self {
        Self(Box::new(make))
    }

    /// The message for `value`.
    pub fn message(&self, value: T) -> M {
        (self.0)(value)
    }
}

impl<T, M> fmt::Debug for Handler<'_, T, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Handler")
    }
}

/// One node of a panel's widget tree. `M` is the panel's message type, which
/// [`Ui::input`](crate::Ui::input) returns for what the user did.
#[derive(Debug)]
pub enum Widget<'a, M> {
    /// Text the user reads.
    Text(Text<'a>),
    /// A line drawing `size.icon` square.
    Icon(Picture),
    /// A key the user may press and what it does, such as `Esc Close` in a footer.
    #[cfg(feature = "row-parts")]
    KeyHint(KeyHint<'a>),
    /// A button.
    Button(Button<'a, M>),
    /// A button with a shortcut after its label, such as `Remove ⌘⌫`. The shortcut is muted
    /// on the usual surface and uses the label's colour on a filled button.
    /// The panel handles the shortcut. Screen readers get it as the button's value
    /// even when the button is too narrow or shows only an icon. An empty hint adds no gap.
    #[cfg(feature = "button-shortcuts")]
    ButtonWithShortcut(Button<'a, M>, Cow<'a, str>),
    /// A box the user ticks, or a switch.
    Checkbox(Checkbox<'a, M>),
    /// A one-line text field.
    TextField(TextField<'a, M>),
    /// A number field with steppers.
    NumberField(NumberField<'a, M>),
    /// Two to four options side by side, one of them chosen.
    Segmented(Choices<'a, M>),
    /// A button that opens a list of options as the panel's popover.
    Dropdown(Choices<'a, M>),
    /// A colour, shown as a square with its name.
    Swatch(Swatch<'a, M>),
    /// A colour setting's control: the colour, its name and a chevron in an outline.
    #[cfg(feature = "decorations")]
    SwatchField(SwatchField<'a, M>),
    /// One of the colours a picker offers.
    #[cfg(feature = "decorations")]
    SwatchTile(SwatchTile<'a, M>),
    /// A small round mark that opens something, such as where a setting's value was set.
    #[cfg(feature = "decorations")]
    Dot(Dot<'a, M>),
    /// A list of rows, one of which may be selected.
    List(List<'a, M>),
    /// A table of columns and rows, with optional sorting, resizing and row selection.
    Table(Table<'a, M>),
    /// A menu of actions drawn as the panel's popover, opened from a button or a secondary click.
    Menu(Menu<'a, M>),
    /// An area of a fixed height whose content scrolls.
    Scroll(Scroll<'a, M>),
    /// Widgets in a row or a column.
    Stack(Stack<'a, M>),
    /// Widgets in a grid, row by row.
    Grid(Grid<'a, M>),
    /// Space that takes the width a row has left, pushing what follows it to the right.
    Fill,
    /// A line between parts of a panel: across a column, or upright between groups of a row,
    /// as tall as the row less `space.small` above and below. One directly in the outer column of a
    /// [`Card`](crate::Card) runs from edge to edge of the card.
    Divider,
}

/// Text the user reads. It wraps at spaces to the width it is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text<'a> {
    /// The text.
    pub content: Cow<'a, str>,
    /// How it looks.
    pub style: TextStyle,
}

/// A key or chord and what pressing it does, such as `⌘ ↵ Keep open`: each key in a box outlined
/// in `color.divider`, as a list row's [`RowEnd::Keys`], then the label, all in
/// `color.text-muted` at `size.text-sm`. It takes no input: the view handles the key itself.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(feature = "row-parts")]
pub struct KeyHint<'a> {
    /// The keys, each in its own box, such as `["⌘", "↵"]`.
    pub keys: Vec<Cow<'a, str>>,
    /// What the keys do, such as `Keep open`.
    pub label: Cow<'a, str>,
}

/// How a [`Text`] looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    /// Body text, in `color.text`.
    Body,
    /// Body text in `weight.strong`, without a heading rule.
    #[cfg(feature = "decorations")]
    Strong,
    /// Body text in `weight.label`, such as the name of a setting or a symbol.
    #[cfg(feature = "decorations")]
    Label,
    /// The label over a group of rows, such as the command palette's `Recent`: muted, in
    /// `weight.label`.
    #[cfg(feature = "row-parts")]
    GroupLabel,
    /// Text in `color.text`, `size.text-lg` and `weight.label`, such as the label of a form's
    /// primary field.
    #[cfg(feature = "decorations")]
    Lead,
    /// The name of what a page is about, in `color.text`, `size.text-xl` and `weight.strong`,
    /// without a heading's rule.
    #[cfg(feature = "decorations")]
    Title,
    /// Muted text at `size.text-xs` in a thin outline, its corners `radius.large`. Rows and grids
    /// keep it on one line. Its baseline is that of body text beside it.
    #[cfg(feature = "decorations")]
    Tag,
    /// A [`Tag`](Self::Tag) that stands out: `color.text`, outlined in `color.text-muted`.
    #[cfg(feature = "decorations")]
    StrongTag,
    /// A [`Tag`](Self::Tag) for something that went wrong: `color.down-text`, outlined in
    /// `color.danger`.
    #[cfg(feature = "decorations")]
    DangerTag,
    /// Muted text at `size.text-sm`, whose baseline is that of body text beside it.
    #[cfg(feature = "decorations")]
    Small,
    /// [`Small`](Self::Small) text in `color.text`, such as a value beside its muted label.
    #[cfg(feature = "decorations")]
    SmallBody,
    /// [`Small`](Self::Small) text in `weight.strong`, such as a section's title.
    #[cfg(feature = "decorations")]
    SmallStrong,
    /// [`Small`](Self::Small) text in `font.mono`, such as an id or a line of a log.
    #[cfg(feature = "decorations")]
    Code,
    /// Body text with a dot in the given colour beside its first line: round, or square in a
    /// theme whose `radius.large` is 0.
    #[cfg(feature = "decorations")]
    Bullet(achart_draw::theme::ColorToken),
    /// Secondary text, in `color.text-muted`.
    Muted,
    /// A section's heading, larger and in `weight.strong`, with the theme's heading rule under it.
    Heading,
    /// Text the user should stop and read, such as a value a form refused, in
    /// `color.down-text`.
    Warning,
}

/// An icon as a widget of its own, in the colour of a text style. The style only chooses the
/// colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Which icon.
    pub icon: Icon,
    /// Its colour: a heading's or body text's is `color.text`, muted text's `color.text-muted`
    /// and a warning's `color.down-text`.
    pub style: TextStyle,
}

/// A button, `size.control` tall, or taller when its text needs it. Its label is in
/// [`Roles::button_weight`](crate::Roles::button_weight) unless its kind says otherwise.
#[derive(Debug)]
pub struct Button<'a, M> {
    /// The button's key.
    pub key: Key,
    /// Its label. A button showing only its icon still has one, for screen readers.
    pub label: Cow<'a, str>,
    /// An icon before the label, or in place of it.
    pub icon: ButtonIcon,
    /// How much it stands out.
    pub kind: ButtonKind,
    /// The message a click or Space sends, or `None` to disable the button.
    pub on_press: Option<M>,
}

/// Where a [`Button`] shows its icon, if it has one: `size.icon` square in its label's colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonIcon {
    /// The label alone.
    #[default]
    None,
    /// The icon, then the label.
    Before(Icon),
    /// The icon alone, on a square button. A quiet one draws it in `color.text-muted` until the
    /// pointer is over it, as a toolbar's icons are.
    Only(Icon),
}

/// How much a [`Button`] stands out, and whether it is a toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// The main action of a view, filled with `color.accent` and labelled in `weight.label`. A view
    /// has at most one.
    Primary,
    /// Any other action, outlined with `color.border`.
    Secondary,
    /// An action that shouldn't draw the eye, with no outline until the pointer is over it.
    Quiet,
    /// An action that destroys something, such as overwriting a file: outlined with
    /// `color.down` and labelled in `color.down-text` rather than solid-filled, so it doesn't
    /// look like the main action.
    Destructive,
    /// A destructive confirmation filled with `color.danger`, labelled in `color.on-accent` and
    /// `weight.strong`. Disabled, it keeps a faint red fill with a muted label.
    #[cfg(feature = "decorations")]
    Danger,
    /// A quiet button with its label underlined, in `weight.text`.
    #[cfg(feature = "decorations")]
    Link,
    /// A quiet button with a bold label, such as Undo in a toast.
    #[cfg(feature = "decorations")]
    StrongQuiet,
    /// An item's name that is itself a button, such as a row that opens its details: its text
    /// alone, in `weight.label` and at body size whatever size the other controls are, underlined
    /// under the pointer.
    #[cfg(feature = "decorations")]
    Name,
    /// The [`Name`](Self::Name) of an item that is off or removed: muted and in
    /// `weight.text`.
    #[cfg(feature = "decorations")]
    DimName,
    /// A toggle that is on, labelled in `color.selected-option-text`. By default it shares a
    /// selected option's fill and outline. A positive `width.selected-option-underline` replaces
    /// both with a line along the bottom edge in `color.selected-option-underline`.
    /// A screen reader hears it as pressed. The same toggle when off is [`Off`](Self::Off).
    On,
    /// The same toggle when off: drawn as [`Quiet`](Self::Quiet). A screen reader hears it as a
    /// toggle that isn't pressed, so the user knows pressing it turns something on.
    Off,
}

/// A box the user ticks and unticks, or a switch. Its label wraps at spaces to the width it
/// gets, beside the mark.
#[derive(Debug)]
pub struct Checkbox<'a, M> {
    /// The checkbox's key.
    pub key: Key,
    /// Its label, after the box.
    pub label: Cow<'a, str>,
    /// Whether it is ticked.
    pub checked: bool,
    /// A box or a switch.
    pub look: CheckLook,
    /// Makes the message for a click or Space from the new state, or `None` to disable it.
    pub on_toggle: Option<Handler<'a, bool, M>>,
}

/// How a [`Checkbox`] looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckLook {
    /// A square with a tick.
    Box,
    /// A switch, which settings forms use for a bool.
    Switch,
}

/// A one-line text field.
///
/// The panel keeps the text; `Ui` keeps the caret, the selection, the text being composed and
/// the field's undo history. Each edit sends the whole new text. Typing arrives as the input
/// method's committed text (ADR 0009), and the keys move the caret, select, delete, undo and
/// redo.
#[derive(Debug)]
pub struct TextField<'a, M> {
    /// The field's key.
    pub key: Key,
    /// The text.
    pub text: Cow<'a, str>,
    /// What a screen reader calls the field.
    pub label: Cow<'a, str>,
    /// A word or two the empty field shows in `color.text-muted`, such as `Search`, or empty for
    /// none. It goes once the user types or composes text.
    pub placeholder: Cow<'a, str>,
    /// A box, or a search field.
    pub look: FieldLook,
    /// Makes the message for an edit from the new text, or `None` to disable the field.
    pub on_change: Option<Handler<'a, String, M>>,
    /// The message Enter sends, if any.
    pub on_submit: Option<M>,
}

/// How a [`TextField`] looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldLook {
    /// Outlined with `color.border`, with the focus ring while it has focus.
    #[default]
    Box,
    /// A magnifier before the text and no outline: the head of a search box, which draws its
    /// own divider under it. It holds focus while its box is open, so the caret shows the focus
    /// and no ring is drawn.
    Search,
}

/// A number field: a text field for the number and its unit, with a button on each side to step
/// it, all in one outline. The field has room for either limit, up to 8 times `size.text-md`.
///
/// While the user types, `Ui` keeps what they typed. Enter, Tab or a press elsewhere reads it,
/// clamps it to the limits and sends it; text that isn't a number goes back to the value. The
/// arrow keys and the buttons step the value by `step`.
#[derive(Debug)]
pub struct NumberField<'a, M> {
    /// The field's key.
    pub key: Key,
    /// The value.
    pub value: f64,
    /// Whether Enter on the value already shown sends it, as a settings form needs when the edited
    /// layer doesn't hold that value. Otherwise only a new value is sent.
    pub sends_shown: bool,
    /// The smallest value.
    pub min: f64,
    /// The largest value.
    pub max: f64,
    /// How far the arrows and the buttons move the value. The field shows as many decimals as
    /// the step has, so a step of 1 shows whole numbers.
    pub step: f64,
    /// A short label for the unit, such as `bars`, or empty for none.
    pub unit: Cow<'a, str>,
    /// What a screen reader calls the field.
    pub label: Cow<'a, str>,
    /// Makes the message for a new value, or `None` to disable the field.
    pub on_change: Option<Handler<'a, f64, M>>,
}

/// A set of options of which one is chosen, drawn as a [`Widget::Segmented`] or a
/// [`Widget::Dropdown`].
#[derive(Debug)]
pub struct Choices<'a, M> {
    /// The control's key.
    pub key: Key,
    /// The options' labels, in order.
    pub options: Vec<Cow<'a, str>>,
    /// The index of the chosen option. One past the end chooses none.
    pub selected: usize,
    /// Whether picking the option already chosen sends it, as a settings form needs when the edited
    /// layer doesn't hold that value. Enter or Space on a segmented control picks it too. Otherwise
    /// only another option is sent.
    pub sends_shown: bool,
    /// What a screen reader calls the control.
    pub label: Cow<'a, str>,
    /// Makes the message for a choice from the option's index, or `None` to disable it.
    pub on_select: Option<Handler<'a, usize, M>>,
}

/// A colour, such as a setting's: a square filled with it and its name.
#[derive(Debug)]
pub struct Swatch<'a, M> {
    /// The swatch's key.
    pub key: Key,
    /// The colour, usually a theme token, so the square follows the theme.
    pub paint: Paint,
    /// Its name, such as `Series 2` or `#ff8800`.
    pub label: Cow<'a, str>,
    /// The message a click or Space sends, such as opening a colour picker, or `None` to
    /// disable it.
    pub on_press: Option<M>,
}

/// A colour in a form, as a control that opens a picker: a square of the colour, its name and a
/// dropdown's chevron, outlined and as tall as the other controls. It is at least 7.4 times
/// `size.text-md` wide, so the fields of short names line up.
#[cfg(feature = "decorations")]
#[derive(Debug)]
pub struct SwatchField<'a, M> {
    /// The field's key.
    pub key: Key,
    /// The colour, usually a theme token, so the square follows the theme.
    pub paint: Paint,
    /// The colour's name, such as `Series 2` or `#FF8800`.
    pub name: Cow<'a, str>,
    /// What a screen reader calls the field, such as `Line colour`.
    pub label: Cow<'a, str>,
    /// The message a click, Enter or Space sends to open the picker, or `None` to disable the field.
    pub on_press: Option<M>,
}

/// One of the colours a picker offers: a square of it, a little smaller than a control, with a tick
/// if it is the one in use.
#[cfg(feature = "decorations")]
#[derive(Debug)]
pub struct SwatchTile<'a, M> {
    /// The tile's key.
    pub key: Key,
    /// The colour, usually a theme token.
    pub paint: Paint,
    /// Its name, such as `Series 2`.
    pub name: Cow<'a, str>,
    /// Whether the name shows beside the square. A screen reader always hears it.
    pub shows_name: bool,
    /// The colour of the tick, or `None` for a colour that isn't in use. It has to show on
    /// [`paint`](Self::paint), as the theme's `ink_on` does.
    pub tick: Option<Paint>,
    /// The message a click, Enter or Space sends to use the colour.
    pub on_press: M,
}

/// A small round mark that opens something: a dot three quarters of `space.medium` across in a
/// `size.icon` square that takes the press. Under the pointer or with focus it grows to
/// `space.medium`. A theme whose `radius.large` is 0 draws it square.
#[cfg(feature = "decorations")]
#[derive(Debug)]
pub struct Dot<'a, M> {
    /// The dot's key.
    pub key: Key,
    /// What a screen reader calls it, such as `Length, changed`.
    pub label: Cow<'a, str>,
    /// Whether it is drawn faint, as beside a setting that has no effect now. It still takes a
    /// press.
    pub faint: bool,
    /// The message a click, Enter or Space sends, or `None` to disable the dot, which also draws
    /// it faint.
    pub on_press: Option<M>,
}

/// A list of rows of text, one of which may be selected. It reads, lays out and measures only
/// the rows it shows, so it can hold thousands.
pub struct List<'a, M> {
    /// The list's key.
    pub key: Key,
    /// The rows, which the list reads one by one as it shows them.
    pub rows: &'a dyn Rows,
    /// The selected row, if any.
    pub selected: Option<usize>,
    /// How many rows it shows at once; it scrolls through the rest.
    pub shown: usize,
    /// What a screen reader calls the list.
    pub label: Cow<'a, str>,
    /// Makes the message for a selection from the row's index, or `None` to disable it.
    pub on_select: Option<Handler<'a, usize, M>>,
}

/// The rows of a [`List`], read one at a time. A `Vec` or an array of strings is rows as it is;
/// a panel implements this for its own state, so building a tree copies none of it.
///
/// A watchlist keeps its symbols and builds its list borrowing them, keyed by symbol so a row
/// keeps its hover when one is added above it:
///
/// ```
/// use std::borrow::Cow;
///
/// use achart_ui::{Handler, Key, List, Rows, Widget};
///
/// struct Watchlist {
///     symbols: Vec<String>,
///     selected: Option<usize>,
/// }
///
/// impl Rows for Watchlist {
///     fn len(&self) -> usize {
///         self.symbols.len()
///     }
///
///     fn row(&self, index: usize) -> Cow<'_, str> {
///         self.symbols.get(index).map_or(Cow::Borrowed(""), |s| Cow::Borrowed(s.as_str()))
///     }
///
///     fn key(&self, index: usize) -> Option<Key> {
///         self.symbols.get(index).map(|symbol| Key::named(symbol))
///     }
/// }
///
/// enum Message {
///     Select(usize),
/// }
///
/// impl Watchlist {
///     /// The tree lives as long as the borrow of `self`, so it reads the symbols in place.
///     fn tree(&self) -> Widget<'_, Message> {
///         Widget::list(Key(1), "Watchlist", self, self.selected, Message::Select)
///     }
/// }
/// ```
pub trait Rows {
    /// How many rows there are.
    fn len(&self) -> usize;

    /// Whether there are none. A list with none takes no focus.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The text of row `index`, which is below [`len`](Self::len).
    fn row(&self, index: usize) -> Cow<'_, str>;

    /// The key of row `index`, naming the row rather than its place, such as by its symbol, so
    /// its hover stays on it when rows above it change. `None`, the default, keys a row by its
    /// index under the list's key.
    fn key(&self, index: usize) -> Option<Key> {
        let _ = index;
        None
    }

    /// What row `index` shows around its text: an icon before it, a hint after it, the parts
    /// at its end and a chevron. The default, [`RowParts::default`], shows the text alone.
    ///
    /// A list keeps a column for icons when any row it shows has one, and one for chevrons when
    /// any has one, so the rows' texts and ends line up.
    ///
    /// Only with the `row-parts` feature, which the host's command palette turns on.
    #[cfg(feature = "row-parts")]
    fn parts(&self, index: usize) -> RowParts<'_> {
        let _ = index;
        RowParts::default()
    }
}

/// What a [`List`] row shows around its text, from [`Rows::parts`]: one grid for every row,
/// `icon · text + hint · why · end · chevron`.
#[cfg(feature = "row-parts")]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowParts<'a> {
    /// A drawing before the text, in `color.text-muted`.
    pub icon: Option<Icon>,
    /// Secondary text right after the row's text, smaller and in `color.text-muted`, such as
    /// a command's inputs. Empty for none.
    pub hint: Cow<'a, str>,
    /// Why the row is listed when its text doesn't say, such as the alias `split` that found
    /// "Layout: two charts": a small badge outlined in `color.divider`, before the end, at most
    /// [`MAX_WHY_WIDTH`] wide and a third of the room the text has, left out when that is
    /// narrower than a line. A screen reader hears it as `alias split`. Empty for none.
    pub why: Cow<'a, str>,
    /// What the row shows at its right end, left to right.
    pub end: Vec<RowEnd<'a>>,
    /// Whether a chevron at the far right says the row opens a level of its own.
    pub chevron: bool,
    /// Draws the row's text in `color.text-muted`, for a row that matters less but still opens,
    /// such as a settings page with no search results. A selected or disabled row keeps its usual
    /// colour.
    ///
    /// A muted row isn't a name: in a list whose rows are in `weight.label`, its text is in
    /// `weight.text`.
    pub muted: bool,
}

/// The widest a row's why badge gets, in pixels; longer text is cut at its edge.
#[cfg(feature = "row-parts")]
pub const MAX_WHY_WIDTH: f32 = 120.0;

/// One part at the right end of a [`List`] row.
#[cfg(feature = "row-parts")]
#[derive(Clone, Debug, PartialEq)]
pub enum RowEnd<'a> {
    /// Text in `color.text-muted`, such as a place or a count.
    Text(Cow<'a, str>),
    /// Muted text the row shows only while it is selected, such as who made it.
    Selected(Cow<'a, str>),
    /// Keys to press, each in a small box outlined in `color.divider`, such as `⌥` and `2`.
    Keys(Vec<Cow<'a, str>>),
    /// A toggle: a dot in the row's text colour when it is on, and nothing, taking no room,
    /// when it is off. A screen reader hears the row as checked or not.
    Dot(bool),
    /// A switch, on or off, as a [`Checkbox`] with [`CheckLook::Switch`] draws it: a setting
    /// that is on or off. A screen reader hears the row as checked when it's on, and "on" or
    /// "off" in its value. The row handles what pressing it does.
    Switch(bool),
    /// A price's change, such as `+2.14%`, in `color.up-text` when `rising` is `Some(true)`,
    /// `color.down-text` when `Some(false)`, and `color.text-muted` when `None` (on a selected
    /// row, `color.selected-row-up` and `color.selected-row-down`).
    Change {
        /// The change as the row shows it.
        text: Cow<'a, str>,
        /// Which way the price moved, or `None` for no change.
        rising: Option<bool>,
    },
}

impl<S: AsRef<str>, const N: usize> Rows for [S; N] {
    fn len(&self) -> usize {
        N
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        self.get(index)
            .map_or(Cow::Borrowed(""), |row| Cow::Borrowed(row.as_ref()))
    }
}

impl<S: AsRef<str>> Rows for Vec<S> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn row(&self, index: usize) -> Cow<'_, str> {
        self.get(index)
            .map_or(Cow::Borrowed(""), |row| Cow::Borrowed(row.as_ref()))
    }
}

impl<M> fmt::Debug for List<'_, M> {
    /// The list's fields, with how many rows it has in place of the rows.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("List")
            .field("key", &self.key)
            .field("rows", &self.rows.len())
            .field("selected", &self.selected)
            .field("shown", &self.shown)
            .field("label", &self.label)
            .field("on_select", &self.on_select)
            .finish()
    }
}

impl<M> List<'_, M> {
    /// The rows a list scrolled to `first` shows: as many as it shows at once and the next,
    /// which may show in part, but no further than its last row.
    pub(crate) fn shown_rows(&self, first: usize) -> core::ops::Range<usize> {
        let end = first.saturating_add(self.shown).saturating_add(1);
        first..end.min(self.rows.len())
    }

    /// The key of row `index`: the one [`Rows::key`] gives, or one derived from the list's.
    #[must_use]
    pub fn row_key(&self, index: usize) -> Key {
        self.rows
            .key(index)
            .unwrap_or_else(|| self.key.child(index as u64))
    }
}

/// One column of a [`Table`].
#[derive(Clone, Debug, PartialEq)]
pub struct Column<'a> {
    /// The column's heading.
    pub heading: Cow<'a, str>,
    /// The column's width, in pixels. Non-finite or very small widths are clamped during layout.
    pub width: f32,
    /// How the table is sorted by this column, drawn in the heading and reported in the semantic
    /// tree.
    pub sort: Sort,
    /// Whether pressing this heading sends [`Table::on_sort`].
    pub sortable: bool,
    /// Whether dragging this column's right edge sends [`Table::on_resize`].
    pub resizable: bool,
}

impl<'a> Column<'a> {
    /// A sortable, resizable, unsorted column with `heading` and `width`.
    #[must_use]
    pub fn new(heading: impl Into<Cow<'a, str>>, width: f32) -> Self {
        Self {
            heading: heading.into(),
            width,
            sort: Sort::None,
            sortable: true,
            resizable: true,
        }
    }
}

/// A table with a pinned header row and a scrollable body of virtualized rows.
///
/// Only the visible rows are read from [`rows`](Self::rows) and drawn, as in [`List`]. Pressing a
/// sortable column heading sends [`on_sort`](Self::on_sort), dragging a resizable column's right
/// edge sends [`on_resize`](Self::on_resize), and selecting a row sends
/// [`on_select`](Self::on_select).
pub struct Table<'a, M> {
    /// The table's key.
    pub key: Key,
    /// The columns, in left-to-right order.
    pub columns: Vec<Column<'a>>,
    /// The rows, read cell by cell only while visible.
    pub rows: &'a dyn TableRows,
    /// The selected row, if any.
    pub selected: Option<usize>,
    /// How many body rows it shows at once; it scrolls through the rest.
    pub shown: usize,
    /// What a screen reader calls the table.
    pub label: Cow<'a, str>,
    /// Makes the message for selecting a row from its index, or `None` to disable row selection.
    pub on_select: Option<Handler<'a, usize, M>>,
    /// Makes the message for pressing a sortable column heading from its column index, or `None`
    /// to disable sorting.
    pub on_sort: Option<Handler<'a, usize, M>>,
    /// Makes the message for dragging a resizable column edge from `(column, new_width)`, or
    /// `None` to disable resizing.
    pub on_resize: Option<Handler<'a, (usize, f32), M>>,
}

/// The rows of a [`Table`], read one cell at a time. Only visible rows are read, so a panel can
/// implement this directly over its own data without copying it.
pub trait TableRows {
    /// How many rows there are.
    fn len(&self) -> usize;

    /// Whether there are none.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The text of cell `(row, column)`, where `row` is below [`len`](Self::len).
    fn cell(&self, row: usize, column: usize) -> Cow<'_, str>;

    /// The key of row `index`, naming the row rather than its place, such as by its symbol, so
    /// its hover stays on it when rows above it change. `None`, the default, keys a row by its
    /// index under the table's key.
    fn key(&self, index: usize) -> Option<Key> {
        let _ = index;
        None
    }
}

impl<S: AsRef<str>, const COLS: usize, const ROWS: usize> TableRows for [[S; COLS]; ROWS] {
    fn len(&self) -> usize {
        ROWS
    }

    fn cell(&self, row: usize, column: usize) -> Cow<'_, str> {
        self.get(row)
            .and_then(|cells| cells.get(column))
            .map_or(Cow::Borrowed(""), |cell| Cow::Borrowed(cell.as_ref()))
    }
}

impl<S: AsRef<str>, const COLS: usize> TableRows for Vec<[S; COLS]> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn cell(&self, row: usize, column: usize) -> Cow<'_, str> {
        self.get(row)
            .and_then(|cells| cells.get(column))
            .map_or(Cow::Borrowed(""), |cell| Cow::Borrowed(cell.as_ref()))
    }
}

impl<S: AsRef<str>> TableRows for Vec<Vec<S>> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn cell(&self, row: usize, column: usize) -> Cow<'_, str> {
        self.get(row)
            .and_then(|cells| cells.get(column))
            .map_or(Cow::Borrowed(""), |cell| Cow::Borrowed(cell.as_ref()))
    }
}

impl<M> fmt::Debug for Table<'_, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Table")
            .field("key", &self.key)
            .field("columns", &self.columns)
            .field("rows", &self.rows.len())
            .field("selected", &self.selected)
            .field("shown", &self.shown)
            .field("label", &self.label)
            .field("on_select", &self.on_select)
            .field("on_sort", &self.on_sort)
            .field("on_resize", &self.on_resize)
            .finish()
    }
}

impl<M> Table<'_, M> {
    /// The body rows a table scrolled to `first` shows: as many as it shows at once and the next,
    /// which may show in part, or empty when there are no columns or `shown` is 0.
    pub(crate) fn shown_rows(&self, first: usize) -> core::ops::Range<usize> {
        if self.columns.is_empty() || self.shown == 0 {
            return 0..0;
        }
        let len = self.rows.len();
        let start = first.min(len);
        let end = start.saturating_add(self.shown).saturating_add(1).min(len);
        start..end
    }

    /// The key of body row `index`: the one [`TableRows::key`] gives, or one derived from the
    /// table's key.
    #[must_use]
    pub fn row_key(&self, index: usize) -> Key {
        self.rows
            .key(index)
            .unwrap_or_else(|| self.key.child(index as u64))
    }

    /// The key of column heading `column`, used for keyboard focus and its semantic node.
    #[must_use]
    pub const fn header_key(&self, column: usize) -> Key {
        self.key.child(u64::MAX - 1).child(column as u64)
    }

    /// The semantic id of the header row node.
    pub(crate) const fn header_row_key(&self) -> Key {
        self.key.child(u64::MAX - 2)
    }

    /// Whether column `column` can be sorted.
    pub(crate) fn column_sortable(&self, column: usize) -> bool {
        self.on_sort.is_some() && self.columns.get(column).is_some_and(|col| col.sortable)
    }

    /// Whether column `column`'s right edge can be dragged to resize it.
    pub(crate) fn column_resizable(&self, column: usize) -> bool {
        self.on_resize.is_some() && self.columns.get(column).is_some_and(|col| col.resizable)
    }

    /// Whether any column heading can be sorted.
    pub(crate) fn has_sortable_columns(&self) -> bool {
        self.on_sort.is_some() && self.columns.iter().any(|col| col.sortable)
    }

    /// Whether any column can be resized.
    pub(crate) fn has_resizable_columns(&self) -> bool {
        self.on_resize.is_some() && self.columns.iter().any(|col| col.resizable)
    }

    /// Whether the table body itself takes keyboard focus for row navigation.
    pub(crate) fn body_takes_focus(&self) -> bool {
        !self.columns.is_empty()
            && self.shown > 0
            && self.on_select.is_some()
            && !self.rows.is_empty()
    }
}

/// A menu of actions drawn as the panel's popover on surface step 2, opened either from a button
/// or from a secondary click on a wrapped child widget.
#[derive(Debug)]
pub struct Menu<'a, M> {
    /// The menu's key.
    pub key: Key,
    /// What a screen reader calls the menu.
    pub label: Cow<'a, str>,
    /// What opens the menu and renders in the widget tree.
    pub trigger: MenuTrigger<'a, M>,
    /// The entries shown when the menu is open.
    pub items: Vec<MenuItem<'a, M>>,
}

/// How a [`Menu`] renders in the tree and opens its popover.
#[derive(Debug)]
pub enum MenuTrigger<'a, M> {
    /// A button that opens the menu anchored to it on a primary press, Enter or Space.
    Button {
        /// The button's label.
        label: Cow<'a, str>,
        /// How much the button stands out.
        kind: ButtonKind,
    },
    /// Wraps a child widget so a secondary click inside it opens the menu at the pointer.
    Context(Box<Widget<'a, M>>),
}

/// One entry in a [`Menu`].
#[derive(Debug)]
pub enum MenuItem<'a, M> {
    /// An action the user can pick.
    Action(MenuAction<'a, M>),
    /// A horizontal divider separating groups of actions.
    Separator,
}

/// One actionable entry in a [`Menu`].
#[derive(Debug)]
pub struct MenuAction<'a, M> {
    /// The item's label.
    pub label: Cow<'a, str>,
    /// Optional shortcut hint drawn muted on the right, or empty for none.
    pub shortcut: Cow<'a, str>,
    /// The message sent when picked, or `None` to disable the item.
    pub on_select: Option<M>,
}

impl<'a, M> MenuItem<'a, M> {
    /// An enabled action with `label` that sends `on_select`.
    #[must_use]
    pub fn action(label: impl Into<Cow<'a, str>>, on_select: M) -> Self {
        Self::Action(MenuAction {
            label: label.into(),
            shortcut: Cow::Borrowed(""),
            on_select: Some(on_select),
        })
    }

    /// An enabled action with `label` and right-aligned `shortcut` that sends `on_select`.
    #[must_use]
    pub fn with_shortcut(
        label: impl Into<Cow<'a, str>>,
        shortcut: impl Into<Cow<'a, str>>,
        on_select: M,
    ) -> Self {
        Self::Action(MenuAction {
            label: label.into(),
            shortcut: shortcut.into(),
            on_select: Some(on_select),
        })
    }

    /// A disabled action with `label`.
    #[must_use]
    pub fn disabled(label: impl Into<Cow<'a, str>>) -> Self {
        Self::Action(MenuAction {
            label: label.into(),
            shortcut: Cow::Borrowed(""),
            on_select: None,
        })
    }

    /// A horizontal separator between groups of items.
    #[must_use]
    pub const fn separator() -> Self {
        Self::Separator
    }

    /// Whether the entry is an enabled action that can be highlighted and activated.
    pub(crate) const fn is_enabled(&self) -> bool {
        matches!(
            self,
            Self::Action(MenuAction {
                on_select: Some(_),
                ..
            })
        )
    }
}

impl<M> Menu<'_, M> {
    /// The index of the first enabled item, if any.
    pub(crate) fn first_enabled(&self) -> Option<usize> {
        self.items.iter().position(MenuItem::is_enabled)
    }

    /// The index of the last enabled item, if any.
    pub(crate) fn last_enabled(&self) -> Option<usize> {
        self.items.iter().rposition(MenuItem::is_enabled)
    }

    /// The next enabled item after `from`, stopping at the last enabled item.
    pub(crate) fn next_enabled(&self, from: Option<usize>) -> Option<usize> {
        let Some(index) = from else {
            return self.first_enabled();
        };
        let start = index.saturating_add(1);
        self.items
            .get(start..)
            .and_then(|rest| rest.iter().position(MenuItem::is_enabled))
            .map(|offset| start + offset)
            .or(from)
    }

    /// The previous enabled item before `from`, stopping at the first enabled item.
    pub(crate) fn prev_enabled(&self, from: Option<usize>) -> Option<usize> {
        let Some(index) = from else {
            return self.last_enabled();
        };
        self.items
            .get(..index.min(self.items.len()))
            .and_then(|head| head.iter().rposition(MenuItem::is_enabled))
            .or(from)
    }
}

/// An area at most a given height whose content scrolls with the wheel or a touch drag, and
/// scrolls on its own to show the widget that gets focus. Content shorter than that height gets
/// an area only as tall as it is.
#[derive(Debug)]
pub struct Scroll<'a, M> {
    /// The area's key.
    pub key: Key,
    /// Its greatest height, in pixels.
    pub height: f32,
    /// What it holds.
    pub child: Box<Widget<'a, M>>,
}

/// Widgets one after another, in a row or a column.
///
/// A row gives each widget the width it asks for and shares the width left over between its
/// text fields, lists, scroll areas and [`Widget::Fill`]s, and centres them vertically. A row
/// too narrow for its widgets takes the width it lacks from its texts and checkboxes, the
/// widest first, so their text wraps; what still doesn't fit overflows. A column gives each
/// widget its whole width.
#[derive(Debug)]
pub struct Stack<'a, M> {
    /// A row or a column.
    pub axis: Axis,
    /// The space between widgets.
    pub gap: Gap,
    /// The space around them.
    pub padding: Gap,
    /// The widgets, in order.
    pub children: Vec<Widget<'a, M>>,
}

/// Which way a [`Stack`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Left to right.
    Row,
    /// Top to bottom.
    Column,
}

/// Widgets in columns, filled row by row: a settings form puts a label and a control in each
/// row of two columns.
///
/// A grid too narrow for its columns first takes back what a set width gave a column beyond its
/// controls. Then it narrows the columns that hold only texts and checkboxes, the widest
/// first, so a long label wraps. Each row is as tall as its
/// tallest widget, or as [`rows`](Self::rows) asks, and its widgets are centred in it.
#[derive(Debug)]
pub struct Grid<'a, M> {
    /// How many columns, at least 1.
    pub columns: usize,
    /// How wide each column is, from the left. A column past the end is [`Track::Fit`]. To
    /// line up grids one above the other, give them the same [`Track::Length`] and [`Track::Ems`]
    /// columns.
    pub widths: Vec<Track>,
    /// How tall the rows are at least.
    pub rows: RowHeight,
    /// The space between rows and between columns.
    pub gap: Gap,
    /// The widgets, row by row.
    pub children: Vec<Widget<'a, M>>,
}

/// How wide a column of a [`Grid`] is.
///
/// A column is never narrower than a widget in it whose text doesn't wrap, so a wide control in
/// a column of a set width shows whole.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Track {
    /// As wide as its widest widget.
    #[default]
    Fit,
    /// A length of the theme.
    Length(LengthToken),
    /// This many times `size.text-md`, to the nearest pixel, so the column grows with its text.
    Ems(f32),
    /// As wide as its widest widget, plus an equal share of the width the grid has left. If no
    /// column is `Fill`, the last takes all of it.
    Fill,
}

/// How tall the rows of a [`Grid`] are at least.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowHeight {
    /// As tall as their tallest widget.
    #[default]
    Fit,
    /// As tall as a control with this space above and below it, so a row of a switch is as tall
    /// as one of a text field. A row of only texts, such as a note under a field, is as tall as
    /// they are.
    Control(Gap),
}

/// A space from the theme: `space.small`, `space.medium` or `space.large`, or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// No space.
    None,
    /// `space.small`.
    Small,
    /// `space.medium`.
    Medium,
    /// `space.large`.
    Large,
}

impl<'a, M> Widget<'a, M> {
    /// Body text.
    #[must_use]
    pub fn text(content: impl Into<Cow<'a, str>>) -> Self {
        Self::styled(content, TextStyle::Body)
    }

    /// Text in `style`.
    #[must_use]
    pub fn styled(content: impl Into<Cow<'a, str>>, style: TextStyle) -> Self {
        Self::Text(Text {
            content: content.into(),
            style,
        })
    }

    /// `icon` in `style`'s colour.
    #[must_use]
    pub const fn icon(icon: Icon, style: TextStyle) -> Self {
        Self::Icon(Picture { icon, style })
    }

    #[cfg(feature = "row-parts")]
    /// A hint that pressing `keys` does `label`, such as `Widget::key_hint(["Esc"], "Close")`.
    #[must_use]
    pub fn key_hint<K: Into<Cow<'a, str>>>(
        keys: impl IntoIterator<Item = K>,
        label: impl Into<Cow<'a, str>>,
    ) -> Self {
        Self::KeyHint(KeyHint {
            keys: keys.into_iter().map(Into::into).collect(),
            label: label.into(),
        })
    }

    /// A secondary button that sends `on_press`.
    #[must_use]
    pub fn button(key: Key, label: impl Into<Cow<'a, str>>, on_press: M) -> Self {
        Self::Button(Button {
            key,
            label: label.into(),
            icon: ButtonIcon::None,
            kind: ButtonKind::Secondary,
            on_press: Some(on_press),
        })
    }

    /// A quiet square button showing `icon`, named `label` for screen readers, that sends
    /// `on_press`: a toolbar's or a rail's button.
    #[must_use]
    pub fn icon_button(key: Key, icon: Icon, label: impl Into<Cow<'a, str>>, on_press: M) -> Self {
        Self::Button(Button {
            key,
            label: label.into(),
            icon: ButtonIcon::Only(icon),
            kind: ButtonKind::Quiet,
            on_press: Some(on_press),
        })
    }

    /// A checkbox that sends `on_toggle(new state)`.
    #[must_use]
    pub fn checkbox(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        checked: bool,
        on_toggle: impl Fn(bool) -> M + 'a,
    ) -> Self {
        Self::Checkbox(Checkbox {
            key,
            label: label.into(),
            checked,
            look: CheckLook::Box,
            on_toggle: Some(Handler::new(on_toggle)),
        })
    }

    /// A text field that sends `on_change(new text)` for each edit.
    #[must_use]
    pub fn text_field(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        text: impl Into<Cow<'a, str>>,
        on_change: impl Fn(String) -> M + 'a,
    ) -> Self {
        Self::TextField(TextField {
            key,
            text: text.into(),
            label: label.into(),
            placeholder: Cow::Borrowed(""),
            look: FieldLook::Box,
            on_change: Some(Handler::new(on_change)),
            on_submit: None,
        })
    }

    /// A segmented control that sends `on_select(index)`.
    #[must_use]
    pub fn segmented(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        options: Vec<Cow<'a, str>>,
        selected: usize,
        on_select: impl Fn(usize) -> M + 'a,
    ) -> Self {
        Self::Segmented(Choices {
            key,
            options,
            selected,
            sends_shown: false,
            label: label.into(),
            on_select: Some(Handler::new(on_select)),
        })
    }

    /// A dropdown that sends `on_select(index)`.
    #[must_use]
    pub fn dropdown(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        options: Vec<Cow<'a, str>>,
        selected: usize,
        on_select: impl Fn(usize) -> M + 'a,
    ) -> Self {
        Self::Dropdown(Choices {
            key,
            options,
            selected,
            sends_shown: false,
            label: label.into(),
            on_select: Some(Handler::new(on_select)),
        })
    }

    /// A number field from `min` to `max` in steps of `step`, with no unit, that sends
    /// `on_change(new value)`.
    #[must_use]
    pub fn number_field(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        value: f64,
        (min, max, step): (f64, f64, f64),
        on_change: impl Fn(f64) -> M + 'a,
    ) -> Self {
        Self::NumberField(NumberField {
            key,
            value,
            sends_shown: false,
            min,
            max,
            step,
            unit: Cow::Borrowed(""),
            label: label.into(),
            on_change: Some(Handler::new(on_change)),
        })
    }

    /// A list of `rows` showing eight at once, that sends `on_select(index)`.
    #[must_use]
    pub fn list(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        rows: &'a dyn Rows,
        selected: Option<usize>,
        on_select: impl Fn(usize) -> M + 'a,
    ) -> Self {
        Self::List(List {
            key,
            rows,
            selected,
            shown: 8,
            label: label.into(),
            on_select: Some(Handler::new(on_select)),
        })
    }

    /// A table of `columns` and `rows` showing eight body rows at once, that sends
    /// `on_select(index)` when a row is chosen.
    #[must_use]
    pub fn table(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        columns: Vec<Column<'a>>,
        rows: &'a dyn TableRows,
        on_select: impl Fn(usize) -> M + 'a,
    ) -> Self {
        Self::Table(Table {
            key,
            columns,
            rows,
            selected: None,
            shown: 8,
            label: label.into(),
            on_select: Some(Handler::new(on_select)),
            on_sort: None,
            on_resize: None,
        })
    }

    /// A secondary button that opens `items` as a menu popover.
    #[must_use]
    pub fn menu_button(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        items: Vec<MenuItem<'a, M>>,
    ) -> Self {
        let label = label.into();
        Self::Menu(Menu {
            key,
            label: label.clone(),
            trigger: MenuTrigger::Button {
                label,
                kind: ButtonKind::Secondary,
            },
            items,
        })
    }

    /// Wraps `child` so a secondary click inside it opens `items` as a menu popover.
    #[must_use]
    pub fn context_menu(
        key: Key,
        label: impl Into<Cow<'a, str>>,
        child: Self,
        items: Vec<MenuItem<'a, M>>,
    ) -> Self {
        Self::Menu(Menu {
            key,
            label: label.into(),
            trigger: MenuTrigger::Context(Box::new(child)),
            items,
        })
    }

    /// A swatch of `paint`, named `label`, that sends `on_press`.
    #[must_use]
    pub fn swatch(key: Key, label: impl Into<Cow<'a, str>>, paint: Paint, on_press: M) -> Self {
        Self::Swatch(Swatch {
            key,
            paint,
            label: label.into(),
            on_press: Some(on_press),
        })
    }

    /// An area `height` pixels tall whose `child` scrolls.
    #[must_use]
    pub fn scroll(key: Key, height: f32, child: Self) -> Self {
        Self::Scroll(Scroll {
            key,
            height,
            child: Box::new(child),
        })
    }

    /// Widgets in `columns` columns, row by row, `space.medium` apart.
    #[must_use]
    pub fn grid(columns: usize, children: Vec<Self>) -> Self {
        Self::Grid(Grid {
            columns,
            widths: Vec::new(),
            rows: RowHeight::Fit,
            gap: Gap::Medium,
            children,
        })
    }

    /// Widgets in a row, `space.medium` apart.
    #[must_use]
    pub fn row(children: Vec<Self>) -> Self {
        Self::stack(Axis::Row, children)
    }

    /// Widgets in a column, `space.medium` apart.
    #[must_use]
    pub fn column(children: Vec<Self>) -> Self {
        Self::stack(Axis::Column, children)
    }

    fn stack(axis: Axis, children: Vec<Self>) -> Self {
        Self::Stack(Stack {
            axis,
            gap: Gap::Medium,
            padding: Gap::None,
            children,
        })
    }

    /// The key of the widget, if it has one: a container, text, an icon, a key hint, a fill and a
    /// divider have none.
    #[must_use]
    pub fn key(&self) -> Option<Key> {
        match self {
            #[cfg(feature = "button-shortcuts")]
            Self::ButtonWithShortcut(button, _) => Some(button.key),
            Self::Button(Button { key, .. })
            | Self::Checkbox(Checkbox { key, .. })
            | Self::TextField(TextField { key, .. })
            | Self::NumberField(NumberField { key, .. })
            | Self::Segmented(Choices { key, .. })
            | Self::Dropdown(Choices { key, .. })
            | Self::Swatch(Swatch { key, .. })
            | Self::List(List { key, .. })
            | Self::Table(Table { key, .. })
            | Self::Menu(Menu { key, .. })
            | Self::Scroll(Scroll { key, .. }) => Some(*key),
            #[cfg(feature = "decorations")]
            Self::SwatchField(field) => Some(field.key),
            #[cfg(feature = "decorations")]
            Self::Dot(dot) => Some(dot.key),
            #[cfg(feature = "decorations")]
            Self::SwatchTile(tile) => Some(tile.key),
            Self::Text(_)
            | Self::Icon(_)
            | Self::Stack(_)
            | Self::Grid(_)
            | Self::Fill
            | Self::Divider => None,
            #[cfg(feature = "row-parts")]
            Self::KeyHint(_) => None,
        }
    }

    /// Whether Tab stops at the widget: it takes input and isn't disabled.
    #[must_use]
    pub fn takes_focus(&self) -> bool {
        match self {
            Self::Button(button) => button.on_press.is_some(),
            #[cfg(feature = "button-shortcuts")]
            Self::ButtonWithShortcut(button, _) => button.on_press.is_some(),
            Self::Checkbox(checkbox) => checkbox.on_toggle.is_some(),
            Self::TextField(field) => field.on_change.is_some(),
            Self::NumberField(field) => field.on_change.is_some(),
            Self::Segmented(choices) | Self::Dropdown(choices) => choices.on_select.is_some(),
            Self::Swatch(swatch) => swatch.on_press.is_some(),
            #[cfg(feature = "decorations")]
            Self::SwatchField(field) => field.on_press.is_some(),
            #[cfg(feature = "decorations")]
            Self::Dot(dot) => dot.on_press.is_some(),
            #[cfg(feature = "decorations")]
            Self::SwatchTile(_) => true,
            Self::List(list) => list.on_select.is_some() && !list.rows.is_empty(),
            Self::Table(table) => table.body_takes_focus() || table.has_sortable_columns(),
            Self::Menu(menu) => match &menu.trigger {
                MenuTrigger::Button { .. } => !menu.items.is_empty(),
                MenuTrigger::Context(_) => false,
            },
            Self::Text(_)
            | Self::Icon(_)
            | Self::Scroll(_)
            | Self::Stack(_)
            | Self::Grid(_)
            | Self::Fill
            | Self::Divider => false,
            #[cfg(feature = "row-parts")]
            Self::KeyHint(_) => false,
        }
    }
}
