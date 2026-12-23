//! The tool plugins the app loaded and the one it made active, which the shell's Installed lists
//! so a rail can show the drawing tools and mark the active one (ADR 0048, ADR 0064).

use achart_abi::shell::ToolPlugin;
use achart_chart::DrawingPane;
use achart_core::{ChartId, Graph};
use achart_draw::Command;
use achart_draw::input::{Input, Key, KeyState, NamedKey};
use achart_host::manifest::Role;
use achart_host::tools::{Editor, Plot, Response, Tool};
use achart_host::{Limits, NoHostCalls, PluginTool, Runtime as _, read_manifest};
use achart_host_wasmtime::WasmtimePlugin;
use achart_view::PaneLayout;
use std::collections::BTreeMap;

use super::{FUEL_PER_REQUEST, Host, MEMORY_BYTES};
use crate::DesktopError;

impl Host {
    /// Starts the tool plugin in `wasm` and returns its id, the kind of drawing it makes.
    /// Each request gets [`FUEL_PER_REQUEST`]. The instance has [`MEMORY_BYTES`] of memory
    /// and no host calls.
    ///
    /// The shell doesn't hear of it until the app sends Installed again with
    /// [`shell_installed`](Self::shell_installed).
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if the manifest doesn't read or wasmtime can't compile or
    /// start the module, [`DesktopError::NotATool`] if the plugin has no tool role, and
    /// [`DesktopError::AlreadyLoaded`] if a tool of its id is.
    pub fn load_tool_plugin(&mut self, wasm: &[u8]) -> Result<String, DesktopError> {
        let manifest = read_manifest(wasm)?;
        if !manifest.roles.contains(&Role::Tool) {
            return Err(DesktopError::NotATool(manifest.id));
        }
        if self.drawings.plugins.contains_key(&manifest.id) {
            return Err(DesktopError::AlreadyLoaded(manifest.id));
        }
        let module = self.runtime.load(wasm)?;
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let instance = self.runtime.instantiate(&module, limits, NoHostCalls)?;
        let listing = ToolPlugin {
            name: manifest.display_name().to_owned(),
            icon: manifest.icon,
            plugin: manifest.id.clone(),
        };
        let id = manifest.id;
        let tool = PluginTool::new(instance, &id, FUEL_PER_REQUEST);
        self.drawings.plugins.insert(id.clone(), (listing, tool));
        self.forget_removal_if_back(&id);
        Ok(id)
    }

    /// Makes the loaded tool plugin `tool` the one the next press on a chart draws with, or
    /// makes none active with `None`. Changing tools cancels a gesture in progress.
    /// [`Windows::draw_window`](crate::Windows::draw_window) supplies the plot frames for
    /// drawing. [`Windows::input`](crate::Windows::input) clears the tool on completion or Escape.
    ///
    /// The shell gets Installed again if that changed what it has, so its rail marks the tool
    /// on the next View. A tool loaded since the shell's last Installed stays unmarked, since
    /// that Installed doesn't list it, until the app sends Installed again with
    /// [`shell_installed`](Self::shell_installed).
    ///
    /// # Errors
    ///
    /// [`DesktopError::NotATool`] if no tool plugin of that id is loaded, and the active tool
    /// stays as it was.
    pub fn set_active_tool(&mut self, tool: Option<&str>) -> Result<(), DesktopError> {
        if let Some(tool) = tool
            && !self.drawings.plugins.contains_key(tool)
        {
            return Err(DesktopError::NotATool(tool.to_owned()));
        }
        if self.active_tool() != tool {
            for chart in self.drawings.charts.values_mut() {
                if chart.editor.armed().is_some() || chart.editor.captured().is_some() {
                    chart.editor = Editor::new(TOLERANCE);
                }
            }
        }
        self.active_tool = tool.map(ToOwned::to_owned);
        self.refresh_installed_states();
        Ok(())
    }

    /// The active tool plugin's id, if one is active.
    #[must_use]
    pub fn active_tool(&self) -> Option<&str> {
        self.active_tool.as_deref()
    }

    /// Each loaded tool plugin, by id, with its display name and icon, as Installed lists them.
    pub(super) fn tool_list(&self) -> Vec<ToolPlugin> {
        self.drawings
            .plugins
            .values()
            .map(|(listing, _)| listing.clone())
            .collect()
    }
}

/// Same hit radius as a chart series, in logical pixels.
const TOLERANCE: f64 = 4.0;

type LoadedTool = PluginTool<WasmtimePlugin<NoHostCalls>>;

#[derive(Default)]
pub(crate) struct Drawings {
    /// Each loaded tool plugin by id, with what Installed says of it.
    pub(super) plugins: BTreeMap<String, (ToolPlugin, LoadedTool)>,
    pub(super) charts: BTreeMap<ChartId, ChartEditor>,
}

pub(super) struct ChartEditor {
    editor: Editor,
    // Hit test against the frames on screen, including the measured axis gutters.
    panes: Vec<DrawingPane>,
}

fn plot(chart: ChartId, pane: &DrawingPane) -> Option<Plot<'_>> {
    let (_, frame) = pane.axes.first()?;
    Some(Plot {
        chart,
        pane: pane.pane,
        frame,
        axes: &pane.axes,
    })
}

impl Drawings {
    /// Export uses the active editor but leaves its on-screen hit frames intact.
    pub(crate) fn export_overlay(
        &self,
        graph: &Graph,
        id: ChartId,
    ) -> impl FnMut(DrawingPane) -> Vec<Command> {
        let idle = Editor::new(TOLERANCE);
        let editor = self.charts.get(&id).map(|chart| &chart.editor);
        let tools: Vec<_> = self
            .plugins
            .values()
            .map(|(_, tool)| -> &dyn Tool { tool })
            .collect();
        move |pane| {
            plot(id, &pane)
                .and_then(|plot| editor.unwrap_or(&idle).draw(graph, &tools, &plot).ok())
                .map_or_else(Vec::new, |layer| layer.commands)
        }
    }

    pub(crate) fn overlay(
        &mut self,
        graph: &Graph,
        id: ChartId,
    ) -> impl FnMut(DrawingPane) -> Vec<Command> {
        let chart = self.charts.entry(id).or_insert_with(|| ChartEditor {
            editor: Editor::new(TOLERANCE),
            panes: Vec::new(),
        });
        chart.panes.clear();
        let tools: Vec<_> = self
            .plugins
            .values()
            .map(|(_, tool)| -> &dyn Tool { tool })
            .collect();
        move |pane| {
            let commands = plot(id, &pane)
                .and_then(|plot| chart.editor.draw(graph, &tools, &plot).ok())
                .map_or_else(Vec::new, |layer| layer.commands);
            chart.panes.push(pane);
            commands
        }
    }
}

impl Host {
    pub(super) fn forget_tool(&mut self, id: &str) {
        if self.active_tool() == Some(id) {
            self.active_tool = None;
        }
        for chart in self.drawings.charts.values_mut() {
            let selected = chart
                .editor
                .selected()
                .and_then(|id| self.graph.drawing(id));
            if chart.editor.armed() == Some(id)
                || selected.is_some_and(|drawing| drawing.tool == id)
            {
                chart.editor = Editor::new(TOLERANCE);
            }
        }
    }

    /// Drops the drawing in progress on the chart `id`, and returns whether there was one. The tool
    /// stays active for a fresh press.
    ///
    /// This is for when the release may never come, as when the window loses focus, and for when the
    /// drawing's pane may be gone.
    pub(crate) fn cancel_drawing_drag(&mut self, id: ChartId) -> bool {
        if let Some(chart) = self.drawings.charts.get_mut(&id)
            && chart.editor.captured().is_some()
        {
            chart.editor = Editor::new(TOLERANCE);
            return true;
        }
        false
    }

    /// Drops every draft, as [`cancel_drawing_drag`](Self::cancel_drawing_drag) does, after an undo
    /// or a redo, which can remove the pane a drawing is in progress on.
    pub(super) fn cancel_drawing_drags(&mut self) {
        let charts: Vec<ChartId> = self.drawings.charts.keys().copied().collect();
        for id in charts {
            self.cancel_drawing_drag(id);
        }
    }

    pub(crate) fn drawing_captured(&self, id: ChartId) -> bool {
        self.drawings
            .charts
            .get(&id)
            .is_some_and(|chart| chart.editor.captured().is_some())
    }

    /// Gives `input` to the drawings of the chart `id`, which has the panes `panes`, and returns
    /// whether they used it.
    ///
    /// The frames are those of the last draw. A pane that has gone since, as when an undo removes
    /// it, takes no drawing.
    pub(crate) fn drawing_input(&mut self, id: ChartId, panes: &PaneLayout, input: &Input) -> bool {
        if let Input::Key(event) = input
            && event.state == KeyState::Pressed
            && event.key == Key::Named(NamedKey::Escape)
            && self.active_tool.is_some()
        {
            // Escape drops both the draft and the rail's tool in one press.
            return self.set_active_tool(None).is_ok();
        }
        let Some(chart) = self.drawings.charts.get_mut(&id) else {
            return false;
        };
        let captured = chart.editor.captured();
        let mut shown = chart
            .panes
            .iter()
            .filter(|frame| panes.pane(frame.pane).is_some());
        let pane = shown.find(|pane| {
            if let Some((_, start)) = captured {
                return pane.pane == start;
            }
            match input {
                Input::Pointer(event) => pane
                    .area
                    .contains(event.point.x.into(), event.point.y.into()),
                Input::Key(_) => !pane.axes.is_empty(),
                Input::Wheel(_) | Input::Touch(_) => false,
            }
        });
        let Some(plot) = pane.and_then(|pane| plot(id, pane)) else {
            if captured.is_some() {
                chart.editor = Editor::new(TOLERANCE);
            }
            return false;
        };
        if let Some(tool) = &self.active_tool
            && matches!(input, Input::Pointer(_))
            && captured.is_none()
        {
            chart.editor.arm(tool);
        }
        let armed = chart.editor.armed().is_some();
        let tools: Vec<_> = self
            .drawings
            .plugins
            .values()
            .map(|(_, tool)| -> &dyn Tool { tool })
            .collect();
        let response = chart.editor.handle(input, &mut self.graph, &tools, &plot);
        if response.is_err() {
            // A failed drag must release capture even if the plugin trapped.
            chart.editor = Editor::new(TOLERANCE);
            return true;
        }
        if armed && chart.editor.armed().is_none() {
            return self.set_active_tool(None).is_ok();
        }
        response == Ok(Response::Used)
    }
}

#[cfg(test)]
mod tests {
    use super::{ChartId, DrawingPane, Drawings, Graph};
    use achart_chart::Size;
    use achart_core::PaneId;

    #[test]
    fn export_does_not_replace_the_editors_hit_frames() {
        let graph = Graph::new();
        let mut drawings = Drawings::default();
        let id = ChartId(3);
        let pane = |size: Size| DrawingPane {
            pane: PaneId(1),
            area: size.area(),
            axes: Vec::new(),
        };
        let live = Size::new(300, 180);
        drawings.overlay(&graph, id)(pane(live));
        drawings.export_overlay(&graph, id)(pane(Size::new(900, 600)));
        let kept = &drawings.charts[&id].panes;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].area, live.area());
    }
}
