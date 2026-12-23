//! The trust screens: the permission prompt and the plugin manager (ADR 0023, ADR 0059, ADR 0064).
//!
//! Each screen is a model, a plain struct that holds what the screen shows and the user's
//! choices and that an app can draw with its own widgets, and a `draw` function that draws the
//! model in a plain layout. The layout takes its colours and sizes from the theme's tokens
//! (ADR 0039), so an app restyles the screens with its theme, but what they show and do stays
//! the engine's. When a [`TrustMark`] is set, the layout draws its badge at the start of every
//! trust screen's heading in the user's own colour, which themes don't override and plugins
//! can't read. A click is hit-tested against the controls the screen drew, as
//! [`hit_test`](achart_view::hit_test) does for a chart.

mod describe;
mod layout;
mod manager;
mod mark;
mod prompt;

pub use describe::{PermissionText, describe, describe_host};
pub use layout::Screen;
#[cfg(test)]
pub(crate) use layout::tests;
pub(crate) use layout::{SURFACE_STEP, Span, fill, panel_rect, raised_panel, translated, visit};
pub use manager::{
    BundledRow, BundledState, ConfirmLevel, ManagerRequest, ManagerResponse, ManagerRow,
    ManagerStage, PluginManager, RowState,
};
pub use mark::{TrustMark, TrustMarkError};
pub use prompt::{
    Choice, DEVELOPER_TOOL_CLICK_DELAY, Decision, PermissionPrompt, PromptItem, PromptStage,
    Purpose, Requester, ToolName,
};
