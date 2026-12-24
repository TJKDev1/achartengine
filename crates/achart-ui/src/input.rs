//! Turning input events into the panel's messages: hit-testing, focus, the keyboard and the
//! input method's events.
//!
//! A press focuses the widget under it, and a button, checkbox or swatch acts on the release
//! over the widget it was pressed on. Tab and Shift+Tab move focus through the widgets that
//! take it, in tree order, and wrap around at the ends. Each event is handled from the tree
//! and the state alone, so the same events give the same messages on every machine.

use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyEvent, KeyState, NamedKey, PointerAction,
    PointerEvent, TextEvent, TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::text::Measure;
use achart_draw::theme::Lengths;
use achart_draw::{Point, Rect};

use crate::Key;
use crate::draw::{menu_item_height, menu_popover_rect, popover_rect, popover_rows};
use crate::edit::{self, Caret, replace};
use crate::history::{EditKind, Snapshot};
use crate::layout::{
    Ctx, FieldPart, Laid, Part, clamp_column_width, fits, float, min_column_width,
};
use crate::number;
use crate::state::Preedit;
use crate::ui::{
    Cursor, Hover, MenuAnchor, Open, PendingTouch, Resize, Response, Spot, Touch, TouchMode, Ui,
    field_box,
};
use crate::widget::{Choices, Menu, MenuAction, MenuItem, MenuTrigger, NumberField, Table, Widget};

/// Pixels a finger must travel before a touch inside an overflowing list, table or scroll area
/// switches from a pending press to drag-scrolling (or horizontal text selection on a field).
const TOUCH_SCROLL_THRESHOLD: f32 = 8.0;
/// Pixels on each side of a resizable table column's right edge that catch pointer and touch
/// drags, capped on each side at a quarter of that side's column width.
const RESIZE_HANDLE_HALF: f32 = 4.0;

impl Ui {
    /// Handles a pointer, wheel, key or touch event in the panel's pixels, laying `root` out as
    /// the last [`view`](Self::view) did, and returns the messages it sent.
    pub fn input<M: Clone>(
        &mut self,
        root: &Widget<'_, M>,
        event: &Input,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Response<M> {
        self.dispatch(root, lengths, measure, |dispatch| match event {
            Input::Pointer(pointer) => dispatch.pointer(pointer),
            Input::Wheel(wheel) => dispatch.wheel(wheel),
            Input::Key(key) => dispatch.key(key),
            Input::Touch(touch) => dispatch.touch(touch),
        })
    }

    /// Handles an event of the input method (ADR 0009): focus gained or lost, which the host
    /// sends when the panel gains or loses keyboard focus, and text being composed or committed
    /// in the focused field.
    pub fn text<M: Clone>(
        &mut self,
        root: &Widget<'_, M>,
        event: &TextEvent,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Response<M> {
        self.dispatch(root, lengths, measure, |dispatch| dispatch.text(event))
    }

    /// Lays `root` out and hands one event to `handle`, with the measures taken out of `self`
    /// for the time so layout can read them while the event changes the rest.
    fn dispatch<M: Clone>(
        &mut self,
        root: &Widget<'_, M>,
        lengths: &Lengths,
        measure: &dyn Measure,
        handle: impl FnOnce(&mut Dispatch<'_, '_, '_, '_, M>),
    ) -> Response<M> {
        let mut measures = core::mem::take(&mut self.measures);
        measures.begin(lengths, measure);
        let ctx =
            Ctx::with_roles(lengths, measure, &measures, self.roles).with_compact(self.compact);
        let laid = self.lay_out(ctx, root);
        let mut dispatch = Dispatch::new(self, ctx, &laid);
        handle(&mut dispatch);
        let response = dispatch.finish();
        self.measures = measures;
        response
    }
}

/// One event being handled: the `Ui`, the tree laid out, and the response so far.
struct Dispatch<'u, 'l, 'w, 'c, M> {
    ui: &'u mut Ui,
    ctx: Ctx<'c>,
    laid: &'l Laid<'w, M>,
    out: Response<M>,
}

impl<'l, 'w, M: Clone> Dispatch<'_, 'l, 'w, '_, M> {
    fn new<'u, 'c>(
        ui: &'u mut Ui,
        ctx: Ctx<'c>,
        laid: &'l Laid<'w, M>,
    ) -> Dispatch<'u, 'l, 'w, 'c, M> {
        let out = Response::unused(ui.cursor);
        Dispatch { ui, ctx, laid, out }
    }

    fn finish(mut self) -> Response<M> {
        if !self.out.messages.is_empty() {
            self.out.redraw = true;
        }
        self.ui.cursor = self.out.cursor;
        self.out
    }

    fn send(&mut self, message: M) {
        self.out.messages.push(message);
        self.out.used = true;
    }

    fn used(&mut self) {
        self.out.used = true;
        self.out.redraw = true;
    }

    fn pointer(&mut self, pointer: &PointerEvent) {
        match pointer.action {
            PointerAction::Moved => self.moved(pointer.point),
            PointerAction::Pressed(MouseButton::Primary) => {
                self.pressed(pointer.point, pointer.modifiers.shift);
            }
            PointerAction::Released(MouseButton::Primary) => self.released(pointer.point),
            PointerAction::Pressed(MouseButton::Secondary) => {
                self.secondary_pressed(pointer.point);
            }
            PointerAction::Left => self.pointer_left(),
            PointerAction::Pressed(
                MouseButton::Middle
                | MouseButton::Back
                | MouseButton::Forward
                | MouseButton::Other(_),
            )
            | PointerAction::Released(
                MouseButton::Secondary
                | MouseButton::Middle
                | MouseButton::Back
                | MouseButton::Forward
                | MouseButton::Other(_),
            ) => {
                if matches!(self.ui.open, Some(Open::Menu { .. })) {
                    self.out.used = true;
                }
            }
        }
    }

    fn pointer_left(&mut self) {
        if let Some(open @ Open::Menu { .. }) = self.ui.open {
            self.set_menu_highlight(open, None);
            self.out.cursor = Cursor::Arrow;
            return;
        }
        if self.ui.resize.is_none() {
            self.set_hover(None);
            self.out.cursor = Cursor::Arrow;
        }
    }

    /// A finger presses like the main mouse button, except inside an overflowing list, table body
    /// or scroll area where moving past [`TOUCH_SCROLL_THRESHOLD`] cancels the press and drags to
    /// scroll.
    fn touch(&mut self, touch: &TouchEvent) {
        match touch.phase {
            TouchPhase::Started => self.touch_started(touch.finger, touch.point),
            TouchPhase::Moved => self.touch_moved(touch.finger, touch.point),
            TouchPhase::Ended => self.touch_ended(touch.finger, touch.point),
            TouchPhase::Cancelled => self.touch_cancelled(touch.finger),
        }
    }

    fn touch_started(&mut self, finger: u64, point: Point) {
        if let Some(active) = &self.ui.touch {
            if active.finger != finger {
                return;
            }
            if matches!(active.mode, TouchMode::Press) {
                self.ui.pressed = None;
                self.ui.resize = None;
            }
        }
        if matches!(self.ui.open, Some(Open::Menu { .. })) {
            self.touch_started_menu(finger, point);
            return;
        }
        let targets = self.touch_scroll_targets(point);
        if targets.is_empty() {
            self.ui.touch = Some(Touch {
                finger,
                mode: TouchMode::Press,
            });
            self.pressed(point, false);
            return;
        }
        // A touch inside an overflowing area still ends any active IME composition immediately,
        // matching `pressed` even if the gesture becomes a drag-scroll.
        self.end_composing();
        let on_field_text =
            hit(self.laid, point, self.ctx.row_height()).is_some_and(|(laid, spot)| {
                laid.widget.takes_focus()
                    && matches!(
                        (laid.widget, spot),
                        (Widget::TextField(_) | Widget::NumberField(_), Spot::Text)
                    )
            });
        self.ui.touch = Some(Touch {
            finger,
            mode: TouchMode::Pending(PendingTouch {
                start: point,
                targets,
                on_field_text,
            }),
        });
        self.out.used = true;
    }

    fn touch_started_menu(&mut self, finger: u64, point: Point) {
        self.pressed(point, false);
        let mode = if self.ui.open.is_some() {
            TouchMode::Press
        } else {
            TouchMode::Ignored
        };
        self.ui.touch = Some(Touch { finger, mode });
    }

    fn touch_scroll_targets(&self, point: Point) -> Vec<Key> {
        // An open dropdown's popover and table resize handles act directly rather than scrolling.
        let on_popover = matches!(
            self.ui.open,
            Some(Open::Dropdown { key, .. }) if self.dropdown_at(key, point) != OnList::Outside
        );
        let on_resize = hit(self.laid, point, self.ctx.row_height()).is_some_and(|(laid, spot)| {
            matches!((laid.widget, spot), (Widget::Table(table), Spot::Resize(col)) if table.column_resizable(col))
        });
        if on_popover || on_resize {
            Vec::new()
        } else {
            self.scroll_targets(point)
        }
    }

    fn touch_moved(&mut self, finger: u64, point: Point) {
        let Some(active) = self.take_touch(finger) else {
            return;
        };
        let mode = match active.mode {
            TouchMode::Press => {
                self.moved(point);
                TouchMode::Press
            }
            TouchMode::Pending(pending) => self.touch_pending_moved(pending, point),
            TouchMode::Scrolling { last_y, targets } => {
                self.touch_scroll_moved(last_y, targets, point)
            }
            TouchMode::Ignored => {
                self.out.used = true;
                TouchMode::Ignored
            }
        };
        self.ui.touch = Some(Touch { finger, mode });
    }

    fn touch_pending_moved(&mut self, pending: PendingTouch, point: Point) -> TouchMode {
        if !is_finite_point(point) {
            return TouchMode::Pending(pending);
        }
        self.out.used = true;
        let dx = point.x - pending.start.x;
        let dy = point.y - pending.start.y;
        if !crossed_touch_threshold(dx, dy) {
            return TouchMode::Pending(pending);
        }
        if pending.on_field_text && dx.abs() > dy.abs() {
            self.pressed(pending.start, false);
            self.moved(point);
            return TouchMode::Press;
        }
        self.begin_touch_scroll(&pending.targets, pending.start.y - point.y);
        TouchMode::Scrolling {
            last_y: point.y,
            targets: pending.targets,
        }
    }

    fn touch_scroll_moved(&mut self, last_y: f32, targets: Vec<Key>, point: Point) -> TouchMode {
        if !is_finite_point(point) {
            return TouchMode::Scrolling { last_y, targets };
        }
        self.out.used = true;
        self.scroll_by(&targets, last_y - point.y);
        TouchMode::Scrolling {
            last_y: point.y,
            targets,
        }
    }

    fn touch_ended(&mut self, finger: u64, point: Point) {
        let Some(active) = self.take_touch(finger) else {
            return;
        };
        match active.mode {
            TouchMode::Press => self.released(point),
            TouchMode::Pending(pending) => self.touch_pending_ended(&pending, point),
            TouchMode::Scrolling { .. } | TouchMode::Ignored => {
                self.out.used = true;
            }
        }
    }

    fn touch_pending_ended(&mut self, pending: &PendingTouch, point: Point) {
        if !is_finite_point(point) {
            return;
        }
        let dx = point.x - pending.start.x;
        let dy = point.y - pending.start.y;
        if crossed_touch_threshold(dx, dy) {
            if pending.on_field_text && dx.abs() > dy.abs() {
                let prior = self.ui.pressed.take();
                self.pressed(pending.start, false);
                self.moved(point);
                self.released(point);
                self.ui.pressed = prior;
            } else {
                self.out.used = true;
                self.begin_touch_scroll(&pending.targets, pending.start.y - point.y);
            }
            return;
        }
        let prior = self.ui.pressed.take();
        self.pressed(pending.start, false);
        self.released(point);
        self.ui.pressed = prior;
    }

    fn touch_cancelled(&mut self, finger: u64) {
        if let Some(active) = self.take_touch(finger)
            && matches!(active.mode, TouchMode::Press)
        {
            self.ui.pressed = None;
            if self.ui.resize.take().is_some() {
                self.out.cursor = Cursor::Arrow;
                self.out.redraw = true;
            }
        }
    }

    /// Clears hover, resets the cursor, closes any open dropdown popover, and applies the first
    /// scroll step when a pending touch enters drag-scroll.
    fn begin_touch_scroll(&mut self, targets: &[Key], delta: f32) {
        self.set_hover(None);
        self.out.cursor = Cursor::Arrow;
        if self.ui.open.take().is_some() {
            self.out.redraw = true;
        }
        self.scroll_by(targets, delta);
    }

    /// Ends composing across every field, requesting a redraw when the focused field showed
    /// preedit text.
    fn end_composing(&mut self) {
        if self
            .focused_field()
            .is_some_and(|(_, _, part)| part.preedit.is_some())
        {
            self.out.redraw = true;
        }
        self.ui.state.end_composing();
    }

    /// Takes the active touch if it belongs to `finger`.
    fn take_touch(&mut self, finger: u64) -> Option<Touch> {
        self.ui.touch.take_if(|active| active.finger == finger)
    }

    /// Overflowing scrollable widgets containing `point`, innermost first.
    fn scroll_targets(&self, point: Point) -> Vec<Key> {
        let mut path = Vec::new();
        under(self.laid, point, &mut path);
        path.into_iter()
            .rev()
            .filter(|laid| {
                if let (Widget::Table(_), Part::Table { header_height, .. }) =
                    (laid.widget, &laid.part)
                {
                    point.y >= laid.rect.y + *header_height
                } else {
                    true
                }
            })
            .filter_map(|laid| scrolls(laid, self.ctx))
            .filter(|area| area.most > 0.0)
            .map(|area| area.key)
            .collect()
    }

    /// Scrolls the innermost widget in `targets` that can move by `delta` pixels; positive moves
    /// down through the content, matching an upward finger drag.
    fn scroll_by(&mut self, targets: &[Key], delta: f32) {
        for &key in targets {
            let Some(laid) = self.laid.find(key) else {
                continue;
            };
            let Some(area) = scrolls(laid, self.ctx) else {
                continue;
            };
            let to = crate::within(area.offset + delta, 0.0, area.most);
            if self.scroll_to(area.key, area.offset, to) {
                return;
            }
        }
    }

    fn moved(&mut self, point: Point) {
        match self.ui.open {
            Some(Open::Dropdown { key, highlight }) => {
                if self.dropdown_moved(key, highlight, point) {
                    return;
                }
            }
            Some(open @ Open::Menu { .. }) => {
                self.menu_moved(open, point);
                return;
            }
            None => {}
        }
        if let Some(resize) = self.ui.resize {
            self.drag_resize(resize, point);
            return;
        }
        if let Some(key) = self.ui.pressed
            && let Some(field) = self.laid.find(key)
            && let Part::Field(part) = &field.part
        {
            let offset = Self::offset_at(field.rect, part, point);
            let anchor = self
                .ui
                .state
                .field(key)
                .map_or(part.caret.anchor, |state| state.caret.anchor);
            let caret = Caret {
                anchor,
                ..part.caret_moved(offset, false)
            };
            self.set_caret(key, caret);
            self.out.cursor = Cursor::Text;
            self.out.used = true;
            return;
        }
        self.update_hover(point);
    }

    fn update_hover(&mut self, point: Point) {
        let hit = hit(self.laid, point, self.ctx.row_height());
        let hover = hit.and_then(|(laid, spot)| laid.widget.key().map(|key| Hover { key, spot }));
        self.set_hover(hover);
        self.out.cursor = hit.map_or(Cursor::Arrow, |(laid, spot)| cursor(laid.widget, spot));
        self.out.used = hit.is_some();
    }

    fn dropdown_moved(&mut self, key: Key, highlight: usize, point: Point) -> bool {
        let row = match self.dropdown_at(key, point) {
            OnList::Outside => return false,
            OnList::Padding => {
                self.out.cursor = Cursor::Arrow;
                self.out.used = true;
                return true;
            }
            OnList::Row(row) => row,
        };
        if highlight != row {
            self.ui.open = Some(Open::Dropdown {
                key,
                highlight: row,
            });
            self.out.redraw = true;
        }
        self.out.cursor = Cursor::Hand;
        self.out.used = true;
        true
    }

    fn menu_moved(&mut self, open: Open, point: Point) {
        let Open::Menu {
            key,
            anchor,
            highlight,
            restore_focus,
        } = open
        else {
            return;
        };
        self.set_hover(None);
        self.out.used = true;
        let item = match self.menu_at(open, point) {
            OnList::Row(index) => Some(index),
            OnList::Padding | OnList::Outside => None,
        };
        let next = item.filter(|&index| {
            self.laid.find(key).is_some_and(|node| {
                matches!(
                    node.widget,
                    Widget::Menu(menu)
                        if menu.items.get(index).is_some_and(MenuItem::is_enabled)
                )
            })
        });
        if highlight != next {
            self.ui.open = Some(Open::Menu {
                key,
                anchor,
                highlight: next,
                restore_focus,
            });
            self.out.redraw = true;
        }
        self.out.cursor = if next.is_some() {
            Cursor::Hand
        } else {
            Cursor::Arrow
        };
    }

    fn drag_resize(&mut self, resize: Resize, point: Point) {
        let Some(node) = self.laid.find(resize.key) else {
            return;
        };
        let (Widget::Table(table), Part::Table { widths, .. }) = (node.widget, &node.part) else {
            return;
        };
        self.out.cursor = Cursor::ResizeLeftRight;
        self.out.used = true;
        if !point.x.is_finite() {
            return;
        }
        let min = min_column_width(self.ctx);
        let next = clamp_column_width(resize.start_width + (point.x - resize.start_x), min);
        let current = widths
            .get(resize.column)
            .copied()
            .unwrap_or(resize.start_width);
        if next.to_bits() != current.to_bits()
            && let Some(on_resize) = &table.on_resize
        {
            self.send(on_resize.message((resize.column, next)));
        }
    }

    fn secondary_pressed(&mut self, point: Point) {
        if self.ui.resize.is_some() {
            return;
        }
        if let Some(open) = self.ui.open {
            match open {
                Open::Menu { .. } => {
                    if self.menu_at(open, point) == OnList::Outside {
                        self.close_menu();
                    } else {
                        self.out.used = true;
                    }
                    return;
                }
                Open::Dropdown { .. } => {
                    self.ui.open = None;
                    self.out.redraw = true;
                }
            }
        }
        let mut path = Vec::new();
        under(self.laid, point, &mut path);
        let context = path.into_iter().rev().find_map(|laid| {
            let Widget::Menu(menu) = laid.widget else {
                return None;
            };
            (matches!(menu.trigger, MenuTrigger::Context(_)) && !menu.items.is_empty())
                .then_some(menu)
        });
        if let Some(menu) = context {
            self.end_composing();
            self.open_menu(menu, MenuAnchor::Point(point));
            self.out.cursor = Cursor::Arrow;
        }
    }

    fn pressed(&mut self, point: Point, shift: bool) {
        // A press ends composing, as a click away from the text does on every platform.
        self.end_composing();
        if self.ui.resize.take().is_some() {
            self.out.cursor = Cursor::Arrow;
            self.out.redraw = true;
        }
        if let Some(open) = self.ui.open {
            match open {
                Open::Menu { .. } => {
                    match self.menu_at(open, point) {
                        OnList::Row(index) => self.activate_menu_item(open, index),
                        OnList::Padding => self.out.used = true,
                        OnList::Outside => self.close_menu(),
                    }
                    return;
                }
                Open::Dropdown { key, .. } => {
                    match self.dropdown_at(key, point) {
                        OnList::Row(row) => {
                            self.pick(key, row);
                            return;
                        }
                        OnList::Padding => {
                            self.out.used = true;
                            return;
                        }
                        OnList::Outside => {}
                    }
                    self.ui.open = None;
                    self.out.redraw = true;
                    let hit = hit(self.laid, point, self.ctx.row_height());
                    // A press on the open dropdown itself only closes it.
                    if hit.and_then(|(laid, _)| laid.widget.key()) == Some(key) {
                        self.out.used = true;
                        return;
                    }
                }
            }
        }
        let hit = hit(self.laid, point, self.ctx.row_height());
        if let Some((laid, spot)) = hit
            && let Widget::Table(table) = laid.widget
        {
            self.press_table(laid, table, spot, point);
            return;
        }
        let target = hit.filter(|(laid, _)| laid.widget.takes_focus());
        self.move_focus(target.and_then(|(laid, _)| laid.widget.key()), false);
        let Some((laid, spot)) = target else {
            return;
        };
        self.out.cursor = cursor(laid.widget, spot);
        self.out.used = true;
        self.press(laid, spot, point, shift);
    }

    fn press_table(
        &mut self,
        laid: &'l Laid<'w, M>,
        table: &Table<'_, M>,
        spot: Spot,
        point: Point,
    ) {
        match spot {
            Spot::Resize(column) => {
                if !point.x.is_finite() {
                    return;
                }
                let Part::Table { widths, .. } = &laid.part else {
                    return;
                };
                let Some(&start_width) = widths.get(column) else {
                    return;
                };
                self.move_focus(None, false);
                self.ui.resize = Some(Resize {
                    key: table.key,
                    column,
                    start_x: point.x,
                    start_width,
                });
                self.out.cursor = Cursor::ResizeLeftRight;
                self.used();
            }
            Spot::Header(column) if table.column_sortable(column) => {
                self.move_focus(Some(table.header_key(column)), false);
                self.out.cursor = Cursor::Hand;
                self.out.used = true;
                if let Some(on_sort) = &table.on_sort {
                    self.send(on_sort.message(column));
                }
            }
            Spot::Row { index, .. } if table.on_select.is_some() => {
                self.move_focus(Some(table.key), false);
                self.out.cursor = Cursor::Hand;
                self.out.used = true;
                if let Some(on_select) = &table.on_select {
                    self.send(on_select.message(index));
                }
            }
            Spot::Whole
            | Spot::Option(_)
            | Spot::Row { .. }
            | Spot::Header(_)
            | Spot::Down
            | Spot::Up
            | Spot::Text => {
                self.move_focus(None, false);
            }
        }
    }

    /// A press on an enabled widget at `spot`.
    fn press(&mut self, laid: &'l Laid<'w, M>, spot: Spot, point: Point, shift: bool) {
        let Some(key) = laid.widget.key() else {
            return;
        };
        match (laid.widget, spot, &laid.part) {
            (Widget::TextField(_) | Widget::NumberField(_), Spot::Text, Part::Field(part)) => {
                let offset = Self::offset_at(laid.rect, part, point);
                self.set_caret(key, part.caret_moved(offset, shift));
                self.ui.state.break_run(key);
                self.ui.pressed = Some(key);
            }
            (Widget::NumberField(field), Spot::Down | Spot::Up, Part::Field(part)) => {
                let by = if spot == Spot::Up {
                    field.step
                } else {
                    -field.step
                };
                self.step(field, part, by, Step::Send);
            }
            (Widget::Segmented(choices), Spot::Option(i), _) => self.choose(choices, i),
            (Widget::List(list), Spot::Row { index, .. }, _) => {
                if let Some(on_select) = &list.on_select {
                    self.send(on_select.message(index));
                }
            }
            (Widget::Dropdown(choices), _, _) => self.toggle_open(key, choices),
            (Widget::Menu(menu), _, _) => self.open_menu(menu, MenuAnchor::Widget),
            _ => {
                self.ui.pressed = Some(key);
                self.used();
            }
        }
    }

    fn released(&mut self, point: Point) {
        if matches!(self.ui.open, Some(Open::Menu { .. })) {
            self.out.used = true;
            return;
        }
        if self.ui.resize.take().is_some() {
            self.update_hover(point);
            self.used();
            return;
        }
        let Some(key) = self.ui.pressed.take() else {
            return;
        };
        self.out.used = true;
        let over =
            hit(self.laid, point, self.ctx.row_height()).and_then(|(laid, _)| laid.widget.key());
        if over != Some(key) {
            return;
        }
        if let Some(laid) = self.laid.find(key) {
            self.click(laid.widget);
        }
    }

    /// A click or Space on a button, a checkbox or a swatch.
    fn click(&mut self, widget: &Widget<'_, M>) {
        if let Some(message) = press_message(widget) {
            self.send(message.clone());
        } else if let Widget::Checkbox(checkbox) = widget
            && let Some(on_toggle) = &checkbox.on_toggle
        {
            self.send(on_toggle.message(!checkbox.checked));
        }
    }

    fn wheel(&mut self, wheel: &WheelEvent) {
        if matches!(self.ui.open, Some(Open::Menu { .. })) {
            self.out.used = true;
            return;
        }
        let mut path = Vec::new();
        under(self.laid, wheel.point, &mut path);
        for laid in path.into_iter().rev() {
            let Some(area) = scrolls(laid, self.ctx) else {
                continue;
            };
            let dy = match wheel.delta {
                WheelDelta::Lines { y, .. } => y * area.step,
                WheelDelta::Pixels { y, .. } => y,
            };
            if self.scroll_to(
                area.key,
                area.offset,
                crate::within(area.offset - dy, 0.0, area.most),
            ) {
                self.out.used = true;
                return;
            }
        }
    }

    /// Scrolls the widget with `key` from `offset` to `to`, and says whether it moved.
    fn scroll_to(&mut self, key: Key, offset: f32, to: f32) -> bool {
        if to.total_cmp(&offset).is_eq() {
            return false;
        }
        self.ui.state.set_scroll(key, to);
        self.out.redraw = true;
        true
    }

    fn key(&mut self, event: &KeyEvent) {
        let focused = self.ui.focus.and_then(|key| find_focus(self.laid, key));
        if event.state == KeyState::Released {
            if matches!(self.ui.open, Some(Open::Menu { .. })) {
                return;
            }
            if let Some(Focused::Widget(laid)) = focused {
                self.key_up(laid, event);
            }
            return;
        }
        if let Some(open) = self.ui.open {
            match open {
                Open::Dropdown { .. } => {
                    if self.dropdown_key(event) {
                        return;
                    }
                }
                Open::Menu { .. } => match self.menu_key(event) {
                    MenuKey::Handled | MenuKey::Ignored => return,
                    MenuKey::Tab => {}
                },
            }
        }
        // While the input method composes, every key is its own, Tab included.
        if self
            .focused_field()
            .is_some_and(|(_, _, part)| part.preedit.is_some())
        {
            self.out.used = true;
            return;
        }
        // Any key outside an active preedit ends a pending post-preedit IME commit window so a
        // cancelled composition never misclassifies the next typed character as an IME commit.
        if let Some(key) = self.ui.focus
            && let Some(field) = self.ui.state.existing_field_mut(key)
        {
            field.composing = false;
        }
        let modifiers = event.modifiers;
        let plain = !(modifiers.control || modifiers.alt || modifiers.meta);
        if event.key == KeyName::Named(NamedKey::Tab) && plain {
            self.tab(modifiers.shift);
            return;
        }
        if let Some(focused) = focused {
            self.focused_key(&focused, event);
        }
    }

    /// A key coming up: the end of a number field's held arrow, which sends what it stepped to.
    fn key_up(&mut self, laid: &'l Laid<'w, M>, event: &KeyEvent) {
        let arrow = matches!(
            event.key,
            KeyName::Named(NamedKey::ArrowUp | NamedKey::ArrowDown)
        );
        if arrow && let Widget::NumberField(field) = laid.widget {
            self.out.used = true;
            self.commit_number(field);
        }
    }

    fn focused_key(&mut self, focused: &Focused<'l, 'w, M>, event: &KeyEvent) {
        let named = match &event.key {
            KeyName::Named(named) => Some(*named),
            KeyName::Character(_) | KeyName::Other => None,
        };
        // A held key repeats. Moving through options and editing text repeat; acting on a
        // button, a checkbox, a table heading or a menu button doesn't, but the key stays the
        // widget's.
        let repeat = event.state == KeyState::Repeated;
        let laid = match *focused {
            Focused::TableHeader(laid, column) => {
                self.table_header_key(laid, column, named, repeat);
                return;
            }
            Focused::Widget(laid) => laid,
        };
        match (laid.widget, named) {
            (widget, Some(NamedKey::Enter | NamedKey::Space))
                if press_message(widget).is_some()
                    || (matches!(widget, Widget::Checkbox(_))
                        && named == Some(NamedKey::Space)) =>
            {
                self.out.used = true;
                if !repeat {
                    self.click(laid.widget);
                }
            }
            (Widget::Segmented(choices), Some(NamedKey::Enter | NamedKey::Space))
                if choices.sends_shown && choices.selected < choices.options.len() =>
            {
                self.out.used = true;
                if !repeat {
                    self.choose(choices, choices.selected);
                }
            }
            (Widget::Segmented(choices), Some(named)) => self.segmented_key(choices, named),
            (
                Widget::Dropdown(choices),
                Some(NamedKey::Enter | NamedKey::Space | NamedKey::ArrowDown | NamedKey::ArrowUp),
            ) => {
                self.out.used = true;
                if !repeat {
                    self.toggle_open(choices.key, choices);
                }
            }
            (
                Widget::Menu(menu),
                Some(NamedKey::Enter | NamedKey::Space | NamedKey::ArrowDown | NamedKey::ArrowUp),
            ) if matches!(menu.trigger, MenuTrigger::Button { .. }) && !menu.items.is_empty() => {
                self.out.used = true;
                if !repeat {
                    self.open_menu(menu, MenuAnchor::Widget);
                }
            }
            (Widget::List(_) | Widget::Table(_), Some(named)) => {
                self.list_or_table_key(laid, named);
            }
            (Widget::TextField(_) | Widget::NumberField(_), _) => self.field_key(laid, event),
            _ => {}
        }
    }

    fn table_header_key(
        &mut self,
        laid: &'l Laid<'w, M>,
        column: usize,
        named: Option<NamedKey>,
        repeat: bool,
    ) {
        if !matches!(named, Some(NamedKey::Enter | NamedKey::Space)) {
            return;
        }
        self.out.used = true;
        if !repeat
            && let Widget::Table(table) = laid.widget
            && table.column_sortable(column)
            && let Some(on_sort) = &table.on_sort
        {
            self.send(on_sort.message(column));
        }
    }

    fn list_or_table_key(&mut self, laid: &'l Laid<'w, M>, named: NamedKey) {
        self.out.used |= is_list_nav_key(named);
        match laid.widget {
            Widget::List(list) => {
                let bottom = list.rows.len().checked_sub(1);
                let moved = move_in_list(list.selected, bottom, list.shown, named);
                if let (Some(row), Some(on_select)) = (moved, &list.on_select) {
                    self.send(on_select.message(row));
                    self.show_row(laid, row);
                }
            }
            Widget::Table(table) => {
                let bottom = table.rows.len().checked_sub(1);
                let moved = move_in_list(table.selected, bottom, table.shown, named);
                if let (Some(row), Some(on_select)) = (moved, &table.on_select) {
                    self.send(on_select.message(row));
                    self.show_table_row(laid, row);
                }
            }
            #[cfg(feature = "button-shortcuts")]
            Widget::ButtonWithShortcut(..) => {}
            #[cfg(feature = "decorations")]
            Widget::SwatchField(_) | Widget::Dot(_) | Widget::SwatchTile(_) => {}
            Widget::Text(_)
            | Widget::Icon(_)
            | Widget::Button(_)
            | Widget::Checkbox(_)
            | Widget::TextField(_)
            | Widget::NumberField(_)
            | Widget::Segmented(_)
            | Widget::Dropdown(_)
            | Widget::Swatch(_)
            | Widget::Menu(_)
            | Widget::Scroll(_)
            | Widget::Stack(_)
            | Widget::Grid(_)
            | Widget::Fill
            | Widget::Divider => {}
            #[cfg(feature = "row-parts")]
            Widget::KeyHint(_) => {}
        }
    }

    fn segmented_key(&mut self, choices: &Choices<'_, M>, named: NamedKey) {
        // No options: nothing to choose.
        let Some(last) = choices.options.len().checked_sub(1) else {
            return;
        };
        let to = match named {
            // None chosen is one past the end, so Left starts at the last option.
            NamedKey::ArrowLeft => choices.selected.saturating_sub(1).min(last),
            // None chosen: Right starts at the first option.
            NamedKey::ArrowRight if choices.selected > last => 0,
            NamedKey::ArrowRight => choices.selected.saturating_add(1).min(last),
            NamedKey::Home => 0,
            NamedKey::End => last,
            NamedKey::Enter
            | NamedKey::Escape
            | NamedKey::Tab
            | NamedKey::Space
            | NamedKey::Backspace
            | NamedKey::Delete
            | NamedKey::ArrowUp
            | NamedKey::ArrowDown
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::Meta
            | NamedKey::F1
            | NamedKey::F2
            | NamedKey::F3
            | NamedKey::F4
            | NamedKey::F5
            | NamedKey::F6
            | NamedKey::F7
            | NamedKey::F8
            | NamedKey::F9
            | NamedKey::F10
            | NamedKey::F11
            | NamedKey::F12
            | NamedKey::ContextMenu => return,
        };
        self.out.used = true;
        if to != choices.selected {
            self.choose(choices, to);
        }
    }

    /// A key in a focused text or number field.
    ///
    /// The field keeps every key that types, so the host's keymap, which may bind a bare letter,
    /// doesn't act on what the user is typing: a character key, whose text arrives as the input
    /// method's commit, Space, Enter, every key while the input method composes, and undo and
    /// redo (even when the stack is empty, so they never undo the graph instead). Escape, the
    /// other arrows and the keymap's chords, such as Ctrl+S, go on.
    fn field_key(&mut self, laid: &'l Laid<'w, M>, event: &KeyEvent) {
        let Part::Field(part) = &laid.part else {
            return;
        };
        if part.preedit.is_some() || types(event) {
            self.out.used = true;
            return;
        }
        if let Some(direction) = history_key(event) {
            self.undo_or_redo(laid, part, direction);
            return;
        }
        let named = match &event.key {
            KeyName::Named(named) => Some(*named),
            KeyName::Character(_) | KeyName::Other => None,
        };
        match (laid.widget, named) {
            (Widget::TextField(field), Some(NamedKey::Enter)) => {
                self.out.used = true;
                self.ui.state.break_run(field.key);
                if event.state == KeyState::Repeated {
                    return;
                }
                if let Some(message) = &field.on_submit {
                    self.send(message.clone());
                }
            }
            (Widget::NumberField(field), Some(NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                let by = if named == Some(NamedKey::ArrowUp) {
                    field.step
                } else {
                    -field.step
                };
                let step = if event.state == KeyState::Repeated {
                    Step::Keep
                } else {
                    Step::Send
                };
                self.step(field, part, by, step);
            }
            (Widget::NumberField(field), Some(NamedKey::Enter)) => {
                self.out.used = true;
                let confirms = event.state != KeyState::Repeated && self.confirms_shown(field);
                self.commit_number(field);
                if confirms && let Some(on_change) = &field.on_change {
                    self.send(on_change.message(field.value));
                }
            }
            (Widget::NumberField(field), Some(NamedKey::Escape)) => {
                let state = self.ui.state.field_mut(field.key);
                if state.draft.take().is_some() {
                    state.history.clear();
                    self.used();
                }
            }
            _ => self.edit(laid, part, event),
        }
    }

    /// Undoes or redoes one step in a focused field, keeping the shortcut even when its stack
    /// is empty.
    fn undo_or_redo(&mut self, laid: &Laid<'w, M>, part: &FieldPart, direction: HistoryDirection) {
        self.out.used = true;
        let Some(key) = laid.widget.key() else {
            return;
        };
        let current = Snapshot {
            text: part.text.clone(),
            caret: part.caret,
        };
        let history = &mut self.ui.state.field_mut(key).history;
        let restored = match direction {
            HistoryDirection::Undo => history.undo(current),
            HistoryDirection::Redo => history.redo(current),
        };
        let Some(snapshot) = restored else {
            return;
        };
        self.used();
        self.set_caret(key, snapshot.caret);
        self.set_text(laid.widget, snapshot.text);
    }

    /// Applies an edit key to a focused field's text.
    fn edit(&mut self, laid: &Laid<'w, M>, part: &FieldPart, event: &KeyEvent) {
        let Some(key) = laid.widget.key() else {
            return;
        };
        let mut caret = part.caret;
        let edited = edit::key(&part.text, &part.stops, &mut caret, event);
        if !edited.used {
            return;
        }
        self.used();
        if edited.copied.is_some() {
            self.out.copied = edited.copied;
        }
        if let Some(change) = edited.change {
            self.apply_edit(
                laid,
                part,
                Snapshot {
                    text: change.text,
                    caret,
                },
                change.kind,
            );
        } else {
            self.set_caret(key, caret);
            self.ui.state.break_run(key);
        }
    }

    /// Records a text change in the field's undo history, updates its caret and applies the
    /// new text.
    fn apply_edit(
        &mut self,
        laid: &Laid<'w, M>,
        part: &FieldPart,
        after: Snapshot,
        kind: EditKind,
    ) {
        let Some(key) = laid.widget.key() else {
            return;
        };
        if after.text == part.text {
            self.ui.state.break_run(key);
        } else {
            let before = Snapshot {
                text: part.text.clone(),
                caret: part.caret,
            };
            self.ui
                .state
                .field_mut(key)
                .history
                .record(before, &after.text, after.caret, kind);
        }
        self.set_caret(key, after.caret);
        self.set_text(laid.widget, after.text);
    }

    /// What a field's new text does: a text field sends it, and a number field keeps it until
    /// the user leaves the field or presses Enter.
    fn set_text(&mut self, widget: &Widget<'_, M>, text: String) {
        if let Widget::TextField(field) = widget
            && let Some(on_change) = &field.on_change
        {
            self.send(on_change.message(text));
        } else if let Widget::NumberField(field) = widget {
            self.ui.state.field_mut(field.key).draft = Some(text);
            self.used();
        }
    }

    /// Steps a number field from what it shows by `by`, a step up or down, and sends the
    /// result, or keeps it as the field's draft while an arrow is held.
    fn step(&mut self, field: &NumberField<'_, M>, part: &FieldPart, by: f64, step: Step) {
        self.out.used = true;
        let limits = (field.min, field.max);
        let from = number::parse(&part.text, field.step, limits).unwrap_or(field.value);
        let value = number::stepped(from, by, limits);
        let state = self.ui.state.field_mut(field.key);
        state.history.clear();
        match step {
            Step::Send => {
                state.draft = None;
                self.send_number(field, value);
            }
            Step::Keep => {
                let shown = number::format(value, field.step);
                state.draft = Some(shown);
                self.out.redraw = true;
            }
        }
    }

    /// Whether Enter sends the value a number field already holds: it shows that value, typed or
    /// not, and the field asks for it.
    fn confirms_shown(&mut self, field: &NumberField<'_, M>) -> bool {
        let draft = self.ui.state.field_mut(field.key).draft.as_deref();
        let is_value = draft.is_none_or(|draft| {
            number::parse(draft, field.step, (field.min, field.max))
                .is_some_and(|typed| typed.to_bits() == field.value.to_bits())
        });
        field.sends_shown && is_value
    }

    /// Reads what the user typed into a number field and sends it, or drops it if it isn't a
    /// number.
    fn commit_number(&mut self, field: &NumberField<'_, M>) {
        let state = self.ui.state.field_mut(field.key);
        let Some(draft) = state.draft.take() else {
            return;
        };
        state.history.break_run();
        self.out.redraw = true;
        if let Some(value) = number::parse(&draft, field.step, (field.min, field.max)) {
            if value.to_bits() != field.value.to_bits() {
                state.history.expect_text(number::format(value, field.step));
            }
            self.send_number(field, value);
        }
    }

    /// Sends a number field's new value, unless it is the value the field holds.
    fn send_number(&mut self, field: &NumberField<'_, M>, value: f64) {
        if value.to_bits() == field.value.to_bits() {
            return;
        }
        if let Some(on_change) = &field.on_change {
            self.send(on_change.message(value));
        }
    }

    fn text(&mut self, event: &TextEvent) {
        match event {
            TextEvent::FocusGained => self.used(),
            TextEvent::FocusLost => {
                if let Some(field) = self.focused_number() {
                    self.commit_number(field);
                }
                if let Some(key) = self.ui.focus {
                    self.ui.state.break_run(key);
                }
                self.ui.state.end_composing();
                if let Some(Open::Menu { restore_focus, .. }) = self.ui.open.take() {
                    self.ui.focus = restore_focus;
                }
                if self.ui.resize.take().is_some() {
                    self.out.cursor = Cursor::Arrow;
                }
                self.ui.pressed = None;
                self.ui.touch = None;
                self.used();
            }
            TextEvent::Preedit { text, cursor } => self.preedit(text, *cursor),
            TextEvent::Commit(text) => self.commit(text),
        }
    }

    /// The text being composed in the focused field. The first preedit replaces the selection,
    /// as typing would.
    fn preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) {
        let Some((laid, key, part)) = self.focused_field() else {
            return;
        };
        if part.preedit.is_none() && part.caret.has_selection() && !text.is_empty() {
            let (edited, caret) = replace(&part.text, part.caret, "");
            self.apply_edit(
                laid,
                part,
                Snapshot {
                    text: edited,
                    caret,
                },
                EditKind::PreeditSelection,
            );
        } else if part.preedit.is_none() {
            self.ui.state.break_run(key);
        }
        let composing = (!text.is_empty()).then(|| Preedit {
            text: text.into(),
            cursor,
        });
        let field = self.ui.state.field_mut(key);
        field.composing = composing.is_some() || part.preedit.is_some();
        field.preedit = composing;
        self.used();
    }

    /// Text the input method committed, in place of the focused field's selection.
    fn commit(&mut self, text: &str) {
        let Some((laid, key, part)) = self.focused_field() else {
            return;
        };
        let (edited, caret) = replace(&part.text, part.caret, text);
        let field = self.ui.state.field_mut(key);
        let was_composing = field.composing;
        field.preedit = None;
        field.composing = false;
        let kind = if was_composing {
            EditKind::ImeCommit
        } else if is_single_char(text) {
            EditKind::Insert
        } else {
            EditKind::Replace
        };
        self.used();
        self.apply_edit(
            laid,
            part,
            Snapshot {
                text: edited,
                caret,
            },
            kind,
        );
    }

    fn focused_field(&self) -> Option<(&'l Laid<'w, M>, Key, &'l FieldPart)> {
        let key = self.ui.focus?;
        let laid = self.laid.find(key)?;
        let Part::Field(part) = &laid.part else {
            return None;
        };
        Some((laid, key, part))
    }

    fn focused_number(&self) -> Option<&'w NumberField<'w, M>> {
        let laid = self.laid.find(self.ui.focus?)?;
        let Widget::NumberField(field) = laid.widget else {
            return None;
        };
        Some(field)
    }

    /// Keys for the open dropdown's list: the arrows move through it, Enter or Space picks,
    /// Escape closes it, and Tab closes it and moves on. Says whether the key was the list's.
    fn dropdown_key(&mut self, event: &KeyEvent) -> bool {
        let Some(Open::Dropdown { key, highlight }) = self.ui.open else {
            return false;
        };
        let Some(Widget::Dropdown(choices)) = self.laid.find(key).map(|laid| laid.widget) else {
            return false;
        };
        let last = choices.options.len().saturating_sub(1);
        let KeyName::Named(named) = event.key else {
            return false;
        };
        let highlight = match named {
            NamedKey::ArrowDown => highlight.saturating_add(1).min(last),
            NamedKey::ArrowUp => highlight.saturating_sub(1).min(last),
            NamedKey::Home => 0,
            NamedKey::End => last,
            NamedKey::Enter | NamedKey::Space => {
                if event.state == KeyState::Pressed {
                    self.pick(key, highlight);
                }
                return true;
            }
            NamedKey::Escape => {
                self.ui.open = None;
                self.used();
                return true;
            }
            NamedKey::Tab => {
                self.ui.open = None;
                self.out.redraw = true;
                return false;
            }
            NamedKey::Backspace
            | NamedKey::Delete
            | NamedKey::ArrowLeft
            | NamedKey::ArrowRight
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::Meta
            | NamedKey::F1
            | NamedKey::F2
            | NamedKey::F3
            | NamedKey::F4
            | NamedKey::F5
            | NamedKey::F6
            | NamedKey::F7
            | NamedKey::F8
            | NamedKey::F9
            | NamedKey::F10
            | NamedKey::F11
            | NamedKey::F12
            | NamedKey::ContextMenu => return false,
        };
        self.ui.open = Some(Open::Dropdown { key, highlight });
        self.used();
        true
    }

    /// Keys for an open menu popover: arrows/Home/End move across enabled items, Enter/Space
    /// activates, Escape closes and restores focus, and plain Tab closes and advances focus.
    fn menu_key(&mut self, event: &KeyEvent) -> MenuKey {
        let Some(open @ Open::Menu { key, highlight, .. }) = self.ui.open else {
            return MenuKey::Ignored;
        };
        let Some(Widget::Menu(menu)) = self.laid.find(key).map(|laid| laid.widget) else {
            return MenuKey::Ignored;
        };
        let KeyName::Named(named) = event.key else {
            return MenuKey::Ignored;
        };
        match menu_key_action(menu, highlight, named) {
            MenuKeyAction::Highlight(next) => {
                self.set_menu_highlight(open, next);
                MenuKey::Handled
            }
            MenuKeyAction::Activate => {
                self.out.used = true;
                if event.state == KeyState::Pressed
                    && let Some(index) = highlight
                {
                    self.activate_menu_item(open, index);
                }
                MenuKey::Handled
            }
            MenuKeyAction::Close => {
                self.close_menu();
                MenuKey::Handled
            }
            MenuKeyAction::Tab
                if !(event.modifiers.control || event.modifiers.alt || event.modifiers.meta) =>
            {
                self.close_menu();
                MenuKey::Tab
            }
            MenuKeyAction::Tab | MenuKeyAction::Ignored => MenuKey::Ignored,
        }
    }

    fn set_menu_highlight(&mut self, open: Open, next: Option<usize>) {
        self.out.used = true;
        let Open::Menu {
            key,
            anchor,
            highlight,
            restore_focus,
        } = open
        else {
            return;
        };
        if highlight != next {
            self.ui.open = Some(Open::Menu {
                key,
                anchor,
                highlight: next,
                restore_focus,
            });
            self.out.redraw = true;
        }
    }

    /// Picks option `row` of the open dropdown with `key`, and closes it.
    fn pick(&mut self, key: Key, row: usize) {
        self.ui.open = None;
        self.used();
        if let Some(Widget::Dropdown(choices)) = self.laid.find(key).map(|laid| laid.widget) {
            self.choose(choices, row);
        }
    }

    /// Chooses `option`, unless it is already chosen and `choices` doesn't send that.
    fn choose(&mut self, choices: &Choices<'_, M>, option: usize) {
        let is_no_change = option == choices.selected && !choices.sends_shown;
        if option >= choices.options.len() || is_no_change {
            return;
        }
        if let Some(on_select) = &choices.on_select {
            self.send(on_select.message(option));
        }
    }

    fn toggle_open(&mut self, key: Key, choices: &Choices<'_, M>) {
        self.ui.open = match self.ui.open {
            Some(_) => None,
            None => Some(Open::Dropdown {
                key,
                highlight: choices
                    .selected
                    .min(choices.options.len().saturating_sub(1)),
            }),
        };
        self.used();
    }

    fn open_menu(&mut self, menu: &Menu<'_, M>, anchor: MenuAnchor) {
        if menu.items.is_empty() {
            return;
        }
        let restore_focus = match &menu.trigger {
            MenuTrigger::Button { .. } => Some(menu.key),
            MenuTrigger::Context(_) => self.ui.focus,
        };
        self.move_focus(Some(menu.key), false);
        self.set_hover(None);
        self.ui.pressed = None;
        if self.ui.resize.take().is_some() {
            self.out.cursor = Cursor::Arrow;
        }
        self.ui.touch = None;
        self.ui.open = Some(Open::Menu {
            key: menu.key,
            anchor,
            highlight: menu.first_enabled(),
            restore_focus,
        });
        self.used();
    }

    fn close_menu(&mut self) {
        let Some(Open::Menu { restore_focus, .. }) = self.ui.open.take() else {
            return;
        };
        self.ui.focus = restore_focus;
        self.used();
    }

    fn activate_menu_item(&mut self, open: Open, index: usize) {
        self.out.used = true;
        let Some(Widget::Menu(menu)) = self.laid.find(open.key()).map(|laid| laid.widget) else {
            return;
        };
        if let Some(MenuItem::Action(MenuAction {
            on_select: Some(message),
            ..
        })) = menu.items.get(index)
        {
            self.close_menu();
            self.send(message.clone());
        }
    }

    /// What `point` is on of the list of the open dropdown with `key`.
    fn dropdown_at(&self, key: Key, point: Point) -> OnList {
        let Some(laid) = self.laid.find(key) else {
            return OnList::Outside;
        };
        let Widget::Dropdown(choices) = laid.widget else {
            return OnList::Outside;
        };
        let count = choices.options.len();
        let rect = popover_rect(self.ctx, laid.rect, choices, self.ui.popover_room());
        let rows = popover_rows(self.ctx, rect);
        if !contains(rect, point) {
            OnList::Outside
        } else if contains(rows, point) {
            let row = fits(point.y - rows.y, self.ctx.line_box());
            OnList::Row(row.min(count.saturating_sub(1)))
        } else {
            OnList::Padding
        }
    }

    /// What `point` is on of the open menu's list. A separator is a row too.
    fn menu_at(&self, open: Open, point: Point) -> OnList {
        let Open::Menu { key, anchor, .. } = open else {
            return OnList::Outside;
        };
        let Some(laid) = self.laid.find(key) else {
            return OnList::Outside;
        };
        let Widget::Menu(menu) = laid.widget else {
            return OnList::Outside;
        };
        let room = self.ui.popover_room();
        let Some(rect) = menu_popover_rect(self.ctx, menu, laid.rect, anchor, room) else {
            return OnList::Outside;
        };
        if !contains(rect, point) {
            return OnList::Outside;
        }
        let rows = popover_rows(self.ctx, rect);
        if !contains(rows, point) {
            return OnList::Padding;
        }
        let mut y = rows.y;
        for (i, item) in menu.items.iter().enumerate() {
            y += menu_item_height(self.ctx, item);
            if point.y < y {
                return OnList::Row(i);
            }
        }
        OnList::Padding
    }

    fn tab(&mut self, back: bool) {
        let mut order = Vec::new();
        focus_order(self.laid, &mut order);
        let Some(&first) = order.first() else {
            return;
        };
        let last = order.last().copied().unwrap_or(first);
        let at = self
            .ui
            .focus
            .and_then(|key| order.iter().position(|&k| k == key));
        let next = match (at, back) {
            (None, false) => first,
            (None, true) => last,
            (Some(i), false) => order.get(i + 1).copied().unwrap_or(first),
            (Some(i), true) => i
                .checked_sub(1)
                .and_then(|i| order.get(i))
                .copied()
                .unwrap_or(last),
        };
        self.out.used = true;
        self.move_focus(Some(next), true);
    }

    /// Moves focus to `to`. A number field that loses it reads what the user typed, and a field
    /// that gains it from the keyboard selects its text.
    fn move_focus(&mut self, to: Option<Key>, keyboard: bool) {
        if self.ui.focus == to {
            return;
        }
        if let Some(field) = self.focused_number() {
            self.commit_number(field);
        }
        if let Some(old) = self.ui.focus {
            self.ui.state.break_run(old);
        }
        self.ui.state.end_composing();
        self.ui.open = None;
        if self.ui.resize.take().is_some() {
            self.out.cursor = Cursor::Arrow;
        }
        self.ui.focus = to;
        self.out.redraw = true;
        let Some(key) = to else {
            return;
        };
        if keyboard {
            if let Some((_, _, part)) = self.focused_field() {
                self.set_caret(
                    key,
                    Caret {
                        caret: part.text.len(),
                        anchor: 0,
                    },
                );
            }
            self.show(key);
        }
    }

    /// Scrolls every scroll area around the widget (or table header) with `key` so it shows with
    /// its focus ring.
    fn show(&mut self, key: Key) {
        let mut path = Vec::new();
        if !path_to(self.laid, key, &mut path) {
            return;
        }
        let Some(last) = path.last() else {
            return;
        };
        let target = focused_rect(last, key);
        let ring = self.ctx.ring();
        let target = Rect {
            y: target.y - ring,
            height: target.height + 2.0 * ring,
            ..target
        };
        for laid in path {
            // The target lies in the content, so the offset that reveals it lies within the
            // offsets the area can scroll to.
            if let (Widget::Scroll(scroll), Part::Scroll { offset, .. }) = (laid.widget, &laid.part)
            {
                let to = reveal(laid.rect, target, *offset);
                self.scroll_to(scroll.key, *offset, to);
            }
        }
    }

    /// Scrolls a list so row `row` shows.
    fn show_row(&mut self, list: &Laid<'w, M>, row: usize) {
        let Some(area) = scrolls(list, self.ctx) else {
            return;
        };
        let height = area.step;
        let target = Rect {
            y: list.rect.y + height * float(row) - area.offset,
            height,
            ..list.rect
        };
        let to = reveal(list.rect, target, area.offset);
        self.scroll_to(area.key, area.offset, to);
    }

    /// Scrolls a table's body viewport so row `row` shows below the pinned header.
    fn show_table_row(&mut self, table: &Laid<'w, M>, row: usize) {
        let Some(area) = scrolls(table, self.ctx) else {
            return;
        };
        let Part::Table { header_height, .. } = table.part else {
            return;
        };
        let body = Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: (table.rect.height - header_height).max(0.0),
        };
        let height = area.step;
        let target = Rect {
            x: 0.0,
            y: height * float(row) - area.offset,
            width: 0.0,
            height,
        };
        let to = crate::within(reveal(body, target, area.offset), 0.0, area.most);
        self.scroll_to(area.key, area.offset, to);
    }

    fn set_hover(&mut self, hover: Option<Hover>) {
        if self.ui.hover != hover {
            self.ui.hover = hover;
            self.out.redraw = true;
        }
    }

    fn set_caret(&mut self, key: Key, caret: Caret) {
        let field = self.ui.state.field_mut(key);
        if field.caret != caret {
            field.caret = caret;
            self.out.redraw = true;
        }
    }

    /// The offset in a field's text nearest to `point`.
    fn offset_at(rect: Rect, part: &FieldPart, point: Point) -> usize {
        let text_box = field_box(rect, part);
        let left = text_box.x + part.lead - part.scroll;
        part.metrics
            .boundary_nearest(point.x - left)
            .map_or(0, |boundary| boundary.offset)
    }
}

/// What a point is on of an open dropdown's or menu's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnList {
    /// Not the list: a press there closes it.
    Outside,
    /// The space around the rows: a press there does nothing.
    Padding,
    /// The row at this index.
    Row(usize),
}

/// Outcome of handling a key event while a menu popover is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKey {
    Handled,
    Tab,
    Ignored,
}

/// What holds keyboard focus: a widget directly, or a sortable column heading inside a table.
enum Focused<'l, 'w, M> {
    Widget(&'l Laid<'w, M>),
    TableHeader(&'l Laid<'w, M>, usize),
}

fn is_list_nav_key(named: NamedKey) -> bool {
    matches!(
        named,
        NamedKey::ArrowUp
            | NamedKey::ArrowDown
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Home
            | NamedKey::End
    )
}

enum MenuKeyAction {
    Highlight(Option<usize>),
    Activate,
    Close,
    Tab,
    Ignored,
}

fn menu_key_action<M>(
    menu: &Menu<'_, M>,
    highlight: Option<usize>,
    named: NamedKey,
) -> MenuKeyAction {
    match named {
        NamedKey::ArrowDown => MenuKeyAction::Highlight(menu.next_enabled(highlight)),
        NamedKey::ArrowUp => MenuKeyAction::Highlight(menu.prev_enabled(highlight)),
        NamedKey::Home => MenuKeyAction::Highlight(menu.first_enabled()),
        NamedKey::End => MenuKeyAction::Highlight(menu.last_enabled()),
        NamedKey::Enter | NamedKey::Space => MenuKeyAction::Activate,
        NamedKey::Escape => MenuKeyAction::Close,
        NamedKey::Tab => MenuKeyAction::Tab,
        NamedKey::Backspace
        | NamedKey::Delete
        | NamedKey::ArrowLeft
        | NamedKey::ArrowRight
        | NamedKey::PageUp
        | NamedKey::PageDown
        | NamedKey::Shift
        | NamedKey::Control
        | NamedKey::Alt
        | NamedKey::Meta
        | NamedKey::F1
        | NamedKey::F2
        | NamedKey::F3
        | NamedKey::F4
        | NamedKey::F5
        | NamedKey::F6
        | NamedKey::F7
        | NamedKey::F8
        | NamedKey::F9
        | NamedKey::F10
        | NamedKey::F11
        | NamedKey::F12
        | NamedKey::ContextMenu => MenuKeyAction::Ignored,
    }
}

/// Whether a number field's step sends its value, or keeps it while an arrow is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Sends the value, as a click on a button or a first press of an arrow does.
    Send,
    /// Shows the value as typed text, sent when the arrow comes up.
    Keep,
}

/// Which direction an undo or redo shortcut moves in a field's history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryDirection {
    Undo,
    Redo,
}

/// Whether `event` is an undo or redo chord for a focused field: Control or Command with Z
/// (undo), Shift+Z (redo) or Y (redo).
fn history_key(event: &KeyEvent) -> Option<HistoryDirection> {
    let modifiers = event.modifiers;
    let command = modifiers.control || modifiers.meta;
    if !command || modifiers.alt {
        return None;
    }
    let (KeyName::Character(_), KeyName::Character(letter)) = (&event.key, &event.unmodified)
    else {
        return None;
    };
    if letter.eq_ignore_ascii_case("z") {
        Some(if modifiers.shift {
            HistoryDirection::Redo
        } else {
            HistoryDirection::Undo
        })
    } else if letter.eq_ignore_ascii_case("y") && !modifiers.shift {
        Some(HistoryDirection::Redo)
    } else {
        None
    }
}

/// Whether `text` is a single Unicode character, as one keystroke commits.
fn is_single_char(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some() && chars.next().is_none()
}

/// Whether `event` is a key a focused text field keeps without editing: a key that types, or
/// Space without Control or Command.
fn types(event: &KeyEvent) -> bool {
    if edit::types_text(event) {
        return true;
    }
    let command = event.modifiers.control || event.modifiers.meta;
    matches!(event.key, KeyName::Named(NamedKey::Space)) && !command
}

impl FieldPart {
    /// The caret moved to `offset` in the text, keeping the anchor when `extend` is set.
    fn caret_moved(&self, offset: usize, extend: bool) -> Caret {
        let offset = if self.text.is_char_boundary(offset) {
            offset
        } else {
            0
        };
        Caret {
            caret: offset,
            anchor: if extend { self.caret.anchor } else { offset },
        }
    }
}

/// The row a key moves a list's selection to, if it moves it.
fn move_in_list(
    selected: Option<usize>,
    last: Option<usize>,
    page: usize,
    named: NamedKey,
) -> Option<usize> {
    let last = last?;
    let page = page.max(1);
    let to = match (named, selected) {
        (NamedKey::ArrowDown, Some(row)) => row.saturating_add(1),
        (NamedKey::ArrowUp, Some(row)) => row.saturating_sub(1),
        (NamedKey::PageDown, Some(row)) => row.saturating_add(page),
        (NamedKey::PageUp, Some(row)) => row.saturating_sub(page),
        (NamedKey::ArrowDown | NamedKey::PageDown | NamedKey::Home, None) | (NamedKey::Home, _) => {
            0
        }
        (NamedKey::ArrowUp | NamedKey::PageUp | NamedKey::End, None) | (NamedKey::End, _) => last,
        _ => return None,
    };
    let to = to.min(last);
    (Some(to) != selected).then_some(to)
}

/// The widget with a key under `point` that is drawn last, and which part of it.
fn hit<'l, 'w, M>(
    laid: &'l Laid<'w, M>,
    point: Point,
    row_height: f32,
) -> Option<(&'l Laid<'w, M>, Spot)> {
    if !contains(laid.rect, point) {
        return None;
    }
    if let Some(found) = laid
        .children
        .iter()
        .rev()
        .find_map(|child| hit(child, point, row_height))
    {
        return Some(found);
    }
    if matches!(
        laid.widget,
        Widget::Menu(Menu {
            trigger: MenuTrigger::Context(_),
            ..
        })
    ) {
        return None;
    }
    laid.widget.key()?;
    Some((laid, spot(laid, point, row_height)))
}

/// Which part of `laid` is at `point`, which lies in it.
fn spot<M>(laid: &Laid<'_, M>, point: Point, row_height: f32) -> Spot {
    let rect = laid.rect;
    match (laid.widget, &laid.part) {
        (Widget::Segmented(_), Part::Options(widths)) => {
            let mut right = rect.x;
            for (i, width) in widths.iter().enumerate() {
                right += width;
                if point.x < right {
                    return Spot::Option(i);
                }
            }
            Spot::Whole
        }
        (Widget::List(list), Part::Rows { offset, .. }) => {
            let index = fits(point.y - rect.y + offset, row_height);
            if index < list.rows.len() {
                Spot::Row {
                    index,
                    key: list.row_key(index),
                }
            } else {
                Spot::Whole
            }
        }
        (Widget::Table(table), Part::Table { .. }) => table_spot(laid, table, row_height, point),
        (Widget::NumberField(_), Part::Field(part)) => {
            if point.x < rect.x + part.button {
                Spot::Down
            } else if point.x < rect.x + rect.width - part.button {
                Spot::Text
            } else {
                Spot::Up
            }
        }
        (Widget::TextField(_), _) => Spot::Text,
        _ => Spot::Whole,
    }
}

fn table_spot<M>(laid: &Laid<'_, M>, table: &Table<'_, M>, row_height: f32, point: Point) -> Spot {
    let Part::Table {
        widths,
        header_height,
        offset,
        ..
    } = &laid.part
    else {
        return Spot::Whole;
    };
    if point.y < laid.rect.y + *header_height {
        return table_header_spot(table, laid.rect.x, widths, point.x);
    }
    if widths.is_empty() {
        return Spot::Whole;
    }
    let index = fits(
        point.y - (laid.rect.y + *header_height) + *offset,
        row_height,
    );
    if index < table.rows.len() {
        Spot::Row {
            index,
            key: table.row_key(index),
        }
    } else {
        Spot::Whole
    }
}

fn table_header_spot<M>(table: &Table<'_, M>, left_x: f32, widths: &[f32], point_x: f32) -> Spot {
    if table.on_resize.is_some() {
        let mut right = left_x;
        for (column, &width) in widths.iter().enumerate() {
            right += width;
            if table.column_resizable(column) {
                let left_half = (width / 4.0).min(RESIZE_HANDLE_HALF);
                let right_half = widths
                    .get(column + 1)
                    .map_or(left_half, |&next| (next / 4.0).min(RESIZE_HANDLE_HALF));
                if point_x >= right - left_half && point_x < right + right_half {
                    return Spot::Resize(column);
                }
            }
        }
    }
    let mut right = left_x;
    for (column, &width) in widths.iter().enumerate() {
        right += width;
        if point_x < right {
            return Spot::Header(column);
        }
    }
    Spot::Whole
}

/// The cursor over `widget` at `spot`.
fn cursor<M>(widget: &Widget<'_, M>, spot: Spot) -> Cursor {
    if let Widget::Table(table) = widget {
        return match spot {
            Spot::Resize(_) => Cursor::ResizeLeftRight,
            Spot::Header(col) if table.column_sortable(col) => Cursor::Hand,
            Spot::Row { .. } if table.on_select.is_some() => Cursor::Hand,
            Spot::Whole
            | Spot::Option(_)
            | Spot::Row { .. }
            | Spot::Header(_)
            | Spot::Down
            | Spot::Up
            | Spot::Text => Cursor::Arrow,
        };
    }
    if !widget.takes_focus() {
        return Cursor::Arrow;
    }
    match (widget, spot) {
        (Widget::TextField(_) | Widget::NumberField(_), Spot::Text) => Cursor::Text,
        (Widget::NumberField(_) | Widget::List(_), Spot::Whole) => Cursor::Arrow,
        _ => Cursor::Hand,
    }
}

/// Every laid widget that contains `point`, outermost first, through scroll areas only where
/// `point` is inside them.
fn under<'l, 'w, M>(laid: &'l Laid<'w, M>, point: Point, path: &mut Vec<&'l Laid<'w, M>>) {
    if !contains(laid.rect, point) {
        return;
    }
    path.push(laid);
    for child in &laid.children {
        under(child, point, path);
    }
}

/// What scrolling one widget needs: its key, current offset, largest offset, and pixels per line.
struct Scrollable {
    key: Key,
    offset: f32,
    most: f32,
    step: f32,
}

/// A scrolling widget's key, offset, largest offset and line step, or `None` for any other widget.
fn scrolls<M>(laid: &Laid<'_, M>, ctx: Ctx<'_>) -> Option<Scrollable> {
    let key = laid.widget.key()?;
    match (laid.widget, &laid.part) {
        (Widget::List(list), Part::Rows { offset, .. }) => {
            let row = ctx.row_height();
            let content = row * float(list.rows.len());
            Some(Scrollable {
                key,
                offset: *offset,
                most: (content - laid.rect.height).max(0.0),
                step: row,
            })
        }
        (
            Widget::Table(table),
            Part::Table {
                widths,
                header_height,
                offset,
                ..
            },
        ) => {
            let row = ctx.row_height();
            let body_height = (laid.rect.height - *header_height).max(0.0);
            let content = row * float(table.rows.len());
            let most = if widths.is_empty() || table.shown == 0 {
                0.0
            } else {
                (content - body_height).max(0.0)
            };
            Some(Scrollable {
                key,
                offset: *offset,
                most,
                step: row,
            })
        }
        (Widget::Scroll(_), Part::Scroll { offset, content }) => Some(Scrollable {
            key,
            offset: *offset,
            most: (content - laid.rect.height).max(0.0),
            step: ctx.line_box(),
        }),
        _ => None,
    }
}

fn find_focus<'l, 'w, M>(laid: &'l Laid<'w, M>, key: Key) -> Option<Focused<'l, 'w, M>> {
    if laid.widget.key() == Some(key) {
        return Some(Focused::Widget(laid));
    }
    if let Widget::Table(table) = laid.widget
        && table.on_sort.is_some()
    {
        for (column, col) in table.columns.iter().enumerate() {
            if col.sortable && table.header_key(column) == key {
                return Some(Focused::TableHeader(laid, column));
            }
        }
    }
    laid.children
        .iter()
        .find_map(|child| find_focus(child, key))
}

fn focused_rect<M>(laid: &Laid<'_, M>, key: Key) -> Rect {
    if let (Widget::Table(table), Part::Table { header_height, .. }) = (laid.widget, &laid.part)
        && key != table.key
    {
        return Rect {
            height: *header_height,
            ..laid.rect
        };
    }
    laid.rect
}

/// The laid widgets from `laid` down to the one holding focus `key`, if it is there.
fn path_to<'l, 'w, M>(laid: &'l Laid<'w, M>, key: Key, path: &mut Vec<&'l Laid<'w, M>>) -> bool {
    path.push(laid);
    let here = laid.widget.key() == Some(key)
        || matches!(
            laid.widget,
            Widget::Table(table)
                if table.on_sort.is_some()
                    && (0..table.columns.len())
                        .any(|c| table.column_sortable(c) && table.header_key(c) == key)
        );
    if here || laid.children.iter().any(|child| path_to(child, key, path)) {
        return true;
    }
    path.pop();
    false
}

/// The keys of the widgets Tab stops at, in tree order.
fn focus_order<M>(laid: &Laid<'_, M>, order: &mut Vec<Key>) {
    if let Widget::Table(table) = laid.widget {
        if table.on_sort.is_some() {
            for (column, col) in table.columns.iter().enumerate() {
                if col.sortable {
                    order.push(table.header_key(column));
                }
            }
        }
        if table.body_takes_focus() {
            order.push(table.key);
        }
        return;
    }
    if laid.widget.takes_focus()
        && let Some(key) = laid.widget.key()
    {
        order.push(key);
    }
    for child in &laid.children {
        focus_order(child, order);
    }
}

/// The offset that scrolls `view`, now at `offset`, just far enough for `target` to show: up to
/// its top if it starts above the view, or down to its bottom if it reaches below without pushing
/// its top past the view's top (so a target taller than `view` aligns its top).
fn reveal(view: Rect, target: Rect, offset: f32) -> f32 {
    let top = target.y - view.y;
    let bottom = target.y + target.height - (view.y + view.height);
    offset + bottom.max(0.0).min(top)
}

fn crossed_touch_threshold(dx: f32, dy: f32) -> bool {
    dx * dx + dy * dy >= TOUCH_SCROLL_THRESHOLD * TOUCH_SCROLL_THRESHOLD
}

fn is_finite_point(point: Point) -> bool {
    point.x.is_finite() && point.y.is_finite()
}

pub(crate) fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x < rect.x + rect.width
        && point.y >= rect.y
        && point.y < rect.y + rect.height
}

/// Buttons, dots and everything that shows a colour send the same message on click, Enter or Space.
fn press_message<'a, M>(widget: &'a Widget<'_, M>) -> Option<&'a M> {
    if let Widget::Button(button) = widget {
        return button.on_press.as_ref();
    }
    #[cfg(feature = "button-shortcuts")]
    if let Widget::ButtonWithShortcut(button, _) = widget {
        return button.on_press.as_ref();
    }
    if let Widget::Swatch(swatch) = widget {
        return swatch.on_press.as_ref();
    }
    #[cfg(feature = "decorations")]
    if let Widget::SwatchField(field) = widget {
        return field.on_press.as_ref();
    }
    #[cfg(feature = "decorations")]
    if let Widget::Dot(dot) = widget {
        return dot.on_press.as_ref();
    }
    #[cfg(feature = "decorations")]
    if let Widget::SwatchTile(tile) = widget {
        return Some(&tile.on_press);
    }
    None
}
