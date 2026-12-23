//! The colour picker that opens beside a colour, in a settings form or anywhere in an app: the
//! setting's default, the theme's series colours and a field for a hex value.

use achart_abi::panel::{Cursor, TextArea};
use achart_draw::input::{Input, Key as KeyName, KeyState, Modifiers, NamedKey, TextEvent};
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, Lengths, Theme};
use achart_draw::{Color, Command, Paint};
use achart_ui::{
    Axis, Card, CardClosed, CardPlace, FieldLook, Gap, Grid, Handler, Key, Response, RowHeight,
    SwatchTile, TextField, TextStyle, Widget,
};

use super::{colour_label, hex, panel_cursor, stack};

const HEX: Key = Key::named("settings.picker.hex");

/// The theme's colours the picker offers, in one row.
const SERIES: [ColorToken; 8] = [
    ColorToken::Series1,
    ColorToken::Series2,
    ColorToken::Series3,
    ColorToken::Series4,
    ColorToken::Series5,
    ColorToken::Series6,
    ColorToken::Series7,
    ColorToken::Series8,
];

/// A colour picker, open beside what the user pressed.
///
/// A settings form opens its own. An app uses this for a colour it shows elsewhere, such as in the
/// results of a search.
///
/// The picker offers the setting's default, the theme's eight series colours and a field for a hex
/// value, whose `#` may be left out. The arrows move through the colours, Tab goes to the hex field
/// and back, and Enter picks. Escape closes the picker. So does a press outside, which picks a hex
/// value the user typed.
///
/// The app keeps the picker while it is open and gives it every event. When it opens one, it
/// cancels a press or a touch that its own widgets still wait to end, since the picker takes the
/// release. While it is open, the app draws those widgets without focus. It drops the picker when
/// the setting goes from the screen or the layer it edits changes.
///
/// ```
/// use achart_desktop::{CardPlace, ColourPicker, PickerColours};
/// use achart_draw::input::Input;
/// use achart_draw::text::Measure;
/// use achart_draw::theme::Theme;
/// use achart_draw::{Command, Rect};
/// use achart_ui::Ui;
///
/// struct SearchPage {
///     ui: Ui,
///     picker: Option<ColourPicker>,
/// }
///
/// impl SearchPage {
///     /// The user pressed the colour of a result.
///     fn open(&mut self, colours: PickerColours<'_>) {
///         self.ui.cancel_press();
///         self.picker = Some(ColourPicker::new(colours));
///     }
///
///     /// Draws the picker after the page, whose widgets have focus only without one. `button` is
///     /// where the colour is in the window. The input method's window goes to the picker's
///     /// `text_area`.
///     fn draw_picker(
///         &mut self,
///         colours: PickerColours<'_>,
///         (button, window): (Rect, Rect),
///         (theme, measure): (&Theme, &dyn Measure),
///     ) -> Vec<Command> {
///         let place = CardPlace { anchor: button, room: window };
///         let frame = self.picker.as_mut().map(|picker| picker.view(colours, theme, place, measure));
///         frame.map_or_else(Vec::new, |frame| frame.commands)
///     }
///
///     /// The colour to set, if `input` picked one.
///     fn input(
///         &mut self,
///         colours: PickerColours<'_>,
///         input: &Input,
///         (theme, measure): (&Theme, &dyn Measure),
///     ) -> Option<String> {
///         let did = self.picker.as_mut()?.input(colours, input, theme, measure);
///         if did.closed {
///             self.picker = None;
///         }
///         did.picked
///     }
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct ColourPicker {
    card: Card,
    /// The widget that the pointer or the focus moved to last. The heading names it if it is a
    /// colour, so that it names what Enter picks after an arrow, wherever the pointer rests.
    last: Option<Key>,
    /// What the user typed in the hex field, if anything.
    typed: Option<String>,
    /// Whether they tried to use it and it isn't a colour.
    refused: bool,
}

/// What a [`ColourPicker`] picks a colour for. The colours are as settings hold them, such as
/// `{color.series-2}` or `#2962FF`. Give it the setting's current ones at every call, since the
/// setting may change while the picker is open, such as by an undo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickerColours<'a> {
    /// The colour now, which has a tick.
    pub value: &'a str,
    /// The setting's default.
    pub default: &'a str,
    /// Whether the layer being edited holds `value` itself, so that picking it again changes
    /// nothing. Otherwise picking it sets it there.
    pub held: bool,
}

/// What a [`ColourPicker`] draws.
#[derive(Clone, Debug, PartialEq)]
pub struct PickerFrame {
    /// The picker, in the window's pixels, to draw over everything else.
    pub commands: Vec<Command>,
    /// The hex field and its caret while it has focus, in the window's pixels.
    pub text_area: Option<TextArea>,
}

/// What an event did to a [`ColourPicker`], which uses every event.
#[derive(Clone, Debug, PartialEq)]
pub struct PickerResponse {
    /// The colour to set, as a setting holds it. `None` when there is nothing to change, even if
    /// the user picked the colour that the layer already holds.
    pub picked: Option<String>,
    /// Whether the picker closes, with or without a colour to set. The app then drops it.
    pub closed: bool,
    /// Whether the picker needs drawing again.
    pub redraw: bool,
    /// The pointer's cursor.
    pub cursor: Cursor,
}

#[derive(Clone, Debug, PartialEq)]
enum Message {
    Pick(String),
    Type(String),
    Submit,
}

impl PickerColours<'_> {
    /// The colours on offer: the default if it isn't one of the theme's series colours, then
    /// those.
    fn offered(self) -> Vec<String> {
        let mut offered: Vec<String> = SERIES
            .iter()
            .map(|token| format!("{{{}}}", token.name()))
            .collect();
        if !offered.iter().any(|colour| is_same(colour, self.default)) {
            offered.insert(0, self.default.to_owned());
        }
        offered
    }

    /// The tile that gets the focus: of the colour in use, or the first if that isn't on offer.
    fn first_tile(self) -> Option<Key> {
        let offered = self.offered();
        let mut in_use = offered.iter().filter(|colour| is_same(colour, self.value));
        in_use.next().or(offered.first()).map(|colour| tile(colour))
    }

    /// The colour in use as `theme` shows it, or `None` if the value isn't a colour.
    fn in_use(self, theme: &Theme) -> Option<Color> {
        Some(theme.paint(Paint::from_setting(self.value)?, 0))
    }
}

/// Whether two settings hold the same colour: the same token, or the same digits in either case.
fn is_same(one: &str, other: &str) -> bool {
    let paint = Paint::from_setting(one);
    one == other || (paint.is_some() && paint == Paint::from_setting(other))
}

/// The key of the tile of `colour`. It follows the colour, not its place, so that a default that
/// changes while the picker is open doesn't move the focus to another colour.
fn tile(colour: &str) -> Key {
    Key::named(colour).child(0)
}

impl ColourPicker {
    /// A picker of `colours`, with focus on the colour in use, or on the first on offer if that
    /// isn't among them.
    #[must_use]
    pub fn new(colours: PickerColours<'_>) -> Self {
        let mut card = Card::new();
        let focus = colours.first_tile();
        card.ui_mut().set_focus(focus);
        Self {
            card,
            last: focus,
            typed: None,
            refused: false,
        }
    }

    /// The picker below `place`'s anchor, or above it when it doesn't fit below, and inside its
    /// room. `measure` measures its text, as [`Host::measurer`](crate::Host::measurer) does.
    pub fn view(
        &mut self,
        colours: PickerColours<'_>,
        theme: &Theme,
        place: CardPlace,
        measure: &dyn Measure,
    ) -> PickerFrame {
        let tree = self.tree(colours, theme);
        let lengths = Lengths::from_theme(theme);
        let card = self.card.view(&tree, place, &lengths, measure);
        PickerFrame {
            commands: card.commands,
            text_area: card.text_area.map(|area| TextArea {
                field: area.field,
                caret: area.caret,
            }),
        }
    }

    /// Applies `input`, in the window's pixels, to the picker as [`view`](Self::view) last drew it.
    pub fn input(
        &mut self,
        colours: PickerColours<'_>,
        input: &Input,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> PickerResponse {
        if let Some(to) = self.moved_to(input, colours) {
            self.card.ui_mut().set_focus(Some(to));
            self.last = Some(to);
            return PickerResponse {
                picked: None,
                closed: false,
                redraw: true,
                cursor: Cursor::Arrow,
            };
        }
        self.leave_colours(input, colours);
        let tree = self.tree(colours, theme);
        let lengths = Lengths::from_theme(theme);
        let (hovered, focus) = (self.card.ui().hovered(), self.card.ui().focus());
        let card = self.card.input(&tree, input, &lengths, measure);
        let ui = self.card.ui();
        if ui.focus() != focus {
            self.last = ui.focus();
        } else if ui.hovered() != hovered {
            self.last = ui.hovered().or(focus);
        }
        let mut did = self.apply(card.response, colours, theme);
        if let Some(closed) = card.closed {
            // As in the form's own fields, a press elsewhere uses what was typed if it fits, and
            // Escape drops it.
            if closed == CardClosed::Outside {
                did.picked = self.typed_colour(colours, theme);
            }
            did.closed = true;
        }
        did
    }

    /// Applies text that the input method composed or committed to the hex field (ADR 0009).
    pub fn text(
        &mut self,
        colours: PickerColours<'_>,
        event: &TextEvent,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> PickerResponse {
        let tree = self.tree(colours, theme);
        let lengths = Lengths::from_theme(theme);
        let response = self.card.text(&tree, event, &lengths, measure);
        self.apply(response, colours, theme)
    }

    fn apply(
        &mut self,
        response: Response<Message>,
        colours: PickerColours<'_>,
        theme: &Theme,
    ) -> PickerResponse {
        let mut did = PickerResponse {
            picked: None,
            closed: false,
            redraw: response.redraw,
            cursor: panel_cursor(response.cursor),
        };
        for message in response.messages {
            match message {
                Message::Pick(colour) => {
                    let is_held = colours.held && is_same(&colour, colours.value);
                    did.picked = (!is_held).then_some(colour);
                    did.closed = true;
                }
                Message::Type(text) => {
                    self.typed = Some(text);
                    self.refused = false;
                }
                Message::Submit => {
                    let is_colour = self
                        .typed
                        .as_deref()
                        .is_none_or(|text| read(text).is_some());
                    did.picked = self
                        .typed_colour(colours, theme)
                        .or_else(|| self.confirmed_colour(colours));
                    did.closed = is_colour;
                    self.refused = !is_colour;
                }
            }
        }
        did
    }

    /// The typed colour in the form a setting holds, or `None` if it isn't a colour or is the one
    /// in use. An edit that the user took back leaves a theme's colour as it is.
    fn typed_colour(&self, colours: PickerColours<'_>, theme: &Theme) -> Option<String> {
        let typed = read(self.typed.as_deref()?)?;
        (Color::parse(&typed) != colours.in_use(theme)).then_some(typed)
    }

    /// The field's colour if the user typed it again and pressed Enter, and the layer the form
    /// edits doesn't hold it: they want it there, as when they pick it. A theme's colour stays one.
    fn confirmed_colour(&self, colours: PickerColours<'_>) -> Option<String> {
        read(self.typed.as_deref()?)?;
        (!colours.held).then(|| colours.value.to_owned())
    }

    /// Before Tab leaves the colours, puts the focus on the one at that end, since they are one
    /// stop. The card then moves it on to the hex field, whose text it selects.
    fn leave_colours(&mut self, input: &Input, colours: PickerColours<'_>) {
        let offered = colours.offered();
        if self.focused(&offered).is_some()
            && let Some((NamedKey::Tab, modifiers)) = plain_key(input)
        {
            let end = if modifiers.shift {
                offered.first()
            } else {
                offered.last()
            };
            self.card.ui_mut().set_focus(end.map(|colour| tile(colour)));
        }
    }

    /// Which of the colours on offer has the focus.
    fn focused(&self, offered: &[String]) -> Option<usize> {
        let focus = self.card.ui().focus();
        offered
            .iter()
            .position(|colour| focus == Some(tile(colour)))
    }

    /// The colour that `input` moves the focus to: the arrows move through the colours, and Tab
    /// goes from the hex field to the one in use.
    fn moved_to(&self, input: &Input, colours: PickerColours<'_>) -> Option<Key> {
        let (named, _) = plain_key(input)?;
        let offered = colours.offered();
        let Some(at) = self.focused(&offered) else {
            let leaves = named == NamedKey::Tab && !self.card.ui().is_composing();
            return colours.first_tile().filter(|_| leaves);
        };
        let last = offered.len().saturating_sub(1);
        // A default that isn't a series colour has a row of its own above them.
        let first_series = offered.len().saturating_sub(SERIES.len());
        let to = if named == NamedKey::ArrowRight {
            (at + 1).min(last)
        } else if named == NamedKey::ArrowLeft {
            at.saturating_sub(1)
        } else if named == NamedKey::ArrowDown {
            at.max(first_series)
        } else if named == NamedKey::ArrowUp {
            if first_series > 0 { 0 } else { at }
        } else {
            return None;
        };
        offered.get(to).map(|colour| tile(colour))
    }

    fn tree(&self, colours: PickerColours<'_>, theme: &Theme) -> Widget<'static, Message> {
        let offered = colours.offered();
        let has_default = offered.len() > SERIES.len();
        let mut tiles = offered.iter().enumerate().map(|(index, colour)| {
            let paint = Paint::from_setting(colour).unwrap_or(ColorToken::TextFaint.into());
            let is_used = is_same(colour, colours.value);
            Widget::SwatchTile(SwatchTile {
                key: tile(colour),
                paint,
                name: colour_label(colour).into(),
                shows_name: has_default && index == 0,
                tick: is_used.then(|| theme.ink_on(paint, 0)),
                on_press: Message::Pick(colour.clone()),
            })
        });
        let mut column = vec![self.heading(colours, &offered)];
        if has_default {
            column.extend(tiles.next());
        }
        column.push(Widget::Grid(Grid {
            columns: SERIES.len(),
            widths: Vec::new(),
            rows: RowHeight::Fit,
            gap: Gap::Small,
            children: tiles.collect(),
        }));
        column.push(Widget::Divider);
        column.push(self.hex_field(colours, theme));
        if self.refused {
            let note = "Use a hex value, like #3A7BD5";
            column.push(Widget::styled(note, TextStyle::Warning));
        }
        stack(Axis::Column, Gap::Medium, column)
    }

    /// The name of the colour that the pointer or the focus moved to last, or else of the one in
    /// use, and whether it is the field's default.
    fn heading(&self, colours: PickerColours<'_>, offered: &[String]) -> Widget<'static, Message> {
        let named = offered
            .iter()
            .find(|colour| self.last == Some(tile(colour)))
            .map_or(colours.value, String::as_str);
        let default = if is_same(named, colours.default) {
            "Default"
        } else {
            ""
        };
        let row = vec![
            Widget::styled(colour_label(named), TextStyle::Strong),
            Widget::Fill,
            Widget::styled(default, TextStyle::Muted),
        ];
        stack(Axis::Row, Gap::Medium, row)
    }

    /// The field for a hex value: what the user typed, or the colour in use.
    fn hex_field(&self, colours: PickerColours<'_>, theme: &Theme) -> Widget<'static, Message> {
        let in_use = || colours.in_use(theme).map(hex);
        let text = self.typed.clone().or_else(in_use).unwrap_or_default();
        Widget::TextField(TextField {
            key: HEX,
            text: text.into(),
            label: "Hex value".into(),
            placeholder: "".into(),
            look: FieldLook::Box,
            on_change: Some(Handler::new(Message::Type)),
            on_submit: Some(Message::Submit),
        })
    }
}

/// The named key that `input` presses or repeats without Control, Alt or Meta.
fn plain_key(input: &Input) -> Option<(NamedKey, Modifiers)> {
    let Input::Key(event) = input else {
        return None;
    };
    let KeyName::Named(named) = event.key else {
        return None;
    };
    let Modifiers {
        control, alt, meta, ..
    } = event.modifiers;
    let is_plain = event.state != KeyState::Released && !(control || alt || meta);
    is_plain.then_some((named, event.modifiers))
}

/// Reads `text` as a colour in the form a setting holds. The user may leave out the `#`.
fn read(text: &str) -> Option<String> {
    let text = text.trim();
    [text.to_owned(), format!("#{text}")]
        .into_iter()
        .find(|text| Color::parse(text).is_some())
}

#[cfg(test)]
mod tests;
