//! A card of widgets that opens beside something the user pressed, such as a colour picker below
//! its field.

use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyState, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchEvent, TouchPhase, WheelEvent,
};
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, LengthToken, Lengths, Theme};
use achart_draw::{Command, Point, Rect, raise};

use crate::draw::shapes::{Opener, inset, painted, raised_ground};
use crate::draw::{place_axis, popover_gap, segments};
use crate::layout::{Ctx, wants};
use crate::ui::{Area, Popover, Response, Roles, TextArea, Ui};
use crate::widget::{Gap, Widget};

/// A card of widgets beside something the user pressed. It takes every event while it is open, so
/// focus stays inside it, and says when to close it: on Escape or a press outside.
///
/// A [`Widget::Divider`] directly in its outer column runs from edge to edge of the card. One further
/// inside, such as in a [`Scroll`](crate::Scroll), keeps to its own column.
///
/// The view keeps a `Card` for as long as it is open and draws it last, with
/// [`view`](Self::view), over everything else. All its places are in the view's pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    ui: Ui,
    /// Where the last call to [`view`](Self::view) drew it.
    rect: Option<Rect>,
    /// Where its widgets' top left corner is, in the view's pixels, as x and y.
    origin: (f32, f32),
    /// The step of the ladder of surfaces its view is drawn on.
    view_step: u8,
}

/// Where a [`Card`] opens, in the view's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardPlace {
    /// What the user pressed, which the card opens beside.
    pub anchor: Rect,
    /// The room the card stays in, such as the window.
    pub room: Rect,
}

/// What a [`Card`] draws.
#[derive(Clone, Debug, PartialEq)]
pub struct CardFrame {
    /// Where the card is.
    pub rect: Rect,
    /// The card with its shadow, for the view to draw after everything else in its own list. They
    /// are raised already: with the view's own step added they are on [`Theme::RAISED_STEP`].
    ///
    /// [`Theme::RAISED_STEP`]: achart_draw::theme::Theme::RAISED_STEP
    pub commands: Vec<Command>,
    /// The focused text field and its caret.
    pub text_area: Option<TextArea>,
}

/// What an event did to a [`Card`].
#[derive(Clone, Debug, PartialEq)]
pub struct CardResponse<M> {
    /// The widgets' messages and the cursor. The card uses every event.
    pub response: Response<M>,
    /// Why the view should close the card, if it should.
    pub closed: Option<CardClosed>,
}

/// Why a [`Card`] closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardClosed {
    /// The user pressed Escape, and no widget used it.
    Escape,
    /// The user pressed outside it. The press does nothing else.
    Outside,
}

impl Card {
    /// A card with nothing focused.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the step of the ladder of surfaces the view that draws the card is on: 0 for a window's
    /// background, which a new card starts with, 1 for a docked panel, whose plugin gets it with each
    /// View. The card is on the surface of everything that floats, whichever view it opens from.
    pub const fn set_view_step(&mut self, step: u8) {
        self.view_step = step;
    }

    /// The state of the card's widgets, such as which has focus.
    #[must_use]
    pub const fn ui(&self) -> &Ui {
        &self.ui
    }

    /// The state of the card's widgets, to change it, such as to give one focus when the card
    /// opens.
    pub const fn ui_mut(&mut self) -> &mut Ui {
        &mut self.ui
    }

    /// Draws the card with `content` in it, as wide as that asks to be: below the anchor, or above
    /// it when it doesn't fit below, and inside the room. A card taller than the room starts at its
    /// top and runs past its bottom, so put a long content in a [`Scroll`](crate::Scroll).
    pub fn view<M>(
        &mut self,
        content: &Widget<'_, M>,
        place: CardPlace,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> CardFrame {
        let CardPlace { anchor, room } = place;
        let (asked, gap, edge) = self.sizes(content, lengths, measure);
        let inner = asked.min(room.width - 2.0 * edge).max(0.0);
        let area = Area {
            width: inner,
            height: room.height,
            focused: true,
        };
        let mut dividers = Vec::new();
        let on = (lengths, measure);
        let mut frame = self.ui.view_with(content, area, on, Some(&mut dividers));
        let (width, height) = (inner + 2.0 * edge, frame.height + 2.0 * edge);
        let rect = beside(anchor, room, (width, height), gap);
        self.rect = Some(rect);
        self.origin = (rect.x + edge, rect.y + edge);
        let offset = Point::new(self.origin.0, self.origin.1);
        // A dropdown's list may leave the card, but not the room, which is known only now.
        self.ui.set_popover_bounds(Some(Rect {
            x: room.x - offset.x,
            y: room.y - offset.y,
            ..room
        }));
        if frame.popover.is_some() {
            frame = self.ui.view_with(content, area, on, Some(&mut dividers));
        }
        let measures = crate::measures::Measures::default();
        let ctx = Ctx::with_roles(lengths, measure, &measures, Roles::default());
        for middle in &mut dividers {
            *middle += offset.y;
        }
        let mut commands = ground(ctx, rect, place, &dividers);
        commands.push(Command::Clip {
            offset,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: inner,
                height: frame.height,
            },
            commands: frame.commands,
        });
        let list = frame.popover.map(|popover| list_over(ctx, offset, popover));
        commands.extend(list);
        raise(
            &mut commands,
            Theme::RAISED_STEP.saturating_sub(self.view_step),
        );
        let placed = |rect: Rect| Rect {
            x: rect.x + offset.x,
            y: rect.y + offset.y,
            ..rect
        };
        CardFrame {
            rect,
            commands,
            text_area: frame.text_area.map(|area| TextArea {
                field: placed(area.field),
                caret: placed(area.caret),
            }),
        }
    }

    /// How wide `content` asks to be, the gap between the card and what it opens from, and the
    /// space between the card's edge and its widgets.
    fn sizes<M>(
        &mut self,
        content: &Widget<'_, M>,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> (f32, f32, f32) {
        let mut measures = core::mem::take(&mut self.ui.measures);
        measures.begin(lengths, measure);
        let ctx = Ctx::with_roles(lengths, measure, &measures, self.ui.roles);
        // The widgets keep room for a focus ring round them, which lies in the padding.
        let ring = ctx.ring();
        let asked = wants(ctx, content).width + 2.0 * ring;
        let edge = 1.5 * ctx.space(Gap::Medium) - ring;
        let gap = popover_gap(ctx);
        self.ui.measures = measures;
        (asked, gap, edge)
    }

    /// Handles a pointer, wheel, key or touch event in the view's pixels.
    pub fn input<M: Clone>(
        &mut self,
        content: &Widget<'_, M>,
        event: &Input,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> CardResponse<M> {
        let is_pointed = !matches!(event, Input::Key(_));
        if is_pointed && self.rect.is_none() {
            // Nothing is drawn yet, so the event can't be meant for any place in the card.
            let mut response = Response::unused(crate::Cursor::Arrow);
            response.used = true;
            return CardResponse {
                response,
                closed: None,
            };
        }
        if self.is_press_outside(event) {
            let mut response = Response::unused(crate::Cursor::Arrow);
            response.used = true;
            response.redraw = true;
            return CardResponse {
                response,
                closed: Some(CardClosed::Outside),
            };
        }
        let event = self.inside(event);
        let mut response = self.ui.input(content, &event, lengths, measure);
        let escape = matches!(&event, Input::Key(key)
            if key.key == KeyName::Named(NamedKey::Escape) && key.state == KeyState::Pressed);
        let closed = (escape && !response.used).then_some(CardClosed::Escape);
        response.used = true;
        response.redraw |= closed.is_some();
        CardResponse { response, closed }
    }

    /// Handles an event of the input method.
    pub fn text<M: Clone>(
        &mut self,
        content: &Widget<'_, M>,
        event: &TextEvent,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Response<M> {
        self.ui.text(content, event, lengths, measure)
    }

    /// Whether `event` presses outside the card, and not on a list open from it.
    fn is_press_outside(&self, event: &Input) -> bool {
        let point = match event {
            Input::Pointer(PointerEvent {
                action: PointerAction::Pressed(MouseButton::Primary | MouseButton::Secondary),
                point,
                ..
            })
            | Input::Touch(TouchEvent {
                phase: TouchPhase::Started,
                point,
                ..
            }) => *point,
            Input::Pointer(_) | Input::Touch(_) | Input::Wheel(_) | Input::Key(_) => return false,
        };
        self.ui.open.is_none()
            && !self
                .rect
                .is_some_and(|rect| crate::input::contains(rect, point))
    }

    /// `event` in the widgets' own pixels.
    fn inside(&self, event: &Input) -> Input {
        let at = |point: Point| Point::new(point.x - self.origin.0, point.y - self.origin.1);
        match event {
            Input::Pointer(event) => Input::Pointer(PointerEvent {
                point: at(event.point),
                ..*event
            }),
            Input::Wheel(event) => Input::Wheel(WheelEvent {
                point: at(event.point),
                ..*event
            }),
            Input::Touch(event) => Input::Touch(TouchEvent {
                point: at(event.point),
                ..*event
            }),
            Input::Key(event) => Input::Key(event.clone()),
        }
    }
}

/// What lies under the widgets of a card in `rect`, with a line from edge to edge at each of
/// `dividers`, its pixels down the view.
fn ground(ctx: Ctx<'_>, rect: Rect, place: CardPlace, dividers: &[f32]) -> Vec<Command> {
    // The card has the focus while it is open, so its anchor shows no ring.
    let opener = Opener {
        rect: place.anchor,
        ring: 0.0,
        clip: place.room,
    };
    let mut commands = raised_ground(ctx, rect, Some(opener));
    let Rect { x, width, .. } = painted(ctx, rect);
    commands.extend(dividers.iter().map(|&y| {
        let line = [Point::new(x, y), Point::new(x + width, y)];
        segments(ColorToken::Divider, vec![line])
    }));
    commands
}

/// The open list `popover` of a card whose widgets start at `offset`, with room for its shadow.
fn list_over(ctx: Ctx<'_>, offset: Point, popover: Popover) -> Command {
    // The shadow reaches past the list by its offset and its blur at most, and a pixel more.
    let reach = ctx.length(LengthToken::ShadowOffset) + ctx.length(LengthToken::ShadowBlur) + 1.0;
    Command::Clip {
        offset,
        rect: inset(popover.rect, -reach),
        commands: popover.commands,
    }
}

/// Where a card of `width` and `height` goes in `room`: `gap` below `anchor` from its left edge, or
/// above it or from its right edge when it doesn't fit.
fn beside(anchor: Rect, room: Rect, (width, height): (f32, f32), gap: f32) -> Rect {
    Rect {
        x: place_axis(
            (anchor.x, anchor.x + anchor.width - width),
            width,
            (room.x, room.x + room.width),
        ),
        y: place_axis(
            (anchor.y + anchor.height + gap, anchor.y - gap - height),
            height,
            (room.y, room.y + room.height),
        ),
        width,
        height,
    }
}
