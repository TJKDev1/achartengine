//! The colour picker a settings form opens beside a colour: the field's default, the theme's
//! series colours and a field for a hex value.

use achart_draw::input::{Input, Key as KeyName, KeyState, Modifiers, NamedKey, TextEvent};
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, Lengths, Theme};
use achart_draw::{Color, Paint, Rect};
use achart_ui::{
    Axis, Card, CardClosed, CardFrame, Cursor, FieldLook, Gap, Grid, Handler, Key, Response,
    RowHeight, SwatchTile, TextField, TextStyle, Widget,
};

use super::{colour_label, hex, stack};

const HEX: Key = Key::named("settings.picker.hex");
const TILE: Key = Key::named("settings.picker.tile");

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

/// The open picker of one field.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Picker {
    /// The setting's name.
    pub(super) field: String,
    card: Card,
    /// The widget that the pointer or the focus moved to last. The heading names it if it is a
    /// colour, so that it names what Enter picks after an arrow, wherever the pointer rests.
    last: Option<Key>,
    /// What the user typed in the hex field, if anything.
    typed: Option<String>,
    /// Whether they tried to use it and it isn't a colour.
    refused: bool,
}

/// The field's colour now and its default, as settings hold them.
#[derive(Clone, Copy)]
pub(super) struct Colours<'a> {
    pub(super) value: &'a str,
    pub(super) default: &'a str,
    /// Whether the layer the form edits holds the value, so that setting it again does nothing.
    pub(super) held: bool,
}

/// What an event did to the picker.
pub(super) struct Picked {
    /// The colour to set, if the user chose one other than the field's.
    pub(super) value: Option<String>,
    /// Whether the picker closes.
    pub(super) closed: bool,
    pub(super) redraw: bool,
    pub(super) cursor: Cursor,
}

#[derive(Clone, Debug, PartialEq)]
enum Message {
    Pick(String),
    Type(String),
    Submit,
}

impl Colours<'_> {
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

/// The key of the colour on offer at `index`.
fn tile(index: usize) -> Key {
    TILE.child(index as u64)
}

impl Picker {
    /// The picker of `field`, with focus on the colour in use, or on the first on offer if that
    /// isn't among them.
    pub(super) fn new(field: String, colours: Colours<'_>) -> Self {
        let mut offered = colours.offered().into_iter();
        let used = offered.position(|colour| is_same(&colour, colours.value));
        let mut card = Card::new();
        let focus = Some(tile(used.unwrap_or(0)));
        card.ui_mut().set_focus(focus);
        Self {
            field,
            card,
            last: focus,
            typed: None,
            refused: false,
        }
    }

    pub(super) fn view(
        &mut self,
        colours: Colours<'_>,
        theme: &Theme,
        (field, room): (Rect, Rect),
        measure: &dyn Measure,
    ) -> CardFrame {
        let tree = self.tree(colours, theme);
        let lengths = Lengths::from_theme(theme);
        self.card.view(&tree, (field, room), &lengths, measure)
    }

    pub(super) fn input(
        &mut self,
        colours: Colours<'_>,
        input: &Input,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> Picked {
        if let Some(to) = self.moved_to(input, colours) {
            self.card.ui_mut().set_focus(Some(to));
            self.last = Some(to);
            return Picked {
                value: None,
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
        let mut picked = self.apply(card.response, colours, theme);
        if let Some(closed) = card.closed {
            // As in the form's own fields, a press elsewhere uses what was typed if it fits, and
            // Escape drops it.
            if closed == CardClosed::Outside {
                picked.value = self.typed_colour(colours, theme);
            }
            picked.closed = true;
        }
        picked
    }

    pub(super) fn text(
        &mut self,
        colours: Colours<'_>,
        event: &TextEvent,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> Picked {
        let tree = self.tree(colours, theme);
        let lengths = Lengths::from_theme(theme);
        let response = self.card.text(&tree, event, &lengths, measure);
        self.apply(response, colours, theme)
    }

    fn apply(
        &mut self,
        response: Response<Message>,
        colours: Colours<'_>,
        theme: &Theme,
    ) -> Picked {
        let mut picked = Picked {
            value: None,
            closed: false,
            redraw: response.redraw,
            cursor: response.cursor,
        };
        for message in response.messages {
            match message {
                Message::Pick(colour) => {
                    let is_held = colours.held && is_same(&colour, colours.value);
                    picked.value = (!is_held).then_some(colour);
                    picked.closed = true;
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
                    picked.value = self
                        .typed_colour(colours, theme)
                        .or_else(|| self.confirmed_colour(colours));
                    picked.closed = is_colour;
                    self.refused = !is_colour;
                }
            }
        }
        picked
    }

    /// The typed colour in the form a setting holds, or `None` if it isn't a colour or is the one
    /// in use. An edit that the user took back leaves a theme's colour as it is.
    fn typed_colour(&self, colours: Colours<'_>, theme: &Theme) -> Option<String> {
        let typed = read(self.typed.as_deref()?)?;
        (Color::parse(&typed) != colours.in_use(theme)).then_some(typed)
    }

    /// The field's colour if the user typed it again and pressed Enter, and the layer the form
    /// edits doesn't hold it: they want it there, as when they pick it. A theme's colour stays one.
    fn confirmed_colour(&self, colours: Colours<'_>) -> Option<String> {
        read(self.typed.as_deref()?)?;
        (!colours.held).then(|| colours.value.to_owned())
    }

    /// Before Tab leaves the colours, puts the focus on the one at that end, since they are one
    /// stop. The card then moves it on to the hex field, whose text it selects.
    fn leave_colours(&mut self, input: &Input, colours: Colours<'_>) {
        let last = colours.offered().len().saturating_sub(1);
        if self.focused_tile(colours).is_some()
            && let Some((NamedKey::Tab, modifiers)) = plain_key(input)
        {
            let end = if modifiers.shift { 0 } else { last };
            self.card.ui_mut().set_focus(Some(tile(end)));
        }
    }

    /// Which of the colours on offer has the focus.
    fn focused_tile(&self, colours: Colours<'_>) -> Option<usize> {
        let focus = self.card.ui().focus();
        (0..colours.offered().len()).find(|&index| focus == Some(tile(index)))
    }

    /// The colour that `input` moves the focus to: the arrows move through the colours, and Tab
    /// goes from the hex field to the one in use.
    fn moved_to(&self, input: &Input, colours: Colours<'_>) -> Option<Key> {
        let (named, _) = plain_key(input)?;
        let offered = colours.offered();
        let Some(at) = self.focused_tile(colours) else {
            let used = offered
                .iter()
                .position(|colour| is_same(colour, colours.value));
            let leaves = named == NamedKey::Tab && !self.card.ui().is_composing();
            return leaves.then(|| tile(used.unwrap_or(0)));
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
        Some(tile(to))
    }

    fn tree(&self, colours: Colours<'_>, theme: &Theme) -> Widget<'static, Message> {
        let offered = colours.offered();
        let has_default = offered.len() > SERIES.len();
        let mut tiles = offered.iter().enumerate().map(|(index, colour)| {
            let paint = Paint::from_setting(colour).unwrap_or(ColorToken::TextFaint.into());
            let is_used = is_same(colour, colours.value);
            Widget::SwatchTile(SwatchTile {
                key: tile(index),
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
    fn heading(&self, colours: Colours<'_>, offered: &[String]) -> Widget<'static, Message> {
        let at = (0..offered.len()).find(|&index| self.last == Some(tile(index)));
        let named = at
            .and_then(|index| offered.get(index))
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
    fn hex_field(&self, colours: Colours<'_>, theme: &Theme) -> Widget<'static, Message> {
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
