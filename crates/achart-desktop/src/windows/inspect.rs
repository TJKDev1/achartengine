//! Inspect maps a point of a window to what drew it: a chart's part, a panel, a drawing of the
//! shell or the lines between the charts, with the settings and theme tokens behind it and the
//! layer that set each (ADR 0093).
//!
//! A chart is drawn again to find its part. Nothing else is: Inspect walks the lists the window
//! keeps, as the panels and the shell last gave them and before the window resolved their tokens,
//! in the order [`Windows::draw_window`] composes them. A normal draw records nothing for
//! Inspect, so a window that nobody inspects pays nothing.

use achart_abi::shell::Item;
use achart_chart::{Part, naming_settings};
use achart_core::{ChartId, NodeId};
use achart_draw::inspect::{Probe, tokens_on, topmost};
use achart_draw::theme::{Origin, Theme, Token, Value};
use achart_draw::{Command, Paint, Point, Rect};
use achart_host::Source;

use super::panels::{POPOVER_STEP, in_area, notice, over_window, panel_list};
use super::shell::{Frame, node_number};
use super::{ChartWindow, WindowKey, Windows};
use crate::{DesktopError, Host, LayerTarget, LogicalSize, Subject};

/// How many pixels beyond a line's edge still count as the line, so a divider one pixel wide can
/// be pointed at. The same as `INSPECT_TOLERANCE` in `achart-chart`'s `chart/inspect.rs`, which
/// a chart's lines take; change the two together.
const INSPECT_TOLERANCE: f32 = 2.0;

/// What drew a point of a window, from [`Windows::inspect`].
#[derive(Clone, Debug, PartialEq)]
pub struct Inspection {
    /// What drew it.
    pub object: InspectedObject,
    /// The command on top at the point.
    pub command: Command,
    /// The command's theme tokens, colour first, each with the theme layer its value came from.
    pub tokens: Vec<InspectedToken>,
    /// The settings of the series or panel that gave the command its colour or dashes, in name
    /// order, with the layers that set them. Empty for an object with no settings, and for a
    /// colour no setting gave.
    pub settings: Vec<InspectedSetting>,
}

/// The object of a window that drew a point (ADR 0093).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectedObject {
    /// A part of one of the window's charts, which names the series for a series' list or
    /// its legend line.
    Chart {
        /// The graph's chart.
        chart: ChartId,
        /// The part of the chart.
        part: Part,
    },
    /// The lines between the window's charts.
    ChartDividers,
    /// A panel, its surface, its list, its popover or the notice of a panel that failed.
    Panel {
        /// The panel's node.
        node: NodeId,
        /// The id of the plugin it runs.
        plugin: String,
    },
    /// A drawing of the shell that arranges the window.
    Shell {
        /// The id of the shell's plugin.
        plugin: String,
    },
}

/// A token a command draws with, and the theme layer that set it (ADR 0060).
#[derive(Clone, Debug, PartialEq)]
pub struct InspectedToken {
    /// The token.
    pub token: Token,
    /// The base or the layer of the object's theme whose value won.
    pub origin: Origin,
    /// That layer's name, such as "This chart", or `None` for the base.
    pub layer: Option<String>,
    /// The value as written there, such as `{color.up}` or `#26a69a`.
    pub value: Value,
}

/// A setting that names a command's colour or dashes, and the layers of its stack that set it
/// (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct InspectedSetting {
    /// Whose setting it is.
    pub subject: Subject,
    /// The field's name.
    pub field: String,
    /// The layer whose value won, or `None` for the kind's default.
    pub source: Option<LayerTarget>,
    /// Every layer holding a value for it, topmost first, as "Why this value?" lists them.
    pub setters: Vec<LayerTarget>,
}

impl Windows {
    /// What drew `point` in the window `key`, `size` pixels large, as
    /// [`draw_window`](Self::draw_window) draws it with `theme`: the object, the command on top
    /// there, its tokens with their theme layers, and the settings that named its colour or
    /// dashes with their settings layers. `None` if the window isn't open, or the point is on
    /// none of the objects, such as on the host's own controls: the plain window's bar and its
    /// dropdown, the Shells button and the marks of hidden panels in the title bar.
    ///
    /// A chart draws again to find its part, with its series' last lists. Panels and the shell
    /// aren't asked for a View: Inspect reads the lists they last gave (ADR 0093). Before the
    /// window first draws, its panels and shell have given nothing, and only the charts are
    /// found.
    ///
    /// # Errors
    ///
    /// As [`ChartView::inspect`](achart_chart::ChartView::inspect).
    pub fn inspect(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        point: Point,
        theme: &Theme,
    ) -> Result<Option<Inspection>, DesktopError> {
        let plain = self.plain_bar_mode(host).is_some();
        let Some(window) = self.open.get(&key) else {
            return Ok(None);
        };
        if on_host_controls(window, point) {
            return Ok(None);
        }
        let layers = window_layers(window, host, (size, plain), theme);
        let Some((drawer, command, tokens)) = topmost_layer(&layers, point, host) else {
            return Ok(None);
        };
        let (object, settings) = match drawer {
            Drawer::Charts => return self.inspect_chart(host, (key, size), point, theme),
            Drawer::Dividers => (InspectedObject::ChartDividers, Vec::new()),
            Drawer::Panel(node) => {
                let plugin = host.panel_plugin(node).unwrap_or_default().into();
                let settings = inspected_settings(host, Subject::Node(node), &command);
                (InspectedObject::Panel { node, plugin }, settings)
            }
            Drawer::Shell => {
                let plugin = host.running_shell_plugin().unwrap_or_default().into();
                (InspectedObject::Shell { plugin }, Vec::new())
            }
        };
        Ok(Some(Inspection {
            object,
            command,
            tokens,
            settings,
        }))
    }

    /// What has the keyboard in the window `key`, `size` pixels large, inspected as
    /// [`inspect`](Self::inspect) inspects a point, with the point it was inspected at, where
    /// the app shows the card. This is keyboard Inspect, which the reserved chord
    /// [`ReservedAction::Inspect`](crate::ReservedAction::Inspect) asks for (ADR 0093).
    ///
    /// A focused text field of a panel or the shell is inspected at its middle, and a focused
    /// panel one pixel inside its top left corner. A chart with the keyboard is inspected one
    /// pixel inside its own top left corner, where its background lies, by the chart alone, so
    /// a line between charts next to the corner can't take it. `None` if the window isn't open,
    /// nothing has its keyboard, or the shell has it with no text field.
    ///
    /// # Errors
    ///
    /// As [`inspect`](Self::inspect).
    pub fn inspect_focused(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        theme: &Theme,
    ) -> Result<Option<(Point, Inspection)>, DesktopError> {
        let found = match self.keyboard_focus(host, key, size) {
            None => return Ok(None),
            Some(Focused::Window(point)) => (point, self.inspect(host, (key, size), point, theme)?),
            Some(Focused::Chart(point)) => {
                let found = self.inspect_chart(host, (key, size), point, theme)?;
                (point, found)
            }
        };
        let (point, found) = found;
        Ok(found.map(|found| (point, found)))
    }

    /// What has the keyboard of the window `key`, `size` pixels large, and where keyboard
    /// Inspect looks at it.
    fn keyboard_focus(
        &self,
        host: &Host,
        key: WindowKey,
        size: LogicalSize<u32>,
    ) -> Option<Focused> {
        if let Some(text) = self.text_area(host, key) {
            let field = text.field;
            let middle = Point::new(field.x + field.width / 2.0, field.y + field.height / 2.0);
            return Some(Focused::Window(middle));
        }
        let window = self.open.get(&key)?;
        let state = &window.panel_state;
        if state.shell_keys(host.running_shell()) {
            return None;
        }
        // One pixel in, as the edge may be shared with a neighbour.
        let inside = |rect: Rect| Point::new(rect.x + 1.0, rect.y + 1.0);
        if let Some(node) = state.focus.filter(|node| state.has_keyboard(*node)) {
            let shown = window.shown_panels();
            let placed = shown.iter().find(|placed| placed.node == node)?;
            return Some(Focused::Window(inside(placed.area)));
        }
        let chart = window.focus()?;
        let area = window.area(chart, size)?;
        Some(Focused::Chart(inside(rect_of(area))))
    }

    /// What drew `point` of the chart under it in the window `key`, `size` pixels large, from
    /// the chart's inspect draw.
    fn inspect_chart(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        point: Point,
        theme: &Theme,
    ) -> Result<Option<Inspection>, DesktopError> {
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(None);
        };
        let x = f64::from(point.x);
        let y = f64::from(point.y);
        let Some((id, area)) = window
            .chart_areas(size)
            .into_iter()
            .find(|(_, area)| area.contains(x, y))
        else {
            return Ok(None);
        };
        let (Some(layout), Some(view)) = (window.layout.as_ref(), window.views.get_mut(&id)) else {
            return Ok(None);
        };
        let Some(chart) = layout.chart(id) else {
            return Ok(None);
        };
        let theme = window
            .themed
            .charts
            .get(&id)
            .or(window.themed.window.as_ref())
            .unwrap_or(theme);
        let _fonts = host.enter_theme(theme);
        let (graph, series, measure) = host.measured_draw_parts();
        let found = view.inspect(
            (graph, series),
            (id, chart),
            (area, point),
            (theme, measure),
        )?;
        let Some(found) = found else {
            return Ok(None);
        };
        let tokens = found
            .tokens
            .iter()
            .map(|token| inspected_token(theme, *token))
            .collect();
        let settings = found
            .part
            .series()
            .map(|series| inspected_settings(host, Subject::Series(series), &found.command))
            .unwrap_or_default();
        Ok(Some(Inspection {
            object: InspectedObject::Chart {
                chart: id,
                part: found.part,
            },
            command: found.command,
            tokens,
            settings,
        }))
    }
}

/// What has a window's keyboard, and the point keyboard Inspect looks at.
#[derive(Clone, Copy, Debug)]
enum Focused {
    /// A text field or a panel, inspected through the window's layers.
    Window(Point),
    /// A chart, inspected by the chart's own inspect draw.
    Chart(Point),
}

/// What drew a top-level command of a window's list.
#[derive(Clone, Copy, Debug)]
enum Drawer {
    /// The charts, which the chart under the point names more closely.
    Charts,
    /// The lines between the charts.
    Dividers,
    /// A panel, by its node.
    Panel(NodeId),
    /// The shell, by one of its drawings.
    Shell,
}

/// A top-level command of a window's list as Inspect walks it, with its tokens unresolved.
struct Layer<'a> {
    drawer: Drawer,
    /// The theme its tokens resolve with.
    theme: &'a Theme,
    /// The step of the ladder of surfaces it is drawn on.
    step: u8,
    /// The command, a clip around what the object drew.
    list: Command,
}

/// The layer of `layers` drawn on top at `point`, the last with a command there, with that
/// command and its tokens.
fn topmost_layer(
    layers: &[Layer<'_>],
    point: Point,
    host: &Host,
) -> Option<(Drawer, Command, Vec<InspectedToken>)> {
    layers.iter().rev().find_map(|layer| {
        let _fonts = host.enter_theme(layer.theme);
        let probe = Probe {
            theme: layer.theme,
            measure: host.measurer(),
            tolerance: INSPECT_TOLERANCE,
        };
        let found = topmost(core::slice::from_ref(&layer.list), point, &probe)?;
        let tokens = tokens_on(found.command, layer.step)
            .into_iter()
            .map(|token| inspected_token(layer.theme, token))
            .collect();
        Some((layer.drawer, found.command.clone(), tokens))
    })
}

/// The layers of `window`, `size` pixels large, drawn with the app's `theme`, bottom first, in
/// the order [`Windows::draw_window`] draws them: in the plain window or without a shell's
/// items, the charts with their dividers, then the panels; with a shell's items, each item in
/// its order. The focused panel's popover comes last in both.
///
/// The charts are a fill over each chart's area, standing for the chart's own list, which fills
/// its area with its background.
fn window_layers<'a>(
    window: &'a ChartWindow,
    host: &'a Host,
    (size, plain): (LogicalSize<u32>, bool),
    theme: &'a Theme,
) -> Vec<Layer<'a>> {
    let window_theme = window.themed.window.as_ref().unwrap_or(theme);
    let _fonts = host.enter_theme(window_theme);
    let mut panels = panel_layers(window, host, size, window_theme);
    let mut layers = match window.arranged().filter(|_| !plain) {
        None => {
            let mut layers = chart_layers(window, size, window_theme, None);
            layers.extend(panels.lists.into_iter().filter_map(|(_, layer)| layer));
            layers
        }
        Some(arranged) => {
            let mut layers = Vec::new();
            // As `compose_arranged`, which draws the charts at the first item that shows them.
            let mut charts_shown = false;
            for item in &arranged.items {
                match item {
                    Item::Drawing { step, commands, .. } => {
                        // The shell laid its drawings out with the app's lengths.
                        layers.extend(shell_drawing(arranged.frame, (*step, commands), theme));
                    }
                    Item::Charts { area, .. } if !charts_shown => {
                        charts_shown = true;
                        layers.extend(chart_layers(window, size, window_theme, Some(*area)));
                    }
                    Item::Charts { .. } => {}
                    Item::Panel { node, .. } => layers.extend(panels.take(*node)),
                }
            }
            layers
        }
    };
    layers.extend(panels.popover);
    layers
}

/// A drawing of the shell, its `commands` on `step`, clipped to the content area and to the
/// title-bar area of `frame`, drawn with `theme`.
fn shell_drawing<'a>(
    frame: Frame,
    (step, commands): (u8, &[Command]),
    theme: &'a Theme,
) -> impl Iterator<Item = Layer<'a>> {
    core::iter::once(frame.content)
        .chain(frame.title_bar)
        .map(move |rect| Layer {
            drawer: Drawer::Shell,
            theme,
            step,
            list: clipped(rect, commands.to_vec()),
        })
}

/// The charts of `window`, `size` pixels large, and the lines between them, drawn with `theme`
/// and clipped to `clip` if the shell gave them an area.
fn chart_layers<'a>(
    window: &ChartWindow,
    size: LogicalSize<u32>,
    theme: &'a Theme,
    clip: Option<Rect>,
) -> Vec<Layer<'a>> {
    let in_clip = |list: Command| match clip {
        Some(rect) => clipped(rect, vec![list]),
        None => list,
    };
    let layer = |drawer, list| Layer {
        drawer,
        theme,
        step: 0,
        list: in_clip(list),
    };
    let rects: Vec<Rect> = window
        .chart_areas(size)
        .into_iter()
        .map(|(_, area)| rect_of(area))
        .collect();
    let charts = (!rects.is_empty()).then_some(Command::FillRects {
        color: Paint::Surface(0),
        rects,
    });
    let charts = charts.map(|list| layer(Drawer::Charts, list));
    let dividers = window
        .dividers(size)
        .map(|list| layer(Drawer::Dividers, list));
    charts.into_iter().chain(dividers).collect()
}

/// The shown panels' lists and the focused panel's popover, as Inspect walks them.
struct PanelLayers<'a> {
    /// Each shown panel's list, in the order the window draws them. A shell's items take each
    /// one once, leaving `None`.
    lists: Vec<(NodeId, Option<Layer<'a>>)>,
    popover: Option<Layer<'a>>,
}

impl<'a> PanelLayers<'a> {
    /// Takes the list of the shown panel whose node the shell's items give as `number`, if it
    /// is shown and wasn't taken yet.
    fn take(&mut self, number: u64) -> Option<Layer<'a>> {
        self.lists
            .iter_mut()
            .find(|(shown, _)| node_number(*shown) == number)
            .and_then(|(_, layer)| layer.take())
    }
}

/// The lists of `window`'s shown panels, as the window last drew them in a window of `size`
/// with `theme` but with their tokens: each panel's last View on its surface, a failed panel's
/// notice, and the popover of the panel with the keyboard.
fn panel_layers<'a>(
    window: &ChartWindow,
    host: &'a Host,
    size: LogicalSize<u32>,
    theme: &'a Theme,
) -> PanelLayers<'a> {
    let state = &window.panel_state;
    let mut layers = PanelLayers {
        lists: Vec::new(),
        popover: None,
    };
    for placed in window.shown_panels() {
        let node = placed.node;
        let panel = |step, list| Layer {
            drawer: Drawer::Panel(node),
            theme,
            step,
            list,
        };
        let commands = if let Some(viewed) = host.panel_viewed(node) {
            if state.has_keyboard(node)
                && let Some(popover) = &viewed.popover
            {
                let window_size = (size.width, size.height);
                let list = over_window(placed.area, window_size, popover.commands.clone());
                layers.popover = Some(panel(POPOVER_STEP, list));
            }
            let error = state.drew_error_mark(node);
            panel_list(placed.area, &viewed.commands, error, theme)
        } else if let Some(failure) = host.panel_failure(node) {
            let focus = state.notice_focus(node);
            let width = placed.area.width;
            let (failed, _buttons) = notice(failure, width, theme, host.measurer(), focus);
            panel_list(placed.area, &failed, false, theme)
        } else {
            continue;
        };
        let list = panel(placed.step, in_area(placed.area, commands));
        layers.lists.push((node, Some(list)));
    }
    layers
}

/// Whether `point` is on what the plain window draws of its own over the content, its bar and
/// its open dropdown, which Inspect doesn't name. The host's controls in the title bar, the
/// Shells button and the marks of hidden panels, need no check: the host keeps them out of the
/// areas it gives the shell, the charts and the panels, so nothing Inspect names lies under them.
fn on_host_controls(window: &ChartWindow, point: Point) -> bool {
    window.panel_state.plain.holds_host_ui(point)
}

/// `commands` clipped to `rect`, in the window's pixels.
fn clipped(rect: Rect, commands: Vec<Command>) -> Command {
    Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect,
        commands,
    }
}

/// `area` as a rectangle in the window's pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a window's pixels fit an f32, as the areas were made from them"
)]
pub(super) fn rect_of(area: achart_view::Area) -> Rect {
    Rect {
        x: area.x.start as f32,
        y: area.y.start as f32,
        width: (area.x.end - area.x.start) as f32,
        height: (area.y.end - area.y.start) as f32,
    }
}

/// `token` with where `theme` took its value from.
fn inspected_token(theme: &Theme, token: Token) -> InspectedToken {
    let source = theme.source(token);
    let layer = match source.origin {
        Origin::Base => None,
        Origin::Layer { index, .. } => theme.layers().get(index).map(|layer| layer.name.clone()),
    };
    InspectedToken {
        token,
        origin: source.origin,
        layer,
        value: source.value,
    }
}

/// The settings of `subject` that name the colour or dashes of `command`, with their layers.
/// Empty if its stack doesn't resolve, as for a kind with no settings schema.
fn inspected_settings(host: &Host, subject: Subject, command: &Command) -> Vec<InspectedSetting> {
    let (Ok(resolved), Ok(stack)) = (host.resolve_settings(subject), host.settings_stack(subject))
    else {
        return Vec::new();
    };
    naming_settings(command, &resolved.settings)
        .into_iter()
        .map(|field| {
            let source = match resolved.source(&field) {
                Source::Base => None,
                Source::Layer(index) => stack.get(index).cloned(),
            };
            let setters = resolved
                .setters(&field)
                .iter()
                .filter_map(|index| stack.get(*index).cloned())
                .collect();
            InspectedSetting {
                subject,
                field,
                source,
                setters,
            }
        })
        .collect()
}
