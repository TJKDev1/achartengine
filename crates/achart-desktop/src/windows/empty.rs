//! The empty state a chart shows when a plugin it draws with is missing (#693).
//!
//! When the user removes a plugin while keeping their work
//! ([`Host::unload_plugin_keeping`](crate::Host::unload_plugin_keeping)), a chart whose series
//! can't draw any more still draws its grid and axes, and the host draws the plugin's name and a
//! Restore button centred over it, after the chart, so no series can cover them. A press on
//! Restore reports [`ShellEffect::RestorePlugin`] for the app to load the plugin again.

use achart_abi::panel::Cursor;
use achart_draw::input::{Button, Input, PointerAction};
use achart_draw::text::{Measure, Run};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Font, Length, Paint, Point, Rect, Weight};
use winit::dpi::LogicalSize;

use super::inspect::rect_of;
use super::panels::contains;
use super::{Routed, ShellEffect, WindowKey, Windows};
use crate::Host;

/// The empty state's heading, above the line naming the missing plugin. The host can't tell
/// bars from lines or volume, so it doesn't name what the chart lacks.
const HEADING: &str = "Nothing to draw";
/// The label of the button that restores the missing plugin.
const RESTORE: &str = "Restore";

/// Where a window's empty states put their Restore buttons at the last draw.
#[derive(Clone, Debug, Default)]
pub(super) struct EmptyStates {
    /// Each Restore button in the window's pixels, with the plugin it restores.
    buttons: Vec<(Rect, String)>,
}

impl EmptyStates {
    /// The plugin whose Restore button is under `point`, if any.
    fn button_at(&self, point: Point) -> Option<&str> {
        self.buttons
            .iter()
            .find(|(rect, _)| contains(*rect, point))
            .map(|(_, plugin)| plugin.as_str())
    }

    /// The Restore buttons drawn at the last frame, for tests.
    #[cfg(test)]
    pub(super) fn buttons(&self) -> &[(Rect, String)] {
        &self.buttons
    }
}

impl Windows {
    /// Draws the empty state of each chart in window `key` that [`Host::missing_plugin`] says
    /// lacks a plugin, over the chart in its area, and remembers where the Restore buttons went.
    pub(super) fn draw_empty_states(
        &mut self,
        host: &Host,
        key: WindowKey,
        size: LogicalSize<u32>,
        theme: &Theme,
    ) -> Vec<Command> {
        let Some(window) = self.open.get_mut(&key) else {
            return Vec::new();
        };
        let measure = host.measurer();

        let mut buttons = Vec::new();
        let mut commands = Vec::new();
        for (chart, area) in window.chart_areas(size) {
            let Some(missing) = host.missing_plugin(chart) else {
                continue;
            };
            let rect = rect_of(area);
            let detail = if missing.removed {
                format!("{} removed", missing.name)
            } else {
                format!("{} missing", missing.name)
            };
            let theme = window
                .themed
                .charts
                .get(&chart)
                .or(window.themed.window.as_ref())
                .unwrap_or(theme);
            let _fonts = host.enter_theme(theme);
            let mut list = Vec::new();
            let button = draw_empty_state(rect, &detail, Metrics::of(theme), measure, &mut list);
            theme.resolve_tokens(&mut list, Theme::BACKGROUND_STEP);
            commands.extend(list);
            buttons.push((button, missing.plugin));
        }
        window.panel_state.empty.buttons = buttons;
        commands
    }

    /// Reports a press on a chart's Restore button as [`ShellEffect::RestorePlugin`] and shows
    /// the hand over it. Returns `None` when `input` isn't on a Restore button.
    ///
    /// [`Windows::input`] asks this only for input on the charts, after the panels and an active
    /// divider drag had their turn, so a panel over the button keeps its clicks.
    pub(super) fn empty_state_input(&mut self, key: WindowKey, input: &Input) -> Option<Routed> {
        let Input::Pointer(event) = input else {
            return None;
        };
        let window = self.open.get_mut(&key)?;
        if window.divider_drag.is_some() || event.action == PointerAction::Left {
            return None;
        }
        let plugin = window.panel_state.empty.button_at(event.point)?.to_owned();
        window.panel_state.cursor = Cursor::Hand;
        let pressed = event.action == PointerAction::Pressed(Button::Primary);
        if pressed {
            self.effects.push(ShellEffect::RestorePlugin {
                window: key,
                plugin,
            });
        }
        Some(Routed {
            redraw: false,
            used: true,
        })
    }

    /// The Restore buttons drawn in window `key` at the last frame, for tests.
    #[cfg(test)]
    pub(super) fn empty_state_buttons(&self, key: WindowKey) -> Vec<(Rect, String)> {
        self.open
            .get(&key)
            .map(|window| window.panel_state.empty.buttons().to_vec())
            .unwrap_or_default()
    }
}

/// A line of the empty state's text is this many times its font size high.
const LINE_HEIGHT: f32 = 1.25;

/// Lengths of the empty state, from the theme, in pixels.
#[derive(Clone, Copy)]
struct Metrics {
    /// The size of the title and of the button's label.
    font_size: f32,
    /// The space around the button's label.
    padding: f32,
    /// The space between the title and the button.
    gap: f32,
}

impl Metrics {
    fn of(theme: &Theme) -> Self {
        Self {
            font_size: theme.length(LengthToken::TextMd),
            padding: theme.length(LengthToken::SmallSpace),
            gap: theme.length(LengthToken::MediumSpace),
        }
    }
}

/// Draws [`HEADING`], `detail` under it and a Restore button centred in `area`, and returns
/// the button's rectangle.
fn draw_empty_state(
    area: Rect,
    detail: &str,
    metrics: Metrics,
    measure: &dyn Measure,
    commands: &mut Vec<Command>,
) -> Rect {
    let heading_run = run(HEADING, metrics.font_size, WeightToken::Strong);
    let heading_size = measure.measure(&heading_run);
    let detail_run = run(detail, metrics.font_size, WeightToken::Text);
    let detail_size = measure.measure(&detail_run);
    let label_run = run(RESTORE, metrics.font_size, WeightToken::Label);
    let label_size = measure.measure(&label_run);
    let line = metrics.font_size * LINE_HEIGHT;
    // Two paddings each side of the label, as a primary button has.
    let (button_width, button_height) = (
        label_size.advance + 4.0 * metrics.padding,
        line + 2.0 * metrics.padding,
    );
    let height = 2.0 * line + metrics.gap + button_height;
    let top = area.y + ((area.height - height) * 0.5).max(0.0);
    let centre = area.x + area.width * 0.5;
    let button = Rect {
        x: centre - button_width * 0.5,
        y: top + 2.0 * line + metrics.gap,
        width: button_width,
        height: button_height,
    };
    let drawn = vec![
        text(
            heading_run,
            Point::new(
                centre - heading_size.advance * 0.5,
                top + heading_size.ascent,
            ),
            ColorToken::Text,
        ),
        text(
            detail_run,
            Point::new(
                centre - detail_size.advance * 0.5,
                top + line + detail_size.ascent,
            ),
            ColorToken::TextMuted,
        ),
        Command::FillRects {
            color: ColorToken::Accent.into(),
            rects: vec![button],
        },
        text(
            label_run,
            Point::new(
                centre - label_size.advance * 0.5,
                button.y + metrics.padding + label_size.ascent,
            ),
            ColorToken::OnAccent,
        ),
    ];
    commands.push(Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: area,
        commands: drawn,
    });
    button
}

/// `content` in the UI font at `size` pixels and `weight`.
fn run(content: &str, size: f32, weight: WeightToken) -> Run<'_> {
    Run {
        content,
        size,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(weight),
    }
}

/// Draws `run` in `color` with its baseline starting at `origin`.
fn text(run: Run<'_>, origin: Point, color: ColorToken) -> Command {
    Command::Text {
        origin,
        content: run.content.into(),
        size: Length::Pixels(run.size),
        color: Paint::from(color),
        font: run.font,
        weight: run.weight,
    }
}

#[cfg(test)]
mod tests;
