//! Message and confirm dialogs that an app shows over its windows (#277, ADR 0059, ADR 0063).
//!
//! [`Dialogs`] keeps the app's queue of dialogs and shows the first: one or more messages with
//! OK, or a confirm with its two buttons. The app owns it, as it owns the trust screens, routes
//! every window's input to it while one is open, and draws it over every window. Plugins have no
//! call that opens one.

use std::collections::VecDeque;
use std::fmt;

use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction, PointerEvent, TouchEvent,
    TouchPhase,
};
use achart_draw::semantic::Role;
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, LengthToken, Lengths, Theme};
use achart_draw::{Rect, raise};
use achart_ui::{Area, ButtonKind, Gap, Stack, TextStyle, Ui, Widget};
use achart_view::{ControlId, HitShape, Shape, Target};

use crate::LogicalSize;
use crate::trust::{Screen, Span, fill, raised_panel, translated, visit};

/// The widest a dialog gets, in pixels: narrower than the trust screens' 640, so it can't pass
/// for one.
const MAX_WIDTH: f32 = 400.0;
/// What a window too small for the dialog shows in its place.
const TOO_SMALL: &str = "Make the window larger to see this";
/// A width wider than any window, for the note laid out on one line.
const ONE_LINE: f32 = 1.0e6;
/// The label of a message's only button.
const OK: &str = "OK";

// The dialog's buttons.
const OK_BUTTON: ControlId = ControlId(0);
const CANCEL_BUTTON: ControlId = ControlId(1);
const CONFIRM_BUTTON: ControlId = ControlId(2);

/// The app's dialogs: a queue whose first entry shows over every window.
///
/// A dialog is modal for the whole app, under any trust screen ([`PermissionPrompt`] or
/// [`PluginManager`]), which takes input first and draws on top. While [`is_open`](Self::is_open),
/// the app hands every window's pointer, wheel, key and touch input to [`input`](Self::input)
/// and ignores text and file-drop events, sending none to its windows, panels or shell. It also
/// returns `None` from [`MultiWindowApp::text_area`] and [`Cursor::Arrow`] from
/// [`MultiWindowApp::cursor`], and draws [`draw`](Self::draw) over each window. When the first
/// dialog opens, it calls [`Windows::leave_pointer`](crate::Windows::leave_pointer) for each
/// window. Messages in a row at the front of the queue show together, up to [`Self::MAX_SHOWN`],
/// and OK dismisses them; a confirm shows alone and answers with an [`Answered`].
///
/// To block closing a window until the user answers, queue a confirm in
/// [`App::close_requested`] (returning `Ok(false)`) or [`MultiWindowApp::close_requested`]
/// (keeping the window listed), then close it once [`input`](Self::input) returns
/// [`Answer::Confirmed`] for that confirm's [`ConfirmId`] — via [`App::is_open`] or by dropping
/// the window from [`MultiWindowApp::windows`].
///
/// Escape cancels a confirm or dismisses messages. Enter and Space press the button with focus;
/// Tab switches between a confirm's two buttons, while the left arrow focuses Cancel and the
/// right arrow focuses the confirm button. Focus starts on the confirm button, or on Cancel when
/// the confirm is [`destructive`](ConfirmStyle::Destructive), so Enter alone never overwrites or
/// deletes anything.
///
/// [`PermissionPrompt`]: crate::PermissionPrompt
/// [`PluginManager`]: crate::PluginManager
/// [`App::close_requested`]: crate::App::close_requested
/// [`App::is_open`]: crate::App::is_open
/// [`MultiWindowApp::close_requested`]: crate::MultiWindowApp::close_requested
/// [`MultiWindowApp::windows`]: crate::MultiWindowApp::windows
/// [`MultiWindowApp::text_area`]: crate::MultiWindowApp::text_area
/// [`MultiWindowApp::cursor`]: crate::MultiWindowApp::cursor
/// [`Cursor::Arrow`]: crate::Cursor::Arrow
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dialogs {
    queue: VecDeque<Queued>,
    next_id: u64,
    /// The button the user moved focus to in the dialog shown, or `None` for its first.
    focus: Option<ControlId>,
    /// The button the primary pointer went down on, waiting for its release.
    pressed: Option<ControlId>,
    /// The finger and button of an active touch, waiting for that finger to lift.
    touch_pressed: Option<(u64, ControlId)>,
}

/// A question the user answers with one of two buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    /// What the user confirms, such as "Overwrite workspace?": 1 to [`Self::MAX_TITLE`]
    /// characters.
    pub title: String,
    /// What the title leaves out, such as the folder's path: up to [`Dialogs::MAX_TEXT`]
    /// characters, or empty for none.
    pub detail: String,
    /// The label of the button that confirms, such as "Overwrite": 1 to [`Self::MAX_LABEL`]
    /// characters.
    pub action: String,
    /// The label of the button that cancels, such as "Cancel": 1 to [`Self::MAX_LABEL`]
    /// characters.
    pub cancel: String,
    /// Whether confirming destroys something.
    pub style: ConfirmStyle,
}

impl Confirm {
    /// The most characters a confirm's title has.
    pub const MAX_TITLE: usize = 80;
    /// The most characters a button's label has.
    pub const MAX_LABEL: usize = 24;
}

/// Whether confirming destroys something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmStyle {
    /// It doesn't. The confirm button is filled with the accent and has focus first.
    Normal,
    /// It does, as overwriting a workspace or quitting without saving does. The confirm button
    /// is outlined in `color.down`, and Cancel has focus first.
    Destructive,
}

/// Which confirm [`Dialogs::confirm`] queued, returned in [`Answered::id`] when the user
/// answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfirmId(pub u64);

/// How the user answered a confirm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// They pressed the confirm button.
    Confirmed,
    /// They pressed Cancel or Escape.
    Cancelled,
}

/// A confirm the user answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answered {
    /// The confirm.
    pub id: ConfirmId,
    /// Their answer.
    pub answer: Answer,
}

/// What [`Dialogs::input`] did with an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DialogResponse {
    /// Whether the windows should draw again.
    pub redraw: bool,
    /// The confirm the event answered, if any.
    pub answered: Option<Answered>,
}

/// Which text of a dialog [`DialogError`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogPart {
    /// A message.
    Message,
    /// A confirm's title.
    Title,
    /// A confirm's detail.
    Detail,
    /// The label of a confirm's button that confirms.
    Action,
    /// The label of a confirm's button that cancels.
    Cancel,
}

/// Why [`Dialogs`] refused a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogError {
    /// The text is empty.
    Empty(DialogPart),
    /// The text is longer than `max` characters.
    TooLong {
        /// Which text.
        part: DialogPart,
        /// The most characters it may have.
        max: usize,
    },
    /// The text holds a control character, such as a line break, which a short label doesn't
    /// need and which could push the rest of the dialog out of sight.
    Control(DialogPart),
    /// The queue already holds [`Dialogs::MAX_QUEUED`] dialogs.
    Full,
}

impl fmt::Display for DialogPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Message => "the message",
            Self::Title => "the title",
            Self::Detail => "the detail",
            Self::Action => "the confirm button's label",
            Self::Cancel => "the cancel button's label",
        })
    }
}

impl fmt::Display for DialogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty(part) => write!(f, "{part} is empty"),
            Self::TooLong { part, max } => write!(f, "{part} is longer than {max} characters"),
            Self::Control(part) => write!(f, "{part} holds a control character"),
            Self::Full => write!(f, "{} dialogs are already waiting", Dialogs::MAX_QUEUED),
        }
    }
}

impl std::error::Error for DialogError {}

/// A dialog in the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Queued {
    Message(String),
    Confirm { id: ConfirmId, confirm: Confirm },
}

/// How a key moves focus between a confirm's two buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusMove {
    Toggle,
    Button(ControlId),
}

impl Dialogs {
    /// The most dialogs the queue holds. An app that queues more is reporting in a loop, and the
    /// user couldn't read them all anyway.
    pub const MAX_QUEUED: usize = 32;
    /// The most messages shown together. The rest show after OK.
    pub const MAX_SHOWN: usize = 4;
    /// The most characters a message or a confirm's detail has.
    pub const MAX_TEXT: usize = 240;

    /// No dialogs.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a message that needs no answer, such as a plugin that didn't load.
    ///
    /// # Errors
    ///
    /// [`DialogError`] if `text` is empty or blank, longer than [`Self::MAX_TEXT`] characters or
    /// holds a control character, or the queue is full. Nothing is queued.
    pub fn message(&mut self, text: impl Into<String>) -> Result<(), DialogError> {
        let text = text.into();
        check(&text, DialogPart::Message, Self::MAX_TEXT)?;
        self.push(Queued::Message(text))
    }

    /// Queues `confirm`, whose answer comes back from [`input`](Self::input) as an
    /// [`Answered`] with the id this returns.
    ///
    /// # Errors
    ///
    /// [`DialogError`] if a text of `confirm` is empty or blank (other than an empty detail),
    /// longer than its limit or holds a control character, or the queue is full. Nothing is
    /// queued.
    pub fn confirm(&mut self, confirm: Confirm) -> Result<ConfirmId, DialogError> {
        check(&confirm.title, DialogPart::Title, Confirm::MAX_TITLE)?;
        if !confirm.detail.is_empty() {
            check(&confirm.detail, DialogPart::Detail, Self::MAX_TEXT)?;
        }
        check(&confirm.action, DialogPart::Action, Confirm::MAX_LABEL)?;
        check(&confirm.cancel, DialogPart::Cancel, Confirm::MAX_LABEL)?;
        let id = ConfirmId(self.next_id);
        self.push(Queued::Confirm { id, confirm })?;
        self.next_id = self.next_id.saturating_add(1);
        Ok(id)
    }

    /// Whether a dialog shows, so the app routes input to it and draws it.
    #[must_use]
    pub fn is_open(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Applies `input` to the dialog drawn by [`draw`](Self::draw) with `theme` in a window of
    /// `size`, its text measured by `measure`. Every event is the dialog's while it is open,
    /// whether it changes anything or not.
    pub fn input(
        &mut self,
        input: &Input,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> DialogResponse {
        match input {
            Input::Pointer(event) => self.pointer(event, theme, size, measure),
            Input::Touch(event) => self.touch(event, theme, size, measure),
            Input::Key(event) => self.key(event, theme, size, measure),
            Input::Wheel(_) => DialogResponse::default(),
        }
    }

    /// The dialog shown, over a window of `size`: the theme's scrim over all of it and the
    /// dialog centred on it, laid out with `achart-ui` and its text measured by `measure`, such
    /// as [`Host::measurer`]. No dialog draws nothing.
    ///
    /// [`Host::measurer`]: crate::Host::measurer
    #[must_use]
    pub fn draw(&self, theme: &Theme, size: LogicalSize<u32>, measure: &dyn Measure) -> Screen {
        let Some(front) = self.queue.front() else {
            return Screen::default();
        };
        let (content, buttons) = match front {
            Queued::Message(_) => (
                self.messages_shown(),
                vec![(OK_BUTTON, OK, ButtonKind::Primary)],
            ),
            Queued::Confirm { confirm, .. } => confirm_content(confirm),
        };
        let dialog = DialogContent {
            content,
            buttons,
            focused: self.focused(),
        };
        lay_out(theme, measure, size, dialog)
    }

    fn push(&mut self, entry: Queued) -> Result<(), DialogError> {
        if self.queue.len() >= Self::MAX_QUEUED {
            return Err(DialogError::Full);
        }
        self.queue.push_back(entry);
        Ok(())
    }

    /// Whether the dialog fits in `size`, so its buttons are shown and keys can act on them.
    fn fits(&self, theme: &Theme, size: LogicalSize<u32>, measure: &dyn Measure) -> bool {
        !self.draw(theme, size, measure).controls.is_empty()
    }

    fn pointer(
        &mut self,
        event: &PointerEvent,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> DialogResponse {
        match event.action {
            PointerAction::Pressed(Button::Primary) => {
                self.pressed = self.draw(theme, size, measure).control_at(event.point);
                DialogResponse::default()
            }
            PointerAction::Released(Button::Primary) => {
                let Some(button) = self.pressed.take() else {
                    return DialogResponse::default();
                };
                if self.draw(theme, size, measure).control_at(event.point) == Some(button) {
                    self.press(button)
                } else {
                    DialogResponse::default()
                }
            }
            PointerAction::Pressed(
                Button::Secondary
                | Button::Middle
                | Button::Back
                | Button::Forward
                | Button::Other(_),
            )
            | PointerAction::Released(
                Button::Secondary
                | Button::Middle
                | Button::Back
                | Button::Forward
                | Button::Other(_),
            )
            | PointerAction::Moved
            | PointerAction::Left => DialogResponse::default(),
        }
    }

    fn touch(
        &mut self,
        event: &TouchEvent,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> DialogResponse {
        match event.phase {
            TouchPhase::Started => {
                if self.touch_pressed.is_none() {
                    self.touch_pressed = self
                        .draw(theme, size, measure)
                        .control_at(event.point)
                        .map(|button| (event.finger, button));
                }
                DialogResponse::default()
            }
            TouchPhase::Ended => {
                let Some((finger, button)) = self.touch_pressed else {
                    return DialogResponse::default();
                };
                if finger != event.finger {
                    return DialogResponse::default();
                }
                self.touch_pressed = None;
                if self.draw(theme, size, measure).control_at(event.point) == Some(button) {
                    self.press(button)
                } else {
                    DialogResponse::default()
                }
            }
            TouchPhase::Cancelled => {
                if self
                    .touch_pressed
                    .is_some_and(|(finger, _)| finger == event.finger)
                {
                    self.touch_pressed = None;
                }
                DialogResponse::default()
            }
            TouchPhase::Moved => DialogResponse::default(),
        }
    }

    fn key(
        &mut self,
        event: &KeyEvent,
        theme: &Theme,
        size: LogicalSize<u32>,
        measure: &dyn Measure,
    ) -> DialogResponse {
        // A held key doesn't press a button again, and a key that came down for whatever was
        // in front before the dialog doesn't act when it comes up.
        if event.state != KeyState::Pressed {
            return DialogResponse::default();
        }
        let chord = event.modifiers.control || event.modifiers.alt || event.modifiers.meta;
        if chord {
            return DialogResponse::default();
        }
        let movement = match &event.key {
            Key::Named(NamedKey::Escape) => return self.press(CANCEL_BUTTON),
            Key::Named(NamedKey::Enter | NamedKey::Space) => {
                // A dialog too small to show its buttons has none to press.
                return if self.fits(theme, size, measure) {
                    self.press(self.focused())
                } else {
                    DialogResponse::default()
                };
            }
            Key::Named(NamedKey::Tab) => FocusMove::Toggle,
            Key::Named(NamedKey::ArrowLeft) => FocusMove::Button(CANCEL_BUTTON),
            Key::Named(NamedKey::ArrowRight) => FocusMove::Button(CONFIRM_BUTTON),
            Key::Named(_) | Key::Character(_) | Key::Other => return DialogResponse::default(),
        };
        // A dialog too small to show its buttons has no focus to move.
        if self.fits(theme, size, measure) {
            self.move_focus(movement)
        } else {
            DialogResponse::default()
        }
    }

    /// Acts on `button`: OK and Cancel dismiss the messages shown, and a confirm's buttons
    /// answer it.
    fn press(&mut self, button: ControlId) -> DialogResponse {
        let Some(front) = self.queue.front() else {
            return DialogResponse::default();
        };
        let answered = match front {
            Queued::Message(_) => {
                let shown = self.messages_shown().len();
                self.queue.drain(..shown);
                None
            }
            Queued::Confirm { id, .. } => {
                let answer = if button == CONFIRM_BUTTON {
                    Answer::Confirmed
                } else {
                    Answer::Cancelled
                };
                let id = *id;
                self.queue.pop_front();
                Some(Answered { id, answer })
            }
        };
        self.focus = None;
        self.pressed = None;
        self.touch_pressed = None;
        DialogResponse {
            redraw: true,
            answered,
        }
    }

    /// Moves focus between a confirm's two buttons, returning no redraw if it didn't move.
    fn move_focus(&mut self, movement: FocusMove) -> DialogResponse {
        let Some(Queued::Confirm { .. }) = self.queue.front() else {
            return DialogResponse::default();
        };
        let current = self.focused();
        let next = match movement {
            FocusMove::Toggle => {
                if current == CONFIRM_BUTTON {
                    CANCEL_BUTTON
                } else {
                    CONFIRM_BUTTON
                }
            }
            FocusMove::Button(button) => button,
        };
        if next == current {
            return DialogResponse::default();
        }
        self.focus = Some(next);
        DialogResponse {
            redraw: true,
            answered: None,
        }
    }

    /// The button with focus in the dialog shown.
    fn focused(&self) -> ControlId {
        if let Some(focus) = self.focus {
            return focus;
        }
        match self.queue.front() {
            Some(Queued::Confirm { confirm, .. }) => match confirm.style {
                ConfirmStyle::Normal => CONFIRM_BUTTON,
                ConfirmStyle::Destructive => CANCEL_BUTTON,
            },
            Some(Queued::Message(_)) | None => OK_BUTTON,
        }
    }

    /// The messages in a row at the front of the queue, up to [`Self::MAX_SHOWN`].
    fn messages_shown(&self) -> Vec<Tree> {
        self.queue
            .iter()
            .map_while(|queued| match queued {
                Queued::Message(text) => Some(Widget::text(text.clone())),
                Queued::Confirm { .. } => None,
            })
            .take(Self::MAX_SHOWN)
            .collect()
    }
}

/// Checks that `text` has 1 to `max` characters, isn't blank and holds no control character.
fn check(text: &str, part: DialogPart, max: usize) -> Result<(), DialogError> {
    if text.chars().any(char::is_control) {
        return Err(DialogError::Control(part));
    }
    if text.trim().is_empty() {
        return Err(DialogError::Empty(part));
    }
    if text.chars().count() > max {
        return Err(DialogError::TooLong { part, max });
    }
    Ok(())
}

/// A widget tree of a dialog, whose buttons send the control they stand for.
type Tree = Widget<'static, ControlId>;

/// A button: its control, its label and how it looks.
type ButtonSpec<'a> = (ControlId, &'a str, ButtonKind);

/// The content, buttons and focused button of the dialog currently shown.
struct DialogContent<'a> {
    content: Vec<Tree>,
    buttons: Vec<ButtonSpec<'a>>,
    focused: ControlId,
}

/// The title and detail of `confirm`, and its buttons: Cancel, then the confirm button at the
/// right.
fn confirm_content(confirm: &Confirm) -> (Vec<Tree>, Vec<ButtonSpec<'_>>) {
    let mut content = vec![Widget::styled(confirm.title.clone(), TextStyle::Heading)];
    if !confirm.detail.is_empty() {
        content.push(Widget::text(confirm.detail.clone()));
    }
    let kind = match confirm.style {
        ConfirmStyle::Normal => ButtonKind::Primary,
        ConfirmStyle::Destructive => ButtonKind::Destructive,
    };
    let buttons = vec![
        (
            CANCEL_BUTTON,
            confirm.cancel.as_str(),
            ButtonKind::Secondary,
        ),
        (CONFIRM_BUTTON, confirm.action.as_str(), kind),
    ];
    (content, buttons)
}

fn button_widgets(buttons: &[ButtonSpec<'_>]) -> Vec<Tree> {
    buttons
        .iter()
        .map(|&(id, label, kind)| {
            Widget::Button(achart_ui::Button {
                key: key_of(id),
                label: label.to_owned().into(),
                icon: achart_ui::ButtonIcon::None,
                kind,
                on_press: Some(id),
            })
        })
        .collect()
}

fn stack(axis: achart_ui::Axis, children: Vec<Tree>) -> Tree {
    Widget::Stack(Stack {
        axis,
        gap: Gap::Medium,
        padding: Gap::None,
        children,
    })
}

/// Lays out `dialog` centred in a window of `size` over the scrim. A window too small for it
/// shows a note and no controls.
fn lay_out(
    theme: &Theme,
    measure: &dyn Measure,
    size: LogicalSize<u32>,
    dialog: DialogContent<'_>,
) -> Screen {
    let margin = theme.length(LengthToken::LargeSpace);
    let padding = margin;
    let gap = theme.length(LengthToken::MediumSpace);
    // Window sizes are far below where `f32` loses whole pixels.
    #[expect(clippy::cast_precision_loss, reason = "window sizes fit in f32")]
    let window = Rect {
        x: 0.0,
        y: 0.0,
        width: size.width as f32,
        height: size.height as f32,
    };
    let width = (window.width - 2.0 * margin).max(0.0).min(MAX_WIDTH);
    let inner_width = (width - 2.0 * padding).max(0.0);
    let body = lay(
        theme,
        measure,
        &stack(achart_ui::Axis::Column, dialog.content),
        inner_width,
        None,
    );
    let buttons = lay_buttons(theme, measure, &dialog.buttons, inner_width, dialog.focused);
    let height = body.height + gap + buttons.height + 2.0 * padding;
    let mut commands = vec![fill(window, ColorToken::Scrim)];
    if body.overflows || buttons.overflows || height > window.height - 2.0 * margin {
        return too_small_screen(theme, measure, commands, window, margin);
    }
    let card = Rect {
        x: ((window.width - width) / 2.0).floor(),
        y: ((window.height - height) / 2.0).floor(),
        width,
        height,
    };
    commands.extend(raised_panel(theme, card));
    let at = (card.x + padding, card.y + padding);
    commands.extend(translated(body.commands, at.0, at.1));
    let buttons = shift(buttons, at.0, at.1 + body.height + gap);
    commands.extend(buttons.commands);
    raise(&mut commands, Theme::RAISED_STEP);
    let controls = buttons
        .controls
        .into_iter()
        .map(|(id, rect)| HitShape {
            target: Target::Control(id),
            shape: Shape::Rect(rect),
        })
        .collect();
    Screen {
        commands,
        controls,
        max_scroll: 0.0,
        items: Vec::new(),
        stops: Vec::new(),
        question_scroll: None,
        log: None,
        field: None,
        frame: Span {
            top: card.y,
            height: card.height,
        },
    }
}

/// Lays out `buttons` at the right edge of `width`: side by side when they fit, or stacked in a
/// column when a horizontal row overflows `width` (such as under a large text scale or long
/// button labels).
fn lay_buttons(
    theme: &Theme,
    measure: &dyn Measure,
    buttons: &[ButtonSpec<'_>],
    width: f32,
    focused: ControlId,
) -> Laid {
    let row = stack(achart_ui::Axis::Row, button_widgets(buttons));
    let laid = lay(theme, measure, &row, width, Some(focused));
    if laid.overflows {
        stack_buttons(theme, measure, buttons, width, focused)
    } else {
        align_right(laid, width)
    }
}

/// Lays each button out in its own row so a single button wider than `width` still overflows,
/// aligns each to the right edge of `width`, and stacks them `space.medium` apart.
fn stack_buttons(
    theme: &Theme,
    measure: &dyn Measure,
    buttons: &[ButtonSpec<'_>],
    width: f32,
    focused: ControlId,
) -> Laid {
    let gap = theme.length(LengthToken::MediumSpace);
    let mut commands = Vec::new();
    let mut controls = Vec::new();
    let mut y = 0.0;
    let mut overflows = false;
    for (i, &spec) in buttons.iter().enumerate() {
        if i > 0 {
            y += gap;
        }
        let one = stack(achart_ui::Axis::Row, button_widgets(&[spec]));
        let laid = align_right(lay(theme, measure, &one, width, Some(focused)), width);
        overflows |= laid.overflows;
        let placed = shift(laid, 0.0, y);
        commands.extend(placed.commands);
        controls.extend(placed.controls);
        y += placed.height;
    }
    Laid {
        commands,
        controls,
        height: y,
        overflows,
    }
}

/// Shifts `laid` right so its rightmost control meets `width`.
fn align_right(laid: Laid, width: f32) -> Laid {
    let used = laid
        .controls
        .iter()
        .map(|(_, rect)| rect.x + rect.width)
        .fold(0.0, f32::max);
    shift(laid, (width - used).max(0.0), 0.0)
}

/// Moves `laid` by `dx` and `dy`.
fn shift(laid: Laid, dx: f32, dy: f32) -> Laid {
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

/// The note asking for a larger window, on the dialog's surface over `commands`'s scrim so it keeps
/// its contrast in light mode too, with no controls to hit.
fn too_small_screen(
    theme: &Theme,
    measure: &dyn Measure,
    mut commands: Vec<achart_draw::Command>,
    window: Rect,
    margin: f32,
) -> Screen {
    let note = lay(theme, measure, &Widget::text(TOO_SMALL), ONE_LINE, None);
    let card = Rect {
        x: 0.0,
        y: 0.0,
        width: window.width,
        height: (note.height + 2.0 * margin).min(window.height),
    };
    let top = ((card.height - note.height) / 2.0).max(0.0);
    commands.extend(raised_panel(theme, card));
    commands.extend(translated(note.commands, margin, top));
    raise(&mut commands, Theme::RAISED_STEP);
    Screen {
        commands,
        controls: Vec::new(),
        max_scroll: 0.0,
        items: Vec::new(),
        stops: Vec::new(),
        question_scroll: None,
        log: None,
        field: None,
        frame: Span {
            top: card.y,
            height: card.height,
        },
    }
}

/// A tree laid out with its top left corner at (0, 0).
struct Laid {
    commands: Vec<achart_draw::Command>,
    controls: Vec<(ControlId, Rect)>,
    height: f32,
    /// Whether a control reaches past the width, as buttons wider than it do.
    overflows: bool,
}

/// How far past the width a control may reach before it counts as not fitting, for the
/// rounding of a layout's sums.
const SLACK: f32 = 0.01;

/// Lays `tree` out `width` pixels wide, with focus on `focused` if any.
fn lay(
    theme: &Theme,
    measure: &dyn Measure,
    tree: &Tree,
    width: f32,
    focused: Option<ControlId>,
) -> Laid {
    let lengths = Lengths::from_theme(theme);
    // The tree sits `width.focus` inside its area, for the focus ring around a button.
    let ring = lengths.length(LengthToken::FocusWidth).max(0.0);
    let mut ui = Ui::new();
    ui.set_semantic_tree(true);
    ui.set_focus(focused.map(key_of));
    let area = Area {
        width: width + ring + ring,
        height: 0.0,
        focused: true,
    };
    let frame = ui.view(tree, area, &lengths, measure);
    let root = frame
        .semantic
        .as_ref()
        .and_then(|root| root.children.first());
    let mut laid = Laid {
        commands: translated(frame.commands, -ring, -ring),
        controls: Vec::new(),
        height: root.map_or(0.0, |node| node.rect.height),
        overflows: false,
    };
    if let Some(node) = root {
        visit(node, &mut |node| {
            laid.overflows |= node.rect.x + node.rect.width - ring > width + SLACK;
            let id = [OK_BUTTON, CANCEL_BUTTON, CONFIRM_BUTTON]
                .into_iter()
                .find(|&id| node.role == Role::Button && key_of(id).0 == node.id);
            if let Some(id) = id {
                let rect = Rect {
                    x: node.rect.x - ring,
                    y: node.rect.y - ring,
                    ..node.rect
                };
                laid.controls.push((id, rect));
            }
        });
    }
    laid
}

/// The key of the button for `id`.
fn key_of(id: ControlId) -> achart_ui::Key {
    achart_ui::Key::named("dialog").child(id.0)
}

#[cfg(test)]
mod tests;
