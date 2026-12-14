//! The trust screens: the permission prompt and the plugin manager (ADR 0023, ADR 0059).
//!
//! Each screen is a model, a plain struct that holds what the screen shows and the user's
//! choices and that an app can draw with its own widgets, and a `draw` function that draws the
//! model in a plain layout. The layout takes its colours and sizes from the theme's tokens
//! (ADR 0039), so an app restyles the screens with its theme, but what they show and do stays
//! the engine's. A click is hit-tested against the controls the screen drew, as
//! [`hit_test`](achart_view::hit_test) does for a chart.

mod describe;
mod layout;
mod manager;
mod prompt;

pub use describe::{PermissionText, describe, describe_host};
pub use layout::Screen;
#[cfg(test)]
pub(crate) use layout::tests;
pub(crate) use layout::{fill, outline, panel_rect, translated};
pub use manager::{
    ManagerRequest, ManagerResponse, ManagerRow, ManagerStage, PluginManager, RowState,
};
pub use prompt::{Choice, Decision, PermissionPrompt, PromptItem, PromptStage, Purpose};
