//! A panel plugin for `achart-host-wasmtime`'s tests: a sparkline drawn with draw commands
//! alone, exported with `panel_plugin!` (ADR 0063, DESIGN §10 T7).
//!
//! It keeps the closes of the bars on its one input port and draws the last 20 of them
//! as a line inside a frame, inset by the theme's medium space. A drag pans it: each step of
//! the line the pointer moves right shows one bar further back, and it stops at the first bar
//! and at the latest. It hit-tests the pointer itself against where its last View drew, with
//! no widgets. A Theme or a View lays the line out again from the closes it has.
//!
//! A drag that moved the line wakes the node when it ends, and the node's next update writes how
//! far back the line ends on its one output, so a replay of the journal gives back where the
//! user left it.

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::draw::input::{Button, Input as Event, PointerAction, PointerEvent};
use achart_sdk::draw::text::Measure;
use achart_sdk::draw::theme::{ColorToken, LengthToken, Lengths};
use achart_sdk::draw::{Command, Dash, Length, Point, Rect, Stroke};
use achart_sdk::panel::{self, Cursor, Handled, View, Viewed};
use achart_sdk::{Panel, Settings};

/// How many closes the line shows at once.
const SHOWN: usize = 20;

/// The sparkline and how far back the user panned it.
#[derive(Debug)]
struct Sparkline {
    closes: Vec<f64>,
    /// How many bars before the latest the line ends: 0 shows the latest.
    back: usize,
    /// The drag in progress, if any.
    drag: Option<Drag>,
    /// Where the last View drew the line, which Input pans against until the next View.
    plot: Option<Plot>,
    /// The `back` the node last wrote, or `None` before its first update.
    written: Option<usize>,
}

/// Where a drag started and how far back the line was then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    x: f32,
    back: usize,
}

/// The line's frame, and the pixels between two of its closes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plot {
    rect: Rect,
    step: f32,
}

impl Sparkline {
    /// The closes the line shows: up to [`SHOWN`], ending [`back`](Self::back) bars before the
    /// latest.
    fn shown(&self) -> &[f64] {
        let end = self.closes.len().saturating_sub(self.back);
        let start = end.saturating_sub(SHOWN);
        self.closes.get(start..end).unwrap_or_default()
    }

    /// The furthest back the line goes while it still shows [`SHOWN`] closes.
    fn max_back(&self) -> usize {
        self.closes.len().saturating_sub(SHOWN)
    }

    /// Starts, moves or ends a drag, and shows the left-right cursor over the line.
    ///
    /// A primary press on the line starts a drag even during one, since the release of the
    /// last drag was lost, as when the panel was hidden in the middle of it.
    fn pointer(&mut self, pointer: &PointerEvent) -> Handled {
        let over = self
            .plot
            .is_some_and(|plot| contains(plot.rect, pointer.point));
        match (pointer.action, self.drag) {
            (PointerAction::Pressed(Button::Primary), _) if over => {
                self.drag = Some(Drag {
                    x: pointer.point.x,
                    back: self.back,
                });
                dragging(false)
            }
            (PointerAction::Moved, Some(drag)) => dragging(self.pan(drag, pointer.point.x)),
            (PointerAction::Released(Button::Primary), Some(drag)) => {
                self.drag = None;
                Handled {
                    used: true,
                    wake: drag.back != self.back,
                    ..Handled::default()
                }
            }
            (PointerAction::Moved, None) if over => Handled {
                cursor: Cursor::ResizeLeftRight,
                ..Handled::default()
            },
            (
                PointerAction::Pressed(_)
                | PointerAction::Released(_)
                | PointerAction::Moved
                | PointerAction::Left,
                _,
            ) => Handled::default(),
        }
    }

    /// Moves the drag to `x`, and says whether the line moved.
    fn pan(&mut self, drag: Drag, x: f32) -> bool {
        let Some(plot) = self.plot.filter(|plot| plot.step > 0.0) else {
            return false;
        };
        let bars = whole_steps((x - drag.x) / plot.step);
        let back = drag.back.saturating_add_signed(bars).min(self.max_back());
        let moved = back != self.back;
        self.back = back;
        moved
    }
}

/// What a press or move of a drag did: used it, with the left-right cursor, and a redraw if
/// the line moved.
fn dragging(moved: bool) -> Handled {
    Handled {
        used: true,
        redraw: moved,
        wake: false,
        cursor: Cursor::ResizeLeftRight,
    }
}

fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x < rect.x + rect.width
        && point.y >= rect.y
        && point.y < rect.y + rect.height
}

/// The whole steps in `distance`, a distance in steps, toward zero.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a drag crosses far fewer than 2^31 steps, and `as` saturates past it"
)]
fn whole_steps(distance: f32) -> isize {
    distance as isize
}

/// `count` as a distance in steps of the line.
#[expect(
    clippy::cast_precision_loss,
    reason = "the line has SHOWN closes, which an f32 counts exactly"
)]
fn as_steps(count: usize) -> f32 {
    count as f32
}

/// `view`'s area less `margin` on each side, never less than empty.
fn inset(view: &View, margin: f32) -> Rect {
    Rect {
        x: margin,
        y: margin,
        width: (view.width - 2.0 * margin).max(0.0),
        height: (view.height - 2.0 * margin).max(0.0),
    }
}

/// The points of the line through `closes` in `plot`: the lowest close at its bottom, the
/// highest at its top, and all of them across the middle when they're equal.
fn line(closes: &[f64], plot: Plot) -> Vec<Point> {
    let low = closes.iter().copied().fold(f64::INFINITY, f64::min);
    let high = closes.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let range = high - low;
    closes
        .iter()
        .enumerate()
        .map(|(index, &close)| {
            let up = if range > 0.0 {
                (close - low) / range
            } else {
                0.5
            };
            Point::new(
                plot.rect.x + as_steps(index) * plot.step,
                plot.rect.y + plot.rect.height * (1.0 - narrow(up)),
            )
        })
        .collect()
}

/// `fraction`, from 0 to 1, as an `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a fraction from 0 to 1 loses only digits past a pixel"
)]
fn narrow(fraction: f64) -> f32 {
    fraction as f32
}

fn bars_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// The one output: how many bars before the latest the line ends.
fn back_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("back", ColumnType::I64)],
        key: None,
        tags: Vec::new(),
    }
}

impl Node for Sparkline {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![back_schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if let Some(bars) = inputs.first().filter(|bars| !bars.changes.is_empty()) {
            self.closes = match bars.dataset.column("close").map(|column| &column.values) {
                Some(ColumnValues::F64(closes)) => closes.clone(),
                Some(_) | None => Vec::new(),
            };
            self.back = self.back.min(self.max_back());
        }
        if self.written == Some(self.back) {
            return Ok(vec![Vec::new()]);
        }
        self.written = Some(self.back);
        let back = i64::try_from(self.back).map_err(|_too_far| NodeError {
            message: "the line is panned too far back to write".into(),
        })?;
        let written = Dataset::new(
            vec![Column::new("back", ColumnValues::I64(vec![back]))],
            None,
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(written)]])
    }
}

impl Panel for Sparkline {
    fn view(
        &mut self,
        view: &View,
        lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        let rect = inset(view, lengths.length(LengthToken::MediumSpace));
        let plot = Plot {
            rect,
            step: rect.width / as_steps(SHOWN - 1),
        };
        self.plot = Some(plot);
        let frame = Command::StrokeRects {
            stroke: Stroke {
                color: ColorToken::Border.into(),
                width: Length::Token(LengthToken::ThinLineWidth),
                dash: Dash::SOLID,
            },
            rects: vec![rect],
        };
        let line = Command::Polyline {
            stroke: Stroke {
                color: ColorToken::Accent.into(),
                width: Length::Token(LengthToken::LineWidth),
                dash: Dash::SOLID,
            },
            points: line(self.shown(), plot),
        };
        Ok(Viewed {
            commands: vec![frame, line],
            title: "Sparkline".into(),
            text_area: None,
            popover: None,
        })
    }

    fn input(
        &mut self,
        event: &panel::Event,
        _lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        Ok(match event {
            panel::Event::Input(Event::Pointer(pointer)) => self.pointer(pointer),
            panel::Event::Input(_) | panel::Event::Text(_) => Handled::default(),
        })
    }
}

/// Builds the sparkline, which takes no settings.
#[expect(
    clippy::unnecessary_wraps,
    reason = "`panel_plugin!` takes a constructor that may refuse its settings"
)]
fn sparkline(_settings: &Settings) -> Result<Sparkline, String> {
    Ok(Sparkline {
        closes: Vec::new(),
        back: 0,
        drag: None,
        plot: None,
        written: None,
    })
}

achart_sdk::panel_plugin!(sparkline, id = "test.sparkline");

#[cfg(test)]
mod tests;
