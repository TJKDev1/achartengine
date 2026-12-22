//! What a session tells the page: the events of the JS API, which each call returns instead of
//! calling back into the page (ADR 0068).

use achart_core::{NodeId, PaneId, SeriesId};
use achart_draw::Command;
use achart_view::Latest;

/// Something the page may want to act on, which a call caused. Times are in milliseconds since
/// the Unix epoch, as the page gave them.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The crosshair moved to another row, or with `None` left the plot.
    Crosshair(Option<CrosshairAt>),
    /// The user clicked the plot without dragging.
    Click(Click),
    /// The user or the page moved the view to another range, or with `None` back to every row. New
    /// rows and a resize move a view that follows its newest rows without this event.
    Range(Option<ShownRange>),
    /// The view reached the first row of a feed, so the page may [prepend](crate::Session::prepend)
    /// older rows. It comes once for each first row the feed has.
    Older {
        /// The feed.
        feed: NodeId,
        /// The time of the feed's first row, which the older rows go before.
        before: f64,
    },
    /// Something went wrong that the chart carries on past, such as a node or a series that
    /// failed, in words for the page's author.
    Error(String),
}

/// Where the crosshair is: the time of the row it snaps to, and each series' value as of then.
#[derive(Clone, Debug, PartialEq)]
pub struct CrosshairAt {
    /// The row's time.
    pub time: f64,
    /// Each series on the chart, in the order the panes draw them, with its main value
    /// (`achart_series::Bound::main_value`), such as a bar's close, as of the row's time. `None`
    /// if the series has no value then, or isn't bound yet.
    pub values: Vec<(SeriesId, Option<f64>)>,
}

/// A click on the plot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Click {
    /// The time of the row the crosshair snaps to where the user clicked.
    pub time: f64,
    /// The value there on the first axis of the pane that has a scale, which it gets once a
    /// series on it has rows, or `None` in a pane without one.
    pub value: Option<f64>,
    /// The pane clicked.
    pub pane: PaneId,
}

/// A range of times the view shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeRange {
    /// The first time shown, in ms since the Unix epoch.
    pub from: f64,
    /// The last time shown, which is included, in ms since the Unix epoch.
    pub to: f64,
}

/// What the view shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownRange {
    /// The times it shows.
    pub times: TimeRange,
    /// How it follows the newest rows, or `None` if it stays on its times.
    pub latest: Option<Latest>,
}

/// What an input did: whether the chart should be drawn again, and the events it caused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reaction {
    /// Whether the chart changed, so the page asks for a frame.
    pub redraw: bool,
    /// The events, in the order they happened.
    pub events: Vec<Event>,
}

/// A frame of the chart: its draw list, and the events drawing it caused, such as a series that
/// failed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Redraw {
    /// The draw list, in CSS pixels, with theme tokens that [`Session::theme`](crate::Session::theme)
    /// resolves.
    pub commands: Vec<Command>,
    /// The events.
    pub events: Vec<Event>,
}
