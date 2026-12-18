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

use crate::Key;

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
    /// A button.
    Button(Button<'a, M>),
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
    /// A list of rows, one of which may be selected.
    List(List<'a, M>),
    /// An area of a fixed height whose content scrolls.
    Scroll(Scroll<'a, M>),
    /// Widgets in a row or a column.
    Stack(Stack<'a, M>),
    /// Widgets in a grid, row by row.
    Grid(Grid<'a, M>),
    /// Space that takes the width a row has left, pushing what follows it to the right.
    Fill,
    /// A line between parts of a panel.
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

/// How a [`Text`] looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    /// Body text, in `color.text`.
    Body,
    /// Secondary text, in `color.text-muted`.
    Muted,
    /// A section's heading, larger and in `weight.strong`, with the theme's heading rule under it.
    Heading,
    /// Text the user should stop and read, such as a value a form refused, in
    /// `color.down-text`.
    Warning,
}

/// A button.
#[derive(Debug)]
pub struct Button<'a, M> {
    /// The button's key.
    pub key: Key,
    /// Its label.
    pub label: Cow<'a, str>,
    /// How much it stands out.
    pub kind: ButtonKind,
    /// The message a click or Space sends, or `None` to disable the button.
    pub on_press: Option<M>,
}

/// How much a [`Button`] stands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// The main action of a view, filled with `color.accent`. A view has at most one.
    Primary,
    /// Any other action, outlined with `color.border`.
    Secondary,
    /// An action that shouldn't draw the eye, with no outline until the pointer is over it.
    Quiet,
    /// An action that destroys something, such as overwriting a file: outlined with
    /// `color.down` and labelled in `color.down-text` rather than solid-filled, so it doesn't
    /// look like the main action.
    Destructive,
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
    /// Makes the message for an edit from the new text, or `None` to disable the field.
    pub on_change: Option<Handler<'a, String, M>>,
    /// The message Enter sends, if any.
    pub on_submit: Option<M>,
}

/// A number field: a text field for the number, a button on each side to step it, and its
/// unit after it.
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

/// An area of a fixed height whose content scrolls with the wheel or a touch drag, and scrolls
/// on its own to show the widget that gets focus.
#[derive(Debug)]
pub struct Scroll<'a, M> {
    /// The area's key.
    pub key: Key,
    /// Its height, in pixels.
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
/// Each column is as wide as its widest widget, and the last takes the width left over. A grid
/// too narrow for its columns takes the width it lacks from the columns that hold only texts
/// and checkboxes, the widest first, so a long label wraps. Each row is as tall as its tallest
/// widget, and the rest are centred in it.
#[derive(Debug)]
pub struct Grid<'a, M> {
    /// How many columns, at least 1.
    pub columns: usize,
    /// The space between rows and between columns.
    pub gap: Gap,
    /// The widgets, row by row.
    pub children: Vec<Widget<'a, M>>,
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

    /// A secondary button that sends `on_press`.
    #[must_use]
    pub fn button(key: Key, label: impl Into<Cow<'a, str>>, on_press: M) -> Self {
        Self::Button(Button {
            key,
            label: label.into(),
            kind: ButtonKind::Secondary,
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

    /// The key of the widget, if it has one: a container, text, a fill and a divider have none.
    #[must_use]
    pub fn key(&self) -> Option<Key> {
        match self {
            Self::Button(Button { key, .. })
            | Self::Checkbox(Checkbox { key, .. })
            | Self::TextField(TextField { key, .. })
            | Self::NumberField(NumberField { key, .. })
            | Self::Segmented(Choices { key, .. })
            | Self::Dropdown(Choices { key, .. })
            | Self::Swatch(Swatch { key, .. })
            | Self::List(List { key, .. })
            | Self::Scroll(Scroll { key, .. }) => Some(*key),
            Self::Text(_) | Self::Stack(_) | Self::Grid(_) | Self::Fill | Self::Divider => None,
        }
    }

    /// Whether Tab stops at the widget: it takes input and isn't disabled.
    #[must_use]
    pub fn takes_focus(&self) -> bool {
        match self {
            Self::Button(button) => button.on_press.is_some(),
            Self::Checkbox(checkbox) => checkbox.on_toggle.is_some(),
            Self::TextField(field) => field.on_change.is_some(),
            Self::NumberField(field) => field.on_change.is_some(),
            Self::Segmented(choices) | Self::Dropdown(choices) => choices.on_select.is_some(),
            Self::Swatch(swatch) => swatch.on_press.is_some(),
            Self::List(list) => list.on_select.is_some() && !list.rows.is_empty(),
            Self::Text(_)
            | Self::Scroll(_)
            | Self::Stack(_)
            | Self::Grid(_)
            | Self::Fill
            | Self::Divider => false,
        }
    }
}
