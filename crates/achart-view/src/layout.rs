//! Chart layouts: several charts in one window, as a tree of splits whose leaves are charts.
//! Each chart has its own viewport and panes, and charts in one link group follow each other's
//! crosshair and symbol (ADR 0051). Like the viewport, the layout is app state the journal doesn't
//! record (DESIGN §4.1).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::panes::PaneLayout;
use crate::scale::Span;
use crate::viewport::Viewport;

// A chart's id is graph state, so it lives in the core (ADR 0062). It stays the same when
// other charts are split off or removed. Until #357 a layout numbers its own charts, so its ids
// and the graph's aren't interchangeable yet.
pub use achart_core::ChartId;

/// Names a split of a [`ChartLayout`], so a [`Divider`] can say which split it divides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SplitId(pub u64);

/// Names a link group. Charts with the same group follow each other's crosshair time and
/// symbol. The number means nothing to the engine; an app may show it as a colour.
///
/// Groups are workspace-wide, so charts in two windows can share one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LinkGroup(pub u64);

/// One chart's state: what it shows and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    /// Which keys the chart shows, or `None` to show every row, from the first row of what it
    /// plots to the last, so rows that come in later come into view (ADR 0066).
    pub viewport: Option<Viewport>,
    /// The chart's panes and their y-axes.
    pub panes: PaneLayout,
    /// The link group the chart is in, or `None` if it follows no other chart.
    pub link: Option<LinkGroup>,
    /// What the chart shows, such as a ticker or a sensor's name. The engine doesn't read it:
    /// the app turns it into the sources of the chart's graph nodes, and charts in a link group
    /// keep the same one ([`ChartLayout::set_symbol`]).
    pub symbol: Option<String>,
}

/// A node of a [`ChartLayout`]'s tree: a chart, or a split into two or more nodes.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutNode {
    /// A chart and its id.
    Chart {
        /// Names the chart.
        id: ChartId,
        /// The chart's state.
        chart: Chart,
    },
    /// Nodes side by side or one above the other.
    Split(Split),
}

/// Nodes that share an area side by side or one above the other, each in proportion to its
/// [`share`](SplitChild::share).
#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    /// Names the split.
    pub id: SplitId,
    /// Which way the children are laid out.
    pub direction: Direction,
    /// The children, at least two, from left to right or from top to bottom.
    pub children: Vec<SplitChild>,
}

/// A node of a split, with its share of the split's area.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitChild {
    /// The child's share, finite and above zero. A child of share 2 is twice as wide (or tall)
    /// as one of share 1, so the charts keep their proportions when the window resizes.
    pub share: f64,
    /// The chart or split.
    pub node: LayoutNode,
}

/// Which way a split lays out its children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Side by side, the first on the left.
    LeftToRight,
    /// One above the other, the first at the top.
    TopToBottom,
}

/// Which side of a chart [`ChartLayout::split`] puts the new chart on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Left of the chart, or above it.
    Before,
    /// Right of the chart, or below it.
    After,
}

/// The divider between two neighbouring children of a split: children `after` and `after + 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Divider {
    /// The split the divider is in.
    pub split: SplitId,
    /// The index of the child left of or above the divider.
    pub after: usize,
}

/// An area of the window in pixels: its horizontal and its vertical span.
///
/// The spans run from left to right and from top to bottom, so a chart's `x` goes to
/// [`Viewport::x_scale`] and its `y` to [`PaneLayout::pane_spans`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    /// From the left edge to the right one.
    pub x: Span,
    /// From the top edge to the bottom one.
    pub y: Span,
}

impl Area {
    /// Whether the point (`x`, `y`) is inside the area, edges included. NaN is never inside.
    #[must_use]
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (self.x.min()..=self.x.max()).contains(&x) && (self.y.min()..=self.y.max()).contains(&y)
    }
}

/// The charts of one window, as a tree of splits.
///
/// Each chart gets an [`Area`] of the window from [`areas`](Self::areas), and
/// [`chart_at`](Self::chart_at) and [`divider_at`](Self::divider_at) find what is under the
/// cursor. A dragged divider moves with [`move_divider`](Self::move_divider), and
/// [`split`](Self::split) and [`remove`](Self::remove) add and take away charts.
///
/// A layout holds a few charts, so the way to take an edit back is to keep a clone from before
/// it: that restores every share exactly, which an inverse edit couldn't always do.
///
/// To save the layout, write out [`root`](Self::root); [`ChartLayout::new`] builds it again.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartLayout {
    // Invariant: every split has at least two children, every share is finite and above zero
    // and the shares of a split add up to a finite total; chart ids are unique, split ids are
    // unique, and every id is below `u64::MAX`.
    root: LayoutNode,
    /// The next id to hand out to a new chart or split: above every id in use or used before.
    next_id: u64,
}

/// Why a chart layout couldn't be built or changed. The layout is left as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartLayoutError {
    /// The split has fewer than two children, so it divides nothing.
    LonelySplit(SplitId),
    /// A share is zero, negative, NaN or infinite, or the shares of a split add up to infinity.
    InvalidShare,
    /// A minimum size is zero, negative, NaN or infinite.
    InvalidSize,
    /// Two charts would have this id.
    DuplicateChart(ChartId),
    /// Two splits would have this id.
    DuplicateSplit(SplitId),
    /// No chart has this id.
    NoSuchChart(ChartId),
    /// No split has this id, or it has no divider at that index.
    NoSuchDivider(Divider),
    /// The chart is the only one, and a window needs one to show anything.
    LastChart,
    /// Every id has been handed out. An id is below `u64::MAX`, so the layout always has a next
    /// one to give.
    OutOfIds,
    /// A chart would be inside more than [`ChartLayout::MAX_DEPTH`] splits.
    TooDeep,
}

impl fmt::Display for ChartLayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LonelySplit(SplitId(id)) => {
                write!(f, "split {id} needs at least two children")
            }
            Self::InvalidShare => write!(
                f,
                "a share must be a finite number above zero, and a split's shares must add up \
                 to a finite total"
            ),
            Self::InvalidSize => write!(f, "a minimum size must be a finite number above zero"),
            Self::DuplicateChart(ChartId(id)) => write!(f, "two charts have the id {id}"),
            Self::DuplicateSplit(SplitId(id)) => write!(f, "two splits have the id {id}"),
            Self::NoSuchChart(ChartId(id)) => write!(f, "no chart has the id {id}"),
            Self::NoSuchDivider(Divider {
                split: SplitId(id),
                after,
            }) => write!(f, "split {id} has no divider after child {after}"),
            Self::LastChart => write!(f, "a window needs at least one chart"),
            Self::OutOfIds => write!(f, "every id has been handed out"),
            Self::TooDeep => write!(
                f,
                "a chart can be inside at most {} splits",
                ChartLayout::MAX_DEPTH
            ),
        }
    }
}

impl core::error::Error for ChartLayoutError {}

impl ChartLayout {
    /// The most splits a chart can be inside. `workspace.json` nests three levels deeper for
    /// each split and its reader stops at 64 levels (ADR 0035), so a layout 19 splits deep
    /// would save but not open again.
    pub const MAX_DEPTH: usize = 16;

    /// A layout of one chart, which gets id 0.
    #[must_use]
    pub fn single(chart: Chart) -> Self {
        Self {
            root: LayoutNode::Chart {
                id: ChartId(0),
                chart,
            },
            next_id: 1,
        }
    }

    /// A layout with the tree `root`, as [`root`](Self::root) gave it.
    ///
    /// # Errors
    ///
    /// [`ChartLayoutError::LonelySplit`] if a split has fewer than two children,
    /// [`ChartLayoutError::InvalidShare`] if a share isn't finite and above zero or a split's
    /// shares add up to infinity, [`ChartLayoutError::DuplicateChart`] or
    /// [`ChartLayoutError::DuplicateSplit`] if an id is used twice,
    /// [`ChartLayoutError::OutOfIds`] if an id is `u64::MAX`, and
    /// [`ChartLayoutError::TooDeep`] if a chart is inside more than
    /// [`MAX_DEPTH`](Self::MAX_DEPTH) splits.
    pub fn new(root: LayoutNode) -> Result<Self, ChartLayoutError> {
        let mut ids = Ids::default();
        ids.check(&root, 0)?;
        let next_id = ids.finish()?;
        Ok(Self { root, next_id })
    }

    /// The tree of splits and charts.
    #[must_use]
    pub fn root(&self) -> &LayoutNode {
        &self.root
    }

    /// The charts, in reading order: a split's first child before its second, so from left to
    /// right and from top to bottom.
    #[must_use]
    pub fn charts(&self) -> Vec<(ChartId, &Chart)> {
        let mut charts = Vec::new();
        self.root
            .visit_charts(&mut |id, chart| charts.push((id, chart)));
        charts
    }

    /// The chart named `id`.
    #[must_use]
    pub fn chart(&self, id: ChartId) -> Option<&Chart> {
        self.charts()
            .into_iter()
            .find(|&(one, _)| one == id)
            .map(|(_, chart)| chart)
    }

    /// The chart named `id`, to change its viewport, panes, link group or symbol.
    pub fn chart_mut(&mut self, id: ChartId) -> Option<&mut Chart> {
        self.root.chart_mut(id)
    }

    /// Puts `chart` beside the chart named `next_to`, on the side `place` says, and returns its
    /// id. The two then share the area `next_to` had, half each.
    ///
    /// If `next_to` is already in a split of `direction`, the new chart joins that split, so
    /// three charts side by side are one split of three and each divider moves on its own.
    /// Otherwise `next_to` becomes a new split of the two.
    ///
    /// # Errors
    ///
    /// [`ChartLayoutError::NoSuchChart`] if no chart has the id,
    /// [`ChartLayoutError::OutOfIds`] if every id has been handed out,
    /// [`ChartLayoutError::TooDeep`] if the new split would put the charts inside more than
    /// [`MAX_DEPTH`](Self::MAX_DEPTH) splits, and [`ChartLayoutError::InvalidShare`] if
    /// `next_to`'s share is too small to halve.
    pub fn split(
        &mut self,
        next_to: ChartId,
        direction: Direction,
        place: Place,
        chart: Chart,
    ) -> Result<ChartId, ChartLayoutError> {
        // The split may not be needed, but checking for both ids up front keeps the layout as
        // it was on an error.
        if self.next_id >= u64::MAX - 1 {
            return Err(ChartLayoutError::OutOfIds);
        }
        let chart_id = ChartId(self.next_id);
        let split_id = SplitId(self.next_id + 1);
        let insert = Insert {
            next_to,
            split_id,
            direction,
            place,
            new: LayoutNode::Chart {
                id: chart_id,
                chart,
            },
        };
        let added = match &mut self.root {
            LayoutNode::Chart { id, .. } if *id == next_to => {
                insert.pair(&mut self.root);
                Added::Split
            }
            LayoutNode::Chart { .. } => Added::Nothing,
            LayoutNode::Split(split) => split.add(insert, 1)?,
        };
        match added {
            Added::Nothing => return Err(ChartLayoutError::NoSuchChart(next_to)),
            Added::Chart => self.next_id = chart_id.0.saturating_add(1),
            Added::Split => self.next_id = split_id.0.saturating_add(1),
        }
        Ok(chart_id)
    }

    /// Removes the chart named `id` and returns it. Its neighbour before it, or after it if it
    /// was first, takes its share, and a split left with one child gives way to that child.
    ///
    /// # Errors
    ///
    /// [`ChartLayoutError::NoSuchChart`] if no chart has the id, and
    /// [`ChartLayoutError::LastChart`] if it is the only chart.
    pub fn remove(&mut self, id: ChartId) -> Result<Chart, ChartLayoutError> {
        let removed = match &mut self.root {
            LayoutNode::Chart { id: only, .. } if *only == id => {
                return Err(ChartLayoutError::LastChart);
            }
            LayoutNode::Chart { .. } => None,
            LayoutNode::Split(split) => split.remove(id),
        };
        let chart = removed.ok_or(ChartLayoutError::NoSuchChart(id))?;
        collapse(&mut self.root);
        Ok(chart)
    }

    /// The area of each chart, in the order of [`charts`](Self::charts), when the window's
    /// charts take up `window`.
    ///
    /// Neighbours share their edge, and the charts cover `window` without gaps; an app that
    /// draws dividers insets the charts itself.
    #[must_use]
    pub fn areas(&self, window: Area) -> Vec<(ChartId, Area)> {
        let mut areas = Vec::new();
        self.root.visit_areas(window, &mut |node, area| {
            if let LayoutNode::Chart { id, .. } = node {
                areas.push((*id, area));
            }
        });
        areas
    }

    /// The chart under the point (`x`, `y`). An edge two charts share belongs to the one listed
    /// first by [`charts`](Self::charts). Returns `None` if the point is NaN or outside
    /// `window`.
    #[must_use]
    pub fn chart_at(&self, x: f64, y: f64, window: Area) -> Option<ChartId> {
        self.areas(window)
            .into_iter()
            .find(|(_, area)| area.contains(x, y))
            .map(|(id, _)| id)
    }

    /// Every divider, with the line it is drawn on: an [`Area`] with no width for a divider
    /// between charts side by side, and no height for one between charts one above the other.
    /// Outer splits come before the splits inside them.
    #[must_use]
    pub fn dividers(&self, window: Area) -> Vec<(Divider, Area)> {
        self.divider_lines(window)
            .into_iter()
            .map(|(divider, _, line)| (divider, line))
            .collect()
    }

    /// The divider within `tolerance` pixels of the point (`x`, `y`), for the app to start a
    /// drag. The nearest wins, and on a tie the one listed first by
    /// [`dividers`](Self::dividers). A point past either end of a divider's line doesn't hit
    /// it. Returns `None` if the point is NaN.
    #[must_use]
    pub fn divider_at(&self, x: f64, y: f64, window: Area, tolerance: f64) -> Option<Divider> {
        self.divider_lines(window)
            .into_iter()
            .filter_map(|(divider, direction, line)| {
                let distance = distance_to_line(line, direction, x, y)?;
                (distance <= tolerance).then_some((divider, distance))
            })
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(divider, _)| divider)
    }

    /// Moves `divider` by `by` pixels, as when the user drags it, and returns whether it moved.
    ///
    /// `window` is the area given to [`areas`](Self::areas), and a positive `by` moves the
    /// divider right or down. Only the two children on either side of it change, and each keeps
    /// at least `min_size` pixels. The divider stays where it is when the children can't both
    /// keep `min_size` or are at it already, or when `by` is NaN or infinite.
    ///
    /// # Errors
    ///
    /// [`ChartLayoutError::NoSuchDivider`] if no split has the id or it has no divider at that
    /// index, and [`ChartLayoutError::InvalidSize`] if `min_size` isn't finite and above zero.
    pub fn move_divider(
        &mut self,
        divider: Divider,
        by: f64,
        window: Area,
        min_size: f64,
    ) -> Result<bool, ChartLayoutError> {
        if !(min_size.is_finite() && min_size > 0.0) {
            return Err(ChartLayoutError::InvalidSize);
        }
        let mut found = None;
        self.root.visit_areas(window, &mut |node, area| {
            if let LayoutNode::Split(split) = node
                && split.id == divider.split
            {
                found = Some(area);
            }
        });
        let missing = ChartLayoutError::NoSuchDivider(divider);
        let area = found.ok_or(missing)?;
        let split = self.root.split_mut(divider.split).ok_or(missing)?;
        let pixels = split.direction.span(area);
        split.move_divider(divider.after, by, pixels, min_size)
    }

    /// [`dividers`](Self::dividers), with the direction of each one's split.
    fn divider_lines(&self, window: Area) -> Vec<(Divider, Direction, Area)> {
        let mut dividers = Vec::new();
        self.root.visit_areas(window, &mut |node, area| {
            if let LayoutNode::Split(split) = node {
                dividers.extend(split.divider_lines(area));
            }
        });
        dividers
    }

    /// The charts in `group`, in the order of [`charts`](Self::charts).
    #[must_use]
    pub fn charts_in(&self, group: LinkGroup) -> Vec<ChartId> {
        self.charts()
            .into_iter()
            .filter(|(_, chart)| chart.link == Some(group))
            .map(|(id, _)| id)
            .collect()
    }

    /// The other charts in the link group of the chart named `id`: those whose crosshair
    /// follows its crosshair and whose symbol follows its symbol. Empty if the chart is in no
    /// group or doesn't exist.
    #[must_use]
    pub fn linked(&self, id: ChartId) -> Vec<ChartId> {
        let Some(group) = self.chart(id).and_then(|chart| chart.link) else {
            return Vec::new();
        };
        let mut charts = self.charts_in(group);
        charts.retain(|&one| one != id);
        charts
    }

    /// Sets the symbol of the chart named `id` and of every chart [`linked`](Self::linked) to
    /// it. Returns each chart whose symbol changed with the symbol it had, in the order of
    /// [`charts`](Self::charts): the app builds those charts' sources again, and can set the old
    /// symbols back to take the change back.
    ///
    /// # Errors
    ///
    /// [`ChartLayoutError::NoSuchChart`] if no chart has the id.
    pub fn set_symbol(
        &mut self,
        id: ChartId,
        symbol: Option<&str>,
    ) -> Result<Vec<(ChartId, Option<String>)>, ChartLayoutError> {
        let link = self
            .chart(id)
            .ok_or(ChartLayoutError::NoSuchChart(id))?
            .link;
        let mut changed = Vec::new();
        self.root.visit_charts_mut(&mut |one, chart| {
            let follows = one == id || (link.is_some() && chart.link == link);
            if follows && chart.symbol.as_deref() != symbol {
                let old = core::mem::replace(&mut chart.symbol, symbol.map(String::from));
                changed.push((one, old));
            }
        });
        Ok(changed)
    }
}

impl Direction {
    /// The span of `area` this direction lays children out along.
    fn span(self, area: Area) -> Span {
        match self {
            Self::LeftToRight => area.x,
            Self::TopToBottom => area.y,
        }
    }

    /// `area` with its span along this direction replaced by `span`.
    fn with_span(self, area: Area, span: Span) -> Area {
        match self {
            Self::LeftToRight => Area { x: span, ..area },
            Self::TopToBottom => Area { y: span, ..area },
        }
    }
}

/// A chart for [`Split::add`] to put beside another, as [`ChartLayout::split`] describes.
struct Insert {
    /// The chart to put it beside.
    next_to: ChartId,
    /// The id to give a split, if one is made.
    split_id: SplitId,
    direction: Direction,
    place: Place,
    /// The new chart.
    new: LayoutNode,
}

impl Insert {
    /// Replaces `node` with a split that holds `node` and the new chart, half each, with the
    /// new chart on the side `place` says.
    fn pair(self, node: &mut LayoutNode) {
        let empty = LayoutNode::Split(Split {
            id: self.split_id,
            direction: self.direction,
            children: Vec::new(),
        });
        let old = core::mem::replace(node, empty);
        let (first, second) = match self.place {
            Place::Before => (self.new, old),
            Place::After => (old, self.new),
        };
        if let LayoutNode::Split(split) = node {
            split.children = vec![
                SplitChild {
                    share: 1.0,
                    node: first,
                },
                SplitChild {
                    share: 1.0,
                    node: second,
                },
            ];
        }
    }
}

/// What [`Split::add`] did.
enum Added {
    /// No chart had the id.
    Nothing,
    /// The new chart joined a split.
    Chart,
    /// The new chart and its neighbour became a new split.
    Split,
}

impl Split {
    /// Adds the new chart beside the chart named `insert.next_to`, somewhere under this split,
    /// which is inside `depth` splits counting itself.
    fn add(&mut self, insert: Insert, depth: usize) -> Result<Added, ChartLayoutError> {
        let next_to = insert.next_to;
        let index = self
            .children
            .iter()
            .position(|child| matches!(child.node, LayoutNode::Chart { id, .. } if id == next_to));
        let Some(index) = index else {
            return self.add_below(insert, depth);
        };
        let same_direction = self.direction == insert.direction;
        let Some(child) = self.children.get_mut(index) else {
            return Ok(Added::Nothing);
        };
        if !same_direction {
            if depth >= ChartLayout::MAX_DEPTH {
                return Err(ChartLayoutError::TooDeep);
            }
            insert.pair(&mut child.node);
            return Ok(Added::Split);
        }
        let share = child.share / 2.0;
        if share <= 0.0 {
            return Err(ChartLayoutError::InvalidShare);
        }
        child.share = share;
        let at = match insert.place {
            Place::Before => index,
            Place::After => index.saturating_add(1),
        };
        let node = insert.new;
        self.children.insert(at, SplitChild { share, node });
        Ok(Added::Chart)
    }

    /// [`add`](Self::add) for a chart in one of this split's child splits.
    fn add_below(&mut self, insert: Insert, depth: usize) -> Result<Added, ChartLayoutError> {
        // The new chart moves into the one child split that holds the chart, so find that
        // child first.
        let holder = self
            .children
            .iter_mut()
            .find_map(|child| match &mut child.node {
                LayoutNode::Split(split) if split.holds(insert.next_to) => Some(split),
                LayoutNode::Split(_) | LayoutNode::Chart { .. } => None,
            });
        match holder {
            Some(split) => split.add(insert, depth.saturating_add(1)),
            None => Ok(Added::Nothing),
        }
    }

    fn holds(&self, id: ChartId) -> bool {
        self.children.iter().any(|child| child.node.holds(id))
    }

    /// Removes the chart named `id` from somewhere under this split, as [`ChartLayout::remove`]
    /// describes. A child split left with one child is collapsed here; this split itself is
    /// collapsed by its caller.
    fn remove(&mut self, id: ChartId) -> Option<Chart> {
        let index = self
            .children
            .iter()
            .position(|child| matches!(child.node, LayoutNode::Chart { id: one, .. } if one == id));
        let Some(index) = index else {
            return self.children.iter_mut().find_map(|child| {
                let LayoutNode::Split(split) = &mut child.node else {
                    return None;
                };
                let chart = split.remove(id)?;
                collapse(&mut child.node);
                Some(chart)
            });
        };
        let removed = self.children.remove(index);
        if let Some(neighbour) = self.children.get_mut(index.saturating_sub(1)) {
            neighbour.share += removed.share;
        }
        match removed.node {
            LayoutNode::Chart { chart, .. } => Some(chart),
            LayoutNode::Split(_) => None,
        }
    }

    /// The area of each child when this split takes up `area`, in the order of the children.
    /// The last child ends exactly at the end of `area`, so rounding leaves no gap.
    fn child_areas(&self, area: Area) -> Vec<Area> {
        let pixels = self.direction.span(area);
        let total: f64 = self.children.iter().map(|child| child.share).sum();
        let last = self.children.len().saturating_sub(1);
        let mut before = 0.0;
        let mut start = pixels.start;
        let mut areas = Vec::with_capacity(self.children.len());
        for (i, child) in self.children.iter().enumerate() {
            before += child.share;
            let end = if i == last {
                pixels.end
            } else {
                pixels.start + (pixels.end - pixels.start) * (before / total)
            };
            areas.push(self.direction.with_span(area, Span::new(start, end)));
            start = end;
        }
        areas
    }

    /// The line of each divider of this split when it takes up `area`.
    fn divider_lines(&self, area: Area) -> Vec<(Divider, Direction, Area)> {
        let areas = self.child_areas(area);
        areas
            .iter()
            .take(areas.len().saturating_sub(1))
            .enumerate()
            .map(|(after, child)| {
                let edge = self.direction.span(*child).end;
                let line = self.direction.with_span(area, Span::new(edge, edge));
                let divider = Divider {
                    split: self.id,
                    after,
                };
                (divider, self.direction, line)
            })
            .collect()
    }

    /// Moves the divider after child `after` by `by` pixels, when the split spans `pixels`
    /// along its direction, as [`ChartLayout::move_divider`] describes.
    fn move_divider(
        &mut self,
        after: usize,
        by: f64,
        pixels: Span,
        min_size: f64,
    ) -> Result<bool, ChartLayoutError> {
        let total: f64 = self.children.iter().map(|child| child.share).sum();
        let pixels_per_share = (pixels.end - pixels.start).abs() / total;
        let missing = ChartLayoutError::NoSuchDivider(Divider {
            split: self.id,
            after,
        });
        let pair = self.children.get_mut(after..=after.saturating_add(1));
        let Some([first, second]) = pair else {
            return Err(missing);
        };
        if !(by.is_finite() && pixels_per_share.is_finite()) {
            return Ok(false);
        }
        let pair_share = first.share + second.share;
        let highest = pair_share * pixels_per_share - min_size;
        if min_size > highest {
            return Ok(false);
        }
        let first_pixels = (first.share * pixels_per_share + by).clamp(min_size, highest);
        let new_first = first_pixels / pixels_per_share;
        // Taken from the pair's total rather than from pixels, so the pair keeps its share of
        // the split however many times the divider is dragged.
        let new_second = pair_share - new_first;
        // A `min_size` far below a pixel can round a share to zero, which breaks the invariant.
        if new_first <= 0.0 || new_second <= 0.0 {
            return Ok(false);
        }
        #[expect(
            clippy::float_cmp,
            reason = "any change at all is a move the app may want to take back"
        )]
        if new_first == first.share {
            return Ok(false);
        }
        first.share = new_first;
        second.share = new_second;
        Ok(true)
    }
}

impl LayoutNode {
    fn holds(&self, id: ChartId) -> bool {
        match self {
            Self::Chart { id: one, .. } => *one == id,
            Self::Split(split) => split.holds(id),
        }
    }

    /// Calls `visit` with each chart in reading order.
    fn visit_charts<'a>(&'a self, visit: &mut impl FnMut(ChartId, &'a Chart)) {
        match self {
            Self::Chart { id, chart } => visit(*id, chart),
            Self::Split(split) => {
                for child in &split.children {
                    child.node.visit_charts(visit);
                }
            }
        }
    }

    /// Calls `visit` with each chart in reading order, to change it.
    fn visit_charts_mut(&mut self, visit: &mut impl FnMut(ChartId, &mut Chart)) {
        match self {
            Self::Chart { id, chart } => visit(*id, chart),
            Self::Split(split) => {
                for child in &mut split.children {
                    child.node.visit_charts_mut(visit);
                }
            }
        }
    }

    /// Calls `visit` with each node and its area when this node takes up `area`, a split before
    /// its children.
    fn visit_areas(&self, area: Area, visit: &mut impl FnMut(&Self, Area)) {
        visit(self, area);
        if let Self::Split(split) = self {
            for (child, child_area) in split.children.iter().zip(split.child_areas(area)) {
                child.node.visit_areas(child_area, visit);
            }
        }
    }

    fn chart_mut(&mut self, id: ChartId) -> Option<&mut Chart> {
        match self {
            Self::Chart { id: one, chart } => (*one == id).then_some(chart),
            Self::Split(split) => split
                .children
                .iter_mut()
                .find_map(|child| child.node.chart_mut(id)),
        }
    }

    fn split_mut(&mut self, id: SplitId) -> Option<&mut Split> {
        let Self::Split(split) = self else {
            return None;
        };
        if split.id == id {
            return Some(split);
        }
        split
            .children
            .iter_mut()
            .find_map(|child| child.node.split_mut(id))
    }
}

/// Replaces `node`, if it is a split with one child left, by that child.
fn collapse(node: &mut LayoutNode) {
    let LayoutNode::Split(split) = node else {
        return;
    };
    if split.children.len() != 1 {
        return;
    }
    if let Some(only) = split.children.pop() {
        *node = only.node;
    }
}

/// How far the point (`x`, `y`) is from `line`, the line of a divider in a split of
/// `direction`. `None` if the point is past either end of the line or NaN.
fn distance_to_line(line: Area, direction: Direction, x: f64, y: f64) -> Option<f64> {
    let within = |span: Span, at: f64| (span.min()..=span.max()).contains(&at);
    match direction {
        Direction::LeftToRight => within(line.y, y).then(|| (x - line.x.start).abs()),
        Direction::TopToBottom => within(line.x, x).then(|| (y - line.y.start).abs()),
    }
    .filter(|distance| !distance.is_nan())
}

/// The ids [`ChartLayout::new`] has seen, to check that none is used twice.
#[derive(Default)]
struct Ids {
    charts: Vec<ChartId>,
    splits: Vec<SplitId>,
    /// Above every id seen.
    next: u64,
}

impl Ids {
    /// Checks `node`, which is inside `depth` splits, and collects its ids.
    fn check(&mut self, node: &LayoutNode, depth: usize) -> Result<(), ChartLayoutError> {
        match node {
            LayoutNode::Chart { id, .. } => {
                self.charts.push(*id);
                self.use_id(id.0)
            }
            LayoutNode::Split(split) => {
                if split.children.len() < 2 {
                    return Err(ChartLayoutError::LonelySplit(split.id));
                }
                if depth >= ChartLayout::MAX_DEPTH {
                    return Err(ChartLayoutError::TooDeep);
                }
                self.splits.push(split.id);
                self.use_id(split.id.0)?;
                check_shares(&split.children)?;
                split
                    .children
                    .iter()
                    .try_for_each(|child| self.check(&child.node, depth.saturating_add(1)))
            }
        }
    }

    /// The first id to hand out, once no id turns out to be used twice. The ids are sorted
    /// rather than searched one by one, since `ChartLayout::new` reads files a user may have
    /// edited, and a split of many charts would take quadratic time.
    fn finish(mut self) -> Result<u64, ChartLayoutError> {
        self.charts.sort_unstable();
        self.splits.sort_unstable();
        if let Some(id) = first_repeat(&self.charts) {
            return Err(ChartLayoutError::DuplicateChart(id));
        }
        if let Some(id) = first_repeat(&self.splits) {
            return Err(ChartLayoutError::DuplicateSplit(id));
        }
        Ok(self.next)
    }

    fn use_id(&mut self, id: u64) -> Result<(), ChartLayoutError> {
        if id == u64::MAX {
            return Err(ChartLayoutError::OutOfIds);
        }
        self.next = self.next.max(id.saturating_add(1));
        Ok(())
    }
}

/// The first id of sorted `ids` that appears twice.
fn first_repeat<T: Copy + PartialEq>(ids: &[T]) -> Option<T> {
    ids.windows(2).find_map(|pair| match pair {
        [a, b] if a == b => Some(*a),
        _ => None,
    })
}

fn check_shares(children: &[SplitChild]) -> Result<(), ChartLayoutError> {
    let each_valid = children
        .iter()
        .all(|child| child.share.is_finite() && child.share > 0.0);
    let total: f64 = children.iter().map(|child| child.share).sum();
    if each_valid && total.is_finite() {
        Ok(())
    } else {
        Err(ChartLayoutError::InvalidShare)
    }
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests;
