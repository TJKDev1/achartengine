//! The widget library of AChartEngine: panels, and hosts drawing their own screens, build a
//! tree of widgets and get draw commands back (DESIGN §4.3, ADR 0063).
//!
//! It is declarative. A panel builds a [`Widget`] tree from its own state each time the host
//! asks it to draw or sends it input, and keeps one [`Ui`] for what only the widgets care
//! about: focus, hover, scroll offsets and text fields' carets, each kept by the [`Key`] the
//! panel gives the widget. [`Ui::view`] lays the tree out and returns a [`Frame`]: the draw
//! list, the focused field's text area for the input method, the open dropdown's or menu's popover
//! and the semantic tree for screen readers. [`Ui::input`] and [`Ui::text`] turn one event into
//! the panel's own messages, which the panel applies to its state.
//!
//! Layout reads every gap, padding and text size from the theme's
//! [`Lengths`](achart_draw::theme::Lengths), and measures text through
//! [`Measure`](achart_draw::text::Measure): in a plugin the SDK answers it with the host's call,
//! and a native host with its frontend's shaper. Drawing names theme tokens for every colour
//! and line width, so a theme restyles every panel built with these widgets alike.
//!
//! ```
//! use achart_draw::text::{Measure, Metrics, Run};
//! use achart_draw::theme::Lengths;
//! use achart_ui::{Area, Key, Ui, Widget};
//!
//! #[derive(Clone, Debug, PartialEq)]
//! enum Message {
//!     Buy,
//! }
//!
//! # struct NoText;
//! # impl Measure for NoText {
//! #     fn measure(&self, _run: &Run<'_>) -> Metrics {
//! #         Metrics::default()
//! #     }
//! # }
//! # let measure = NoText;
//! let tree = Widget::column(vec![
//!     Widget::text("BTCUSDT"),
//!     Widget::button(Key(1), "Buy", Message::Buy),
//! ]);
//! let area = Area { width: 200.0, height: 100.0, focused: true };
//! let mut ui = Ui::new();
//! let frame = ui.view(&tree, area, &Lengths::base(), &measure);
//! assert!(!frame.commands.is_empty());
//! ```
//!
//! The crate is `no_std` + `alloc` and depends on `achart-draw` alone, so panels link it into
//! their WASM builds and native hosts draw their own screens with it.
//!
//! A widget tree is a value the panel builds at run time, so a build links the code of every
//! widget whether the panel uses it or not. What only the host draws stays behind a feature,
//! off by default, so it adds nothing to a plugin: `row-parts` gives a [`List`]'s rows the
//! command palette's grid of an icon, a hint, keys and a chevron ([`Rows::parts`]), and adds
//! [`Widget::KeyHint`], the keys in its footer. `button-shortcuts` adds `Widget::ButtonWithShortcut`
//! for a muted shortcut beside a button label.

#![no_std]

extern crate alloc;

#[cfg(feature = "decorations")]
mod card;
mod draw;
mod edit;
mod history;
mod icon;
mod input;
mod key;
mod layout;
mod measures;
mod number;
mod semantic;
mod state;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod ui;
mod widget;

#[cfg(feature = "decorations")]
pub use card::{Card, CardClosed, CardFrame, CardPlace, CardResponse};
pub use icon::Icon;
pub use key::Key;
pub use ui::{Area, Cursor, Frame, Popover, Response, Roles, TextArea, Ui};
pub use widget::{
    Axis, Button, ButtonIcon, ButtonKind, CheckLook, Checkbox, Choices, Column, FieldLook, Gap,
    Grid, Handler, List, Menu, MenuAction, MenuItem, MenuTrigger, NumberField, Picture, RowHeight,
    Rows, Scroll, Stack, Swatch, Table, TableRows, Text, TextField, TextStyle, Track, Widget,
};
#[cfg(feature = "decorations")]
pub use widget::{Dot, SwatchField, SwatchTile};
#[cfg(feature = "row-parts")]
pub use widget::{KeyHint, MAX_WHY_WIDTH, RowEnd, RowParts};

/// `value` kept from `min` to `max`, with `max` winning when the limits cross. `f32::clamp`
/// panics then, and its panic message links float formatting into every plugin (#732).
fn within(value: f32, min: f32, max: f32) -> f32 {
    value.max(min).min(max)
}
