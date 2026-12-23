//! The settings form of a node, a series or the app, drawn with `achart-ui` from ADR 0062's
//! form description (ADR 0063).
//!
//! A panel draws no settings form: the host draws it from the plugin's schema, so every
//! plugin's settings look and behave alike. [`SettingsScreen`] keeps what only the form cares
//! about, such as focus and text the user is typing, and turns the user's input into
//! [`FormEdit`]s, which the app makes with [`Host::set_layer_value`](crate::Host) or
//! [`Preferences`](crate::Preferences) and then builds the form again.

use std::borrow::Cow;
use std::collections::BTreeMap;

use achart_abi::manifest::valid_id;
use achart_abi::panel::{Cursor, TextArea};
use achart_abi::settings_schema::{Choice, FieldKind, Importance, LineStyle, Problem};
use achart_core::Setting;
use achart_draw::input::{Input, Key as KeyName, KeyState, NamedKey, TextEvent};
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, LengthToken, Lengths, Theme};
use achart_draw::{Color, Command, Dash, Paint, Point, Rect, raise};
use achart_host::{FormEntry, SettingsForm, Source, TargetState};
use achart_ui::{
    Area, Axis, CardPlace, CheckLook, Checkbox, Choices, Dot, FieldLook, Gap, Grid, Handler, Key,
    NumberField, RowHeight, Scroll, Stack, SwatchField, TextField, TextStyle, Track, Ui, Widget,
};

use crate::LogicalSize;
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::trust::{SURFACE_STEP, panel_rect, raised_panel, translated};

pub use picker::{ColourPicker, PickerColours, PickerFrame, PickerResponse};

mod picker;

/// A settings form as the host built it, with what it shows beside its fields: its title,
/// and the layers of the stack the user may edit, with the one it edits now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormContext<'a> {
    /// The form, from [`Host::settings_form`](crate::Host::settings_form) or
    /// [`Preferences::pages`](crate::Preferences::pages).
    pub form: &'a SettingsForm<'a>,
    /// What the form is for, such as the plugin's name. [`draw_in`](SettingsScreen::draw_in)
    /// doesn't show it, because the app's page has its own title.
    pub title: &'a str,
    /// Each layer of the stack the form was built from, from the bottom, named as
    /// [`target_label`] names them: the targets the user may pick. Empty for a form of one
    /// layer, such as the app's preferences, which shows no picker.
    pub targets: &'a [String],
    /// The index in `targets` of the layer the form edits.
    pub target: usize,
}

/// A change the user asked for in a settings form, which the app makes.
#[derive(Clone, Debug, PartialEq)]
pub enum FormEdit {
    /// Set `field` to `value` in the layer the form edits, as
    /// [`Host::set_layer_value`](crate::Host::set_layer_value) with `Some(value)`. The value
    /// fits the field.
    Set {
        /// The setting's name.
        field: String,
        /// Its new value.
        value: Setting,
    },
    /// Say where the value of `field` was set, and offer to reset it: the user pressed the dot
    /// that marks a value a layer set.
    ///
    /// The app opens a card beside `anchor`. Its reset is
    /// [`Host::set_layer_value`](crate::Host::set_layer_value) with `None`, which takes the value
    /// out of the layer the form edits. An app without a card can reset at once if that layer
    /// holds the value ([`FormEntry::own`]).
    ///
    /// For a value of the [`Defaults`](TargetScope::Defaults) layer, that changes only the
    /// workspace's copy of your defaults. An app that keeps them in its preferences resets them
    /// there too, with [`Host::set_your_defaults`](crate::Host::set_your_defaults), or the value
    /// comes back.
    Origin {
        /// The setting's name.
        field: String,
        /// Where the dot is, in the window's pixels. A dot scrolled out of the form, which a key
        /// can still press, is at the form's nearer edge.
        anchor: Rect,
    },
    /// Edit the layer at this index of [`FormContext::targets`] instead.
    Target(usize),
    /// Close the form.
    Close,
}

/// What a settings form draws in a window.
#[derive(Clone, Debug, PartialEq)]
pub struct FormFrame {
    /// The draw list, in the window's pixels, with an open dropdown's list or colour
    /// picker last.
    pub commands: Vec<Command>,
    /// The focused text field and its caret, in the window's pixels, where the input method's
    /// window goes.
    pub text_area: Option<TextArea>,
    /// The height the form takes, in pixels, up to the height it was given, which it fills once
    /// it scrolls. An app that [draws a short form in its page](SettingsScreen::draw_in) can put
    /// something right below it. For [`draw`](SettingsScreen::draw), it is the height inside the
    /// panel's padding.
    pub height: f32,
}

/// What an input event did to a settings form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormResponse {
    /// The changes the user asked for, in order.
    pub edits: Vec<FormEdit>,
    /// Whether the form used the event. A key it didn't use goes on to the app's keymap.
    pub used: bool,
    /// Whether the form needs drawing again.
    pub redraw: bool,
    /// The pointer's cursor.
    pub cursor: Cursor,
}

/// A settings form drawn with `achart-ui`, from a [`SettingsForm`] the app builds for one
/// layer with [`Host::settings_form`](crate::Host::settings_form), or for the preferences with
/// [`Preferences::pages`](crate::Preferences::pages).
///
/// It keeps no values: each draw and each event takes the form as the host built it, so what
/// it shows is what the stack resolves to. Each field shows the resolved value, a dot when a
/// layer set it, the layer above that overrides it, and what is wrong with the layer's value or
/// with what the user typed. Numbers, switches and choices send their value when the user sets
/// it; text sends its value when the user presses Enter or leaves the field, and only if it fits
/// the field.
/// Tab and Shift+Tab move between the controls. A colour opens a picker with the field's default,
/// the theme's series colours and a field for a hex value. Escape closes an open dropdown or
/// picker, then drops what was typed into the focused field, then closes the form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsScreen {
    ui: Ui,
    kept: Kept,
    /// The setting whose colour picker is open, and the picker.
    picker: Option<(String, ColourPicker)>,
    /// Where the form's top left corner was at the last draw, in the window's pixels, as x
    /// and y.
    origin: (f32, f32),
    /// How tall its scroll area was at the last draw.
    height: f32,
}

/// What the form keeps between trees besides the widgets' own state.
#[derive(Clone, Debug, Default, PartialEq)]
struct Kept {
    /// Whether the advanced fields show.
    advanced: bool,
    /// Text the user typed into a text or column field and hasn't sent, by setting.
    drafts: BTreeMap<String, String>,
    /// What is wrong with a draft the user tried to send, by setting.
    refused: BTreeMap<String, Problem>,
    /// The target the drafts were typed for, so another target's form starts without them.
    target: usize,
    /// What the last draw put around the fields, which input lays out the same way.
    chrome: Chrome,
}

/// How the user sent what they typed into a field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sent {
    /// They pressed Enter.
    Enter,
    /// They went elsewhere.
    Left,
}

/// What a form draws around its fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Chrome {
    /// A panel with the title, the target picker and the advanced switch, for a form on its own.
    #[default]
    Panel,
    /// Nothing: the form is part of an app's page, and the app draws the title and the controls.
    Page,
}

impl Chrome {
    /// The step of the ladder of surfaces the fields are on.
    const fn step(self, theme: &Theme) -> u8 {
        match self {
            Self::Panel => theme.raised_step(SURFACE_STEP),
            Self::Page => Theme::BACKGROUND_STEP,
        }
    }
}

/// The step of the ladder of surfaces an open dropdown's list is on.
const POPOVER_STEP: u8 = 2;

/// What a form's widgets send.
#[derive(Clone, Debug, PartialEq)]
enum Message<'f> {
    Set(&'f str, Setting),
    Draft(&'f str, String),
    Submit(&'f str),
    Origin(&'f str),
    Pick(&'f str),
    Target(usize),
    Advanced(bool),
}

/// The keys of the controls that aren't a field's.
const SCROLL: Key = Key::named("settings.scroll");
const TARGET: Key = Key::named("settings.target");
const ADVANCED: Key = Key::named("settings.advanced");

/// The columns of every section, so labels and controls line up from one page to the next: the dot
/// of a changed value, the label, and the control. In 13 pixel text a label gets 200 pixels, so
/// controls start 224 pixels in. The last column also takes the width left, for a long note.
const COLUMNS: [Track; 3] = [
    Track::Length(LengthToken::IconSize),
    Track::Ems(15.4),
    Track::Ems(16.0),
];

/// The part of a field's row a key names.
#[derive(Clone, Copy)]
enum Part {
    Control = 1,
    Origin = 2,
}

/// The key of `part` of the row of the setting `name`.
fn key_of(name: &str, part: Part) -> Key {
    Key::named(name).child(part as u64)
}

impl SettingsScreen {
    /// A form with nothing focused, at the top, with the advanced fields hidden.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the advanced fields show.
    #[must_use]
    pub fn advanced(&self) -> bool {
        self.kept.advanced
    }

    /// Shows or hides the advanced fields, for an app that [draws the form in its
    /// page](Self::draw_in) and has its own control for them.
    ///
    /// Pass the press on that control to [`input`](Self::input) too, before this: a press outside
    /// the form leaves the field the user was typing in, which sends its value.
    pub fn set_advanced(&mut self, shown: bool) {
        self.kept.advanced = shown;
    }

    /// The form of `context` in a window of `size`, centred as the trust screens are, with the
    /// colours and lengths of `theme` and its text measured by `measure`, such as
    /// [`Host::measurer`](crate::Host::measurer).
    pub fn draw(
        &mut self,
        context: &FormContext<'_>,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> FormFrame {
        self.kept.chrome = Chrome::Panel;
        let panel = panel_rect(theme, size);
        let places = (inside(theme, panel), panel);
        let mut frame = self.draw_widgets(context, theme, places, measure);
        let mut behind = raised_panel(theme, panel);
        raise(&mut behind, self.kept.chrome.step(theme));
        frame.commands.splice(0..0, behind);
        frame
    }

    /// The form of `context` as part of an app's page: only the sections and their fields, in
    /// `area` of the window, on whatever the app drew there. The app draws the title, the target
    /// picker and a control for the advanced fields, which [`set_advanced`](Self::set_advanced)
    /// shows. A layer that can't be edited still says why above the fields.
    ///
    /// The fields line up with the edges of `area`, so a focus ring there reaches a few pixels
    /// past them. What doesn't fit the height scrolls, so give the form all the height the page
    /// has for it. A dropdown's list may reach past `area` when it fits neither above nor below
    /// its button, so draw the form after the rest of the page and pass it every pointer event.
    pub fn draw_in(
        &mut self,
        context: &FormContext<'_>,
        theme: &Theme,
        area: Rect,
        measure: &dyn Measure,
    ) -> FormFrame {
        self.kept.chrome = Chrome::Page;
        // The widgets keep room for a focus ring at the edges of the form, and again at those of
        // its scroll area, so the form is drawn this much larger than `area` on each side.
        let margin = 2.0 * theme.length(LengthToken::FocusWidth).max(0.0);
        let around = Rect {
            x: area.x - margin,
            y: area.y - margin,
            width: area.width + 2.0 * margin,
            height: area.height + 2.0 * margin,
        };
        let mut frame = self.draw_widgets(context, theme, (around, around), measure);
        frame.height = (frame.height - 2.0 * margin).max(0.0);
        frame
    }

    /// The form's widgets in `inner` of the window, clipped to it, and an open picker over them,
    /// inside `room`.
    fn draw_widgets(
        &mut self,
        context: &FormContext<'_>,
        theme: &Theme,
        (inner, room): (Rect, Rect),
        measure: &dyn Measure,
    ) -> FormFrame {
        self.follow(context.target);
        self.origin = (inner.x, inner.y);
        // The scroll area sits inside the room the widgets keep for a focus ring.
        let ring = theme.length(LengthToken::FocusWidth).max(0.0);
        self.height = (inner.height - 2.0 * ring).max(0.0);
        let lengths = Lengths::from_theme(theme);
        let area = Area {
            width: inner.width,
            height: inner.height,
            // The picker has the focus while it is open.
            focused: self.picker.is_none(),
        };
        let tree = tree(context, &self.kept, theme, self.height);
        let frame = self.ui.view(&tree, area, &lengths, measure);
        let mut commands = vec![Command::Clip {
            offset: Point::new(self.origin.0, self.origin.1),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: inner.width,
                height: inner.height,
            },
            commands: frame.commands,
        }];
        raise(&mut commands, self.kept.chrome.step(theme));
        if let Some(mut popover) = frame.popover {
            raise(&mut popover.commands, POPOVER_STEP);
            commands.extend(translated(popover.commands, self.origin.0, self.origin.1));
        }
        let mut text_area = frame.text_area.map(|area| TextArea {
            field: self.in_window(area.field),
            caret: self.in_window(area.caret),
        });
        if let Some((field, mut picker)) = self.picker.take() {
            let control = key_of(&field, Part::Control);
            let place = self.ui.rect_of(&tree, control, &lengths, measure);
            // The picker goes with its field, as when the app hides it.
            if let Some((place, colours)) = place.zip(colours_of(context.form, &field)) {
                let anchor = self.in_window(place);
                let place = CardPlace { anchor, room };
                let card = picker.view(colours, theme, place, measure);
                commands.extend(card.commands);
                text_area = card.text_area;
                self.picker = Some((field, picker));
            }
        }
        FormFrame {
            commands,
            text_area,
            height: frame.height,
        }
    }

    /// Closes the picker and forgets what was typed when the form moves to another target.
    fn follow(&mut self, target: usize) {
        if self.kept.target != target {
            self.picker = None;
        }
        self.kept.follow(target);
    }

    /// Gives an event to the open picker instead of the form, or returns `None` if none is open.
    fn picker_event(
        &mut self,
        form: &SettingsForm<'_>,
        event: impl FnOnce(&mut ColourPicker, PickerColours<'_>) -> PickerResponse,
    ) -> Option<FormResponse> {
        let (field, mut picker) = self.picker.take()?;
        let colours = colours_of(form, &field)?;
        let did = event(&mut picker, colours);
        let edit = did
            .picked
            .and_then(|colour| self.set(form, field.clone(), Setting::Str(colour)));
        if !did.closed {
            self.picker = Some((field, picker));
        }
        Some(FormResponse {
            edits: edit.into_iter().collect(),
            used: true,
            redraw: did.redraw || did.closed,
            cursor: did.cursor,
        })
    }

    /// Applies `input`, in the window's pixels, to the form as [`draw`](Self::draw) or
    /// [`draw_in`](Self::draw_in) last drew it, and returns the changes the user asked for.
    pub fn input(
        &mut self,
        context: &FormContext<'_>,
        input: &Input,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> FormResponse {
        self.follow(context.target);
        let picked = self.picker_event(context.form, |picker, colours| {
            picker.input(colours, input, theme, measure)
        });
        if let Some(response) = picked {
            return response;
        }
        let lengths = Lengths::from_theme(theme);
        let height = self.height;
        let input = self.local(input);
        let focus = self.ui.focus();
        let response = {
            let tree = tree(context, &self.kept, theme, height);
            let response = self.ui.input(&tree, &input, &lengths, measure);
            let mut place = |key| self.ui.rect_of(&tree, key, &lengths, measure);
            Applied::new(response, &mut place)
        };
        let mut out = self.apply(context.form, response);
        // Leaving a field sends what the user typed into it.
        if let Some(left) = focus.filter(|&key| Some(key) != self.ui.focus()) {
            out.edits.extend(self.submit_left(context.form, left));
        }
        let escape = matches!(
            &input,
            Input::Key(event) if event.key == KeyName::Named(NamedKey::Escape)
                && event.state == KeyState::Pressed
        );
        if escape && !out.used {
            // Escape drops what the user typed into the focused field first, as a number
            // field's does, and closes the form only when nothing is left to drop.
            if !focus.is_some_and(|key| self.drop_draft(context.form, key)) {
                out.edits.push(FormEdit::Close);
            }
            out.used = true;
            out.redraw = true;
        }
        out
    }

    /// Forgets the draft, and what was wrong with it, of the field whose control has the key
    /// `key`. Returns whether it had one.
    fn drop_draft(&mut self, form: &SettingsForm<'_>, key: Key) -> bool {
        let Some(name) = entries(form)
            .map(|entry| entry.field.name.as_str())
            .find(|name| key_of(name, Part::Control) == key)
        else {
            return false;
        };
        self.kept.refused.remove(name);
        self.kept.drafts.remove(name).is_some()
    }

    /// Applies text the input method composed or committed to the focused field (ADR 0009).
    pub fn text(
        &mut self,
        context: &FormContext<'_>,
        event: &TextEvent,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> FormResponse {
        self.follow(context.target);
        let picked = self.picker_event(context.form, |picker, colours| {
            picker.text(colours, event, theme, measure)
        });
        if let Some(response) = picked {
            return response;
        }
        let lengths = Lengths::from_theme(theme);
        let height = self.height;
        let response = {
            let tree = tree(context, &self.kept, theme, height);
            let response = self.ui.text(&tree, event, &lengths, measure);
            // Text presses no dot.
            Applied::new(response, &mut |_| None)
        };
        self.apply(context.form, response)
    }

    /// `rect`, in the form's pixels, moved into the window's.
    fn in_window(&self, rect: Rect) -> Rect {
        Rect {
            x: rect.x + self.origin.0,
            y: rect.y + self.origin.1,
            ..rect
        }
    }

    /// `input` moved into the form's pixels.
    fn local(&self, input: &Input) -> Input {
        let at = |point: Point| Point::new(point.x - self.origin.0, point.y - self.origin.1);
        match *input {
            Input::Pointer(event) => Input::Pointer(achart_draw::input::PointerEvent {
                point: at(event.point),
                ..event
            }),
            Input::Wheel(event) => Input::Wheel(achart_draw::input::WheelEvent {
                point: at(event.point),
                ..event
            }),
            Input::Touch(event) => Input::Touch(achart_draw::input::TouchEvent {
                point: at(event.point),
                ..event
            }),
            Input::Key(ref event) => Input::Key(event.clone()),
        }
    }

    /// Acts on the widgets' messages, and turns them into the app's edits.
    fn apply(&mut self, form: &SettingsForm<'_>, response: Applied) -> FormResponse {
        let mut edits = Vec::new();
        for message in response.messages {
            match message {
                Owned::Set(field, value) => edits.extend(self.set(form, field, value)),
                Owned::Draft(field, text) => {
                    self.kept.refused.remove(&field);
                    self.kept.drafts.insert(field, text);
                }
                Owned::Submit(field) => edits.extend(self.submit(form, &field, Sent::Enter)),
                Owned::Origin(field, anchor) => {
                    // A tap in a form that scrolls leaves the field and presses the dot at once.
                    edits.extend(self.submit(form, &field, Sent::Left));
                    self.kept.drafts.remove(&field);
                    self.kept.refused.remove(&field);
                    let y = anchor.y.min(self.height - anchor.height).max(0.0);
                    let anchor = self.in_window(Rect { y, ..anchor });
                    edits.push(FormEdit::Origin { field, anchor });
                }
                Owned::Pick(field) => {
                    self.ui.cancel_press();
                    self.picker = colours_of(form, &field)
                        .map(|colours| (field.clone(), ColourPicker::new(colours)));
                }
                Owned::Target(index) => edits.push(FormEdit::Target(index)),
                Owned::Advanced(on) => self.kept.advanced = on,
            }
        }
        FormResponse {
            redraw: response.redraw,
            edits,
            used: response.used,
            cursor: response.cursor,
        }
    }

    /// Sends `value` for `field` if it fits, as [`submit`](Self::submit) does a draft, so no
    /// widget can send a value the field refuses. Otherwise it says what is wrong with it.
    fn set(&mut self, form: &SettingsForm<'_>, field: String, value: Setting) -> Option<FormEdit> {
        let entry = entries(form).find(|entry| entry.field.name == field)?;
        self.kept.drafts.remove(&field);
        if let Err(problem) = entry.field.check_for(Some(&value), form.plugin()) {
            self.kept.refused.insert(field, problem);
            return None;
        }
        self.kept.refused.remove(&field);
        Some(FormEdit::Set { field, value })
    }

    /// Sends the draft of the field whose control had the key `left`, if it has one.
    fn submit_left(&mut self, form: &SettingsForm<'_>, left: Key) -> Option<FormEdit> {
        let name = entries(form)
            .map(|entry| entry.field.name.as_str())
            .find(|name| key_of(name, Part::Control) == left)?
            .to_owned();
        self.submit(form, &name, Sent::Left)
    }

    /// Sends the draft of `field` if it fits, or keeps it with what is wrong with it.
    fn submit(&mut self, form: &SettingsForm<'_>, field: &str, sent: Sent) -> Option<FormEdit> {
        let draft = self.kept.drafts.get(field)?;
        let entry = entries(form).find(|entry| entry.field.name == field)?;
        let value = Setting::Str(draft.trim().to_owned());
        if let Err(problem) = entry.field.check_for(Some(&value), form.plugin()) {
            self.kept.refused.insert(field.to_owned(), problem);
            return None;
        }
        self.kept.drafts.remove(field);
        self.kept.refused.remove(field);
        // Enter also sets the value shown in a layer that doesn't hold it. Leaving the field
        // doesn't, since the user may have taken an edit back.
        let confirms = sent == Sent::Enter && !is_held(entry);
        (value != entry.value || confirms).then(|| FormEdit::Set {
            field: field.to_owned(),
            value,
        })
    }
}

impl Kept {
    /// Forgets the drafts when the form edits another target than the one they were typed for.
    fn follow(&mut self, target: usize) {
        if self.target != target {
            self.drafts.clear();
            self.refused.clear();
            self.target = target;
        }
    }
}

/// The widgets' messages with the names they borrow copied, so the tree can go before the
/// form acts on them.
enum Owned {
    Set(String, Setting),
    Draft(String, String),
    Submit(String),
    /// The dot's field, and where the dot is in the form's pixels.
    Origin(String, Rect),
    Pick(String),
    Target(usize),
    Advanced(bool),
}

/// A widget response with its messages owned.
struct Applied {
    messages: Vec<Owned>,
    used: bool,
    redraw: bool,
    cursor: Cursor,
}

impl Applied {
    /// Copies `response` out of the tree it borrows. `place` gives a widget's rectangle by its
    /// key, which a pressed dot's message carries. If it finds no dot, the message is dropped.
    fn new(
        response: achart_ui::Response<Message<'_>>,
        place: &mut dyn FnMut(Key) -> Option<Rect>,
    ) -> Self {
        let owned = |message| {
            Some(match message {
                Message::Set(field, value) => Owned::Set(field.to_owned(), value),
                Message::Draft(field, text) => Owned::Draft(field.to_owned(), text),
                Message::Submit(field) => Owned::Submit(field.to_owned()),
                Message::Origin(field) => {
                    Owned::Origin(field.to_owned(), place(key_of(field, Part::Origin))?)
                }
                Message::Pick(field) => Owned::Pick(field.to_owned()),
                Message::Target(index) => Owned::Target(index),
                Message::Advanced(on) => Owned::Advanced(on),
            })
        };
        Self {
            messages: response.messages.into_iter().filter_map(owned).collect(),
            used: response.used,
            redraw: response.redraw,
            cursor: panel_cursor(response.cursor),
        }
    }
}

/// Converts an `achart-ui` cursor to the host's panel cursor.
pub(crate) const fn panel_cursor(cursor: achart_ui::Cursor) -> Cursor {
    match cursor {
        achart_ui::Cursor::Arrow => Cursor::Arrow,
        achart_ui::Cursor::Hand => Cursor::Hand,
        achart_ui::Cursor::Text => Cursor::Text,
        achart_ui::Cursor::ResizeLeftRight => Cursor::ResizeLeftRight,
    }
}

/// Where the form's widgets go in `panel`: inside its padding.
fn inside(theme: &Theme, panel: Rect) -> Rect {
    let padding = theme.length(LengthToken::LargeSpace);
    Rect {
        x: panel.x + padding,
        y: panel.y + padding,
        width: (panel.width - 2.0 * padding).max(0.0),
        height: (panel.height - 2.0 * padding).max(0.0),
    }
}

/// Whether the layer the form edits holds the value that `entry` shows, so that setting it again
/// changes nothing. Otherwise another layer or the default gives it, or the layer's own value
/// doesn't fit.
fn is_held(entry: &FormEntry<'_>) -> bool {
    entry.own && entry.problem.is_none() && entry.overridden_by.is_none()
}

/// The colours of `field`, if `form` has a colour called that which the user can change.
fn colours_of<'f>(form: &'f SettingsForm<'_>, field: &str) -> Option<PickerColours<'f>> {
    if form.target != TargetState::Editable {
        return None;
    }
    let entry = entries(form).find(|entry| entry.field.name == field && entry.applies)?;
    let (FieldKind::Colour { default }, Setting::Str(value)) = (&entry.field.kind, &entry.value)
    else {
        return None;
    };
    let held = is_held(entry);
    Some(PickerColours {
        value,
        default,
        held,
    })
}

/// Every entry of `form`, section by section.
fn entries<'f, 'a>(form: &'f SettingsForm<'a>) -> impl Iterator<Item = &'f FormEntry<'a>> {
    form.sections.iter().flat_map(|section| &section.entries)
}

/// The form's tree: a scroll area `height` pixels tall holding its [`header`], a grid of every
/// section's primary fields, then a grid for each section's other fields, headed by its name.
fn tree<'f>(
    context: &'f FormContext<'_>,
    kept: &'f Kept,
    theme: &Theme,
    height: f32,
) -> Widget<'f, Message<'f>> {
    let form = context.form;
    let editable = form.target == TargetState::Editable;
    let mut column = Vec::new();
    let header = header(context, kept);
    if !header.is_empty() {
        column.push(stack(Axis::Column, Gap::Medium, header));
    }
    let is_primary = |entry: &FormEntry<'_>| entry.field.importance == Importance::Primary;
    let primary: Vec<_> = entries(form)
        .filter(|entry| is_primary(entry))
        .flat_map(|entry| row(entry, context, kept, theme, editable))
        .collect();
    if !primary.is_empty() {
        column.push(grid(primary));
    }
    let mut sections = Vec::new();
    for section in &form.sections {
        let shown: Vec<&FormEntry<'_>> = section
            .entries
            .iter()
            .filter(|entry| !is_primary(entry))
            .filter(|entry| kept.advanced || entry.field.importance != Importance::Advanced)
            .collect();
        if shown.is_empty() {
            continue;
        }
        if !sections.is_empty() {
            sections.push(Widget::Divider);
        }
        let heading = Widget::styled(section.label, TextStyle::SmallStrong);
        let mut cells = vec![Widget::text(""), heading, Widget::text("")];
        for entry in shown {
            cells.extend(row(entry, context, kept, theme, editable));
        }
        sections.push(grid(cells));
    }
    if !sections.is_empty() {
        column.push(stack(Axis::Column, Gap::Medium, sections));
    }
    Widget::Scroll(Scroll {
        key: SCROLL,
        height,
        child: Box::new(stack(Axis::Column, Gap::Large, column)),
    })
}

/// A grid of `cells` in [`COLUMNS`].
fn grid<'f>(cells: Vec<Widget<'f, Message<'f>>>) -> Widget<'f, Message<'f>> {
    Widget::Grid(Grid {
        columns: COLUMNS.len(),
        widths: COLUMNS.to_vec(),
        rows: RowHeight::Control(Gap::Small),
        gap: Gap::Small,
        children: cells,
    })
}

/// What the form shows above its fields: in a panel of its own, the title and the controls, and
/// in either case a note saying why the target can't be edited, if it can't.
fn header<'f>(context: &'f FormContext<'_>, kept: &'f Kept) -> Vec<Widget<'f, Message<'f>>> {
    let mut column = Vec::new();
    if kept.chrome == Chrome::Panel {
        column.push(Widget::styled(context.title, TextStyle::Heading));
        let controls = header_controls(context, kept);
        if !controls.is_empty() {
            column.push(stack(Axis::Row, Gap::Medium, controls));
        }
    }
    let note = match context.form.target {
        TargetState::Editable => None,
        TargetState::Newer(_) => Some("Needs a newer version of the plugin"),
        TargetState::Unreadable => Some("Can't read this layer"),
    };
    column.extend(note.map(|note| Widget::styled(note, TextStyle::Warning)));
    column
}

/// The target picker if there are targets, and the advanced switch if there is an
/// advanced field.
fn header_controls<'f>(
    context: &'f FormContext<'_>,
    kept: &'f Kept,
) -> Vec<Widget<'f, Message<'f>>> {
    let mut controls = Vec::new();
    if !context.targets.is_empty() {
        controls.push(Widget::Dropdown(Choices {
            key: TARGET,
            options: context
                .targets
                .iter()
                .map(|label| label.as_str().into())
                .collect(),
            selected: context.target,
            sends_shown: false,
            label: "Layer".into(),
            on_select: Some(Handler::new(Message::Target)),
        }));
    }
    if entries(context.form).any(|entry| entry.field.importance == Importance::Advanced) {
        controls.push(Widget::Fill);
        controls.push(Widget::Checkbox(Checkbox {
            key: ADVANCED,
            label: "Advanced".into(),
            checked: kept.advanced,
            look: CheckLook::Switch,
            on_toggle: Some(Handler::new(Message::Advanced)),
        }));
    }
    controls
}

/// The cells of `entry`'s row in [`COLUMNS`], then a row for a note when there is one.
fn row<'f>(
    entry: &'f FormEntry<'_>,
    context: &'f FormContext<'_>,
    kept: &'f Kept,
    theme: &Theme,
    editable: bool,
) -> Vec<Widget<'f, Message<'f>>> {
    let field = entry.field;
    let name = field.name.as_str();
    let enabled = editable && entry.applies;
    let label_style = match (entry.applies, field.importance) {
        (false, _) => TextStyle::Muted,
        (true, Importance::Primary) => TextStyle::Lead,
        (true, Importance::Secondary | Importance::Advanced) => TextStyle::Body,
    };
    // A value of the layer's own that doesn't fit isn't the source, but still needs its dot.
    let is_set = entry.own || matches!(entry.source, Source::Layer(_));
    let dot = if is_set {
        Widget::Dot(Dot {
            key: key_of(name, Part::Origin),
            label: format!("{}, changed", field.label).into(),
            faint: !entry.applies,
            on_press: editable.then_some(Message::Origin(name)),
        })
    } else {
        Widget::text("")
    };
    let mut cells = vec![
        dot,
        Widget::styled(field.label.as_str(), label_style),
        control(entry, kept, theme, enabled),
    ];
    let label_of = |index: usize| context.targets.get(index).map(String::as_str);
    let problem = kept
        .refused
        .get(name)
        .or(entry.problem.as_ref())
        .filter(|problem| **problem != Problem::Missing);
    let note = if let Some(problem) = problem {
        Some(Widget::styled(sentence(problem), TextStyle::Warning))
    } else {
        entry
            .overridden_by
            .and_then(label_of)
            .map(|layer| Widget::styled(format!("Overridden by {layer}"), TextStyle::Muted))
    };
    if let Some(note) = note {
        cells.extend([Widget::text(""), Widget::text(""), note]);
    }
    cells
}

/// The widget that edits `entry`'s value: a number field, a switch, a text field, a dropdown,
/// a segmented control, or a colour that opens a picker.
fn control<'f>(
    entry: &'f FormEntry<'_>,
    kept: &'f Kept,
    theme: &Theme,
    enabled: bool,
) -> Widget<'f, Message<'f>> {
    match &entry.field.kind {
        FieldKind::Int {
            min,
            max,
            step,
            unit,
            ..
        } => int_field(entry, (*min, *max, *step), unit, enabled),
        FieldKind::F64 {
            min,
            max,
            step,
            unit,
            ..
        } => f64_field(entry, (*min, *max, *step), unit, enabled),
        FieldKind::Bool { .. } => switch(entry, enabled),
        FieldKind::Choice { options, .. } => {
            let labels = options.iter().map(|option| option.label.as_str().into());
            let values = options.iter().map(|option| option.value.as_str());
            let choices = choices(entry, labels.collect(), values.collect(), enabled);
            if fits_side_by_side(options) {
                Widget::Segmented(choices)
            } else {
                Widget::Dropdown(choices)
            }
        }
        FieldKind::LineStyle { .. } => line_style(entry, theme, enabled),
        FieldKind::Column { .. } if !entry.columns.is_empty() => {
            let labels = entry.columns.iter().map(|column| in_words(column).into());
            let choices = choices(entry, labels.collect(), entry.columns.clone(), enabled);
            Widget::Dropdown(choices)
        }
        FieldKind::Text { .. } | FieldKind::Column { .. } => text_field(entry, kept, enabled),
        FieldKind::Colour { .. } => colour(entry, enabled),
    }
}

/// A number field for an integer setting from `min` to `max` in steps of `step`.
fn int_field<'f>(
    entry: &'f FormEntry<'_>,
    (min, max, step): (i64, i64, u64),
    unit: &'f str,
    enabled: bool,
) -> Widget<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    let value = match entry.value {
        Setting::Int(value) => value,
        Setting::Bool(_) | Setting::F64(_) | Setting::Str(_) => min,
    };
    Widget::NumberField(NumberField {
        key: key_of(name, Part::Control),
        value: int_to_f64(value),
        sends_shown: !is_held(entry),
        min: int_to_f64(min),
        max: int_to_f64(max),
        step: u64_to_f64(step),
        unit: unit.into(),
        label: entry.field.label.as_str().into(),
        on_change: enabled.then(|| {
            Handler::new(move |value: f64| {
                Message::Set(name, Setting::Int(f64_to_int(value, min, max)))
            })
        }),
    })
}

/// A number field for an `f64` setting from `min` to `max` in steps of `step`.
fn f64_field<'f>(
    entry: &'f FormEntry<'_>,
    (min, max, step): (f64, f64, f64),
    unit: &'f str,
    enabled: bool,
) -> Widget<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    let value = match entry.value {
        Setting::F64(value) => value,
        Setting::Bool(_) | Setting::Int(_) | Setting::Str(_) => min,
    };
    Widget::NumberField(NumberField {
        key: key_of(name, Part::Control),
        value,
        sends_shown: !is_held(entry),
        min,
        max,
        step,
        unit: unit.into(),
        label: entry.field.label.as_str().into(),
        on_change: enabled
            .then(|| Handler::new(move |value| Message::Set(name, Setting::F64(value)))),
    })
}

/// A switch for a bool setting. Its label is in the row's label column.
fn switch<'f>(entry: &'f FormEntry<'_>, enabled: bool) -> Widget<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    Widget::Checkbox(Checkbox {
        key: key_of(name, Part::Control),
        label: "".into(),
        checked: entry.value == Setting::Bool(true),
        look: CheckLook::Switch,
        on_toggle: enabled.then(|| Handler::new(move |on| Message::Set(name, Setting::Bool(on)))),
    })
}

/// Whether a form shows `options` side by side: two to four whose labels are short enough
/// together. Others go in a dropdown, which stays as wide as the other controls.
fn fits_side_by_side(options: &[Choice]) -> bool {
    /// The most characters that fit the controls' column, at 13 pixel text.
    const MOST_CHARS: usize = 30;
    /// The padding of an option, in characters.
    const PADDING: usize = 3;
    let chars = options
        .iter()
        .map(|option| option.label.chars().count() + PADDING);
    matches!(options.len(), 2..=4) && chars.sum::<usize>() <= MOST_CHARS
}

/// What a dropdown or segmented control needs for a setting that holds one of `values`, shown as
/// `labels` in the same order. A value that isn't among them chooses none.
fn choices<'f>(
    entry: &'f FormEntry<'_>,
    labels: Vec<Cow<'f, str>>,
    values: Vec<&'f str>,
    enabled: bool,
) -> Choices<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    let selected = values
        .iter()
        .position(|value| matches!(&entry.value, Setting::Str(held) if held == value))
        .unwrap_or(values.len());
    Choices {
        key: key_of(name, Part::Control),
        options: labels,
        selected,
        sends_shown: !is_held(entry),
        label: entry.field.label.as_str().into(),
        on_select: enabled.then(|| {
            Handler::new(move |index: usize| {
                let value = values.get(index).copied().unwrap_or_default();
                Message::Set(name, Setting::Str(value.to_owned()))
            })
        }),
    }
}

/// A segmented control of the line styles. A theme token shows the style `theme` gives it, or none
/// if its pattern isn't one of the three.
fn line_style<'f>(
    entry: &'f FormEntry<'_>,
    theme: &Theme,
    enabled: bool,
) -> Widget<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    let value = match &entry.value {
        Setting::Str(value) => value.as_str(),
        Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => "",
    };
    let pattern = |value: &str| Dash::from_setting(value).map(|dash| theme.dash(dash));
    let shown = pattern(value);
    let selected = LineStyle::ALL
        .iter()
        .position(|style| shown.is_some() && pattern(style.name()) == shown)
        .unwrap_or(LineStyle::ALL.len());
    let is_named_style = LineStyle::ALL.iter().any(|style| style.name() == value);
    Widget::Segmented(Choices {
        key: key_of(name, Part::Control),
        options: LineStyle::ALL
            .iter()
            .map(|&style| line_style_label(style).into())
            .collect(),
        selected,
        // Picking the style a token resolves to replaces the token, so the style no longer follows
        // the theme.
        sends_shown: !is_named_style || !is_held(entry),
        label: entry.field.label.as_str().into(),
        on_select: enabled.then(|| {
            Handler::new(move |index: usize| {
                let style = LineStyle::ALL
                    .get(index)
                    .copied()
                    .unwrap_or(LineStyle::Solid);
                Message::Set(name, Setting::Str(style.name().to_owned()))
            })
        }),
    })
}

/// A text field for a text or column setting: what the user typed and hasn't sent, or
/// the value. It sends what was typed when the user presses Enter or leaves it.
fn text_field<'f>(
    entry: &'f FormEntry<'_>,
    kept: &'f Kept,
    enabled: bool,
) -> Widget<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    let text = match (kept.drafts.get(name), &entry.value) {
        (Some(draft), _) => draft.as_str().into(),
        (None, Setting::Str(value)) => value.clone().into(),
        (None, Setting::Bool(_) | Setting::Int(_) | Setting::F64(_)) => "".into(),
    };
    Widget::TextField(TextField {
        key: key_of(name, Part::Control),
        text,
        label: entry.field.label.as_str().into(),
        placeholder: "".into(),
        look: FieldLook::Box,
        on_change: enabled.then(|| Handler::new(move |text| Message::Draft(name, text))),
        on_submit: enabled.then_some(Message::Submit(name)),
    })
}

/// A colour's square and name in a control whose press opens the picker.
fn colour<'f>(entry: &'f FormEntry<'_>, enabled: bool) -> Widget<'f, Message<'f>> {
    let name = entry.field.name.as_str();
    let value = match &entry.value {
        Setting::Str(value) => value.as_str(),
        Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => "",
    };
    Widget::SwatchField(SwatchField {
        key: key_of(name, Part::Control),
        paint: Paint::from_setting(value).unwrap_or(Paint::Token(ColorToken::TextFaint)),
        name: colour_label(value).into(),
        label: entry.field.label.as_str().into(),
        on_press: enabled.then_some(Message::Pick(name)),
    })
}

/// The name a settings form shows for the colour setting `value`.
///
/// An app that shows colours of its own can call this to give them the same names. A theme token
/// such as `{color.series-2}` is `Series 2`, a plugin's `{plugin/acme.ma/accent}` is `Accent`, and
/// any other colour is its hex value, such as `#2962FF`. The tokens for the parts of a candle are
/// only `Up` or `Down`, since the field's label says which part it is. Text that is neither a
/// colour nor a token, which only a damaged file holds, is `Invalid`.
#[must_use]
pub fn colour_label(value: &str) -> String {
    match Paint::from_setting(value) {
        Some(Paint::Token(
            ColorToken::CandleUpBody | ColorToken::CandleUpBorder | ColorToken::CandleUpWick,
        )) => "Up".to_owned(),
        Some(Paint::Token(
            ColorToken::CandleDownBody | ColorToken::CandleDownBorder | ColorToken::CandleDownWick,
        )) => "Down".to_owned(),
        Some(Paint::Color(color)) => hex(color),
        Some(Paint::Token(token)) => token_label(token.name()),
        Some(Paint::Raised(..) | Paint::Surface(_)) | None => {
            plugin_token(value).map_or_else(|| "Invalid".to_owned(), token_label)
        }
    }
}

/// `color` as `#2962FF`, or `#2962FF80` if it is see-through.
fn hex(Color { r, g, b, a }: Color) -> String {
    if a == u8::MAX {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// The token's own name in a plugin token `{plugin/<plugin>/<token>}` whose two parts are ids.
fn plugin_token(value: &str) -> Option<&str> {
    let path = value.strip_prefix("{plugin/")?.strip_suffix('}')?;
    let (plugin, token) = path.split_once('/')?;
    (valid_id(plugin) && valid_id(token)).then_some(token)
}

/// The last part of the token `token` in words, such as `Axis text` for `color.axis-text`. A
/// plugin may end one in signs alone, such as `accent.`, and then it is the whole token.
fn token_label(token: &str) -> String {
    let has_word = |part: &str| part.chars().any(char::is_alphanumeric);
    let last = token.rsplit('.').next().unwrap_or(token);
    if has_word(last) {
        in_words(last)
    } else if has_word(token) {
        capitalised(token)
    } else {
        token.to_owned()
    }
}

/// The id `name` as a form shows it: `Typical price` for `typical-price` or `typical_price`.
fn in_words(name: &str) -> String {
    capitalised(&name.replace(['-', '_'], " "))
}

fn stack<M>(axis: Axis, gap: Gap, children: Vec<Widget<'_, M>>) -> Widget<'_, M> {
    Widget::Stack(Stack {
        axis,
        gap,
        padding: Gap::None,
        children,
    })
}

/// `problem` as a short sentence under a field, such as "Must be from 1 to 500".
fn sentence(problem: &Problem) -> String {
    capitalised(&problem.to_string())
}

/// `text` with its first letter in upper case.
fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn line_style_label(style: LineStyle) -> &'static str {
    match style {
        LineStyle::Solid => "Solid",
        LineStyle::Dashed => "Dashed",
        LineStyle::Dotted => "Dotted",
    }
}

/// What a form calls `target`, short enough for its picker: whose values it holds, and for
/// which symbol or timeframe.
#[must_use]
pub fn target_label(target: &LayerTarget) -> String {
    let scope = match target.scope {
        TargetScope::Defaults => "Your defaults",
        TargetScope::Workspace => "Workspace",
        TargetScope::Window(_) => "This window",
        TargetScope::Chart(_) => "This chart",
        TargetScope::Preset(..) => "Preset",
        TargetScope::Node(_) | TargetScope::Series(_) => "This one",
    };
    match &target.variant {
        Variant::All => scope.to_owned(),
        Variant::Timeframe(timeframe) => format!("{scope}, {timeframe}"),
        Variant::Symbol(symbol) => format!("{scope}, {symbol}"),
        Variant::Both { symbol, timeframe } => format!("{scope}, {symbol} {timeframe}"),
    }
}

/// An integer setting as a number field's value. Settings past 2^53 lose their last digits,
/// which a number field can't show either.
#[expect(
    clippy::cast_precision_loss,
    reason = "a number field holds an f64; limits past 2^53 round"
)]
fn int_to_f64(value: i64) -> f64 {
    value as f64
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a step past 2^53 rounds, as the field's limits do"
)]
fn u64_to_f64(value: u64) -> f64 {
    value as f64
}

/// A number field's value as an integer setting from `min` to `max`. The field rounds to its
/// step, which is whole, and clamps to its limits, so this only undoes the rounding of limits
/// past 2^53.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the cast saturates, and the value is whole"
)]
fn f64_to_int(value: f64, min: i64, max: i64) -> i64 {
    (value as i64).clamp(min, max)
}

#[cfg(test)]
mod tests;
