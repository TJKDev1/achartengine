//! The panel role: a View of a panel of 100 widgets and an Input of one pointer event, as calls
//! into the panel test plugin through wasmtime (ADR 0063, ADR 0070).
//!
//! The panel's text is measured with the wgpu frontend's `TextMeasurer`, as the desktop host
//! measures it.

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::Settings;
use achart_draw::input::{Input, Modifiers, PointerAction, PointerEvent};
use achart_draw::theme::{Mode, Theme};
use achart_draw::{Command, Point, Rect};
use achart_frontend_wgpu::TextMeasurer;
use achart_host::manifest::Role;
use achart_host::panel::{Event, ThemeValues, View};
use achart_host::{
    Grants, HostServices, Logs, MemoryStorage, PluginNode, PluginPanel, SharedPlugin,
};

use crate::plugins::{Compiled, FUEL, Plugin, Shared};
use crate::{Error, encode};

/// The widgets the viewed panel holds (ADR 0070).
const WIDGETS: i64 = 100;

/// A panel message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelMessage {
    /// View: what to draw in the panel's area.
    View,
    /// Input: one pointer move over a button.
    Input,
}

impl PanelMessage {
    /// Every message.
    pub const ALL: [Self; 2] = [Self::View, Self::Input];

    /// The message's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Input => "input",
        }
    }
}

/// One call into the panel test plugin with 100 buttons, started, themed and viewed once.
#[derive(Debug)]
pub struct PanelCall {
    message: PanelMessage,
    panel: PluginPanel<Shared>,
    /// A point over the panel's last button, where the Input's pointer moves.
    over: Point,
    /// The panel's node, which shares the panel's instance and keeps it alive.
    _node: PluginNode<SharedPlugin<Shared>>,
}

impl PanelCall {
    /// The panel plugin, compiled, started with its Init and a Theme, and called with
    /// `message` once.
    ///
    /// # Errors
    ///
    /// If the plugin can't be built or started, or a call fails.
    pub fn new(message: PanelMessage) -> Result<Self, Error> {
        let compiled = Compiled::new(Plugin::Panel)?;
        let manifest = compiled.manifest();
        let measure =
            TextMeasurer::new().map_err(|error| Error::context("text measurer", error))?;
        let services = HostServices::new(Logs::new(), Grants::new(manifest, &manifest.permissions))
            .with_storage(
                &manifest.id,
                Rc::new(RefCell::new(MemoryStorage::new(1 << 20))),
            )
            .with_measure(Rc::new(measure));
        let link = services.link();
        let plugin = SharedPlugin::new(compiled.start(services)?);
        let settings = encode(&Settings::new().with("buttons", WIDGETS))?;
        let node = PluginNode::new(plugin.clone(), Role::Panel, &settings, FUEL, link.clone())
            .map_err(|error| Error::context("the panel's Init", error))?;
        let mut panel = PluginPanel::new(plugin, link, FUEL);
        panel
            .theme(ThemeValues::of(&Theme::new(Mode::Dark)))
            .map_err(|error| Error::context("the panel's Theme", error))?;
        let viewed = panel
            .view(view())
            .map_err(|error| Error::context("the panel's View", error))?;
        let last = viewed
            .commands
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::FillRects { rects, .. } => rects.last().copied(),
                Command::FillTriangles { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Text { .. }
                | Command::Shadow { .. }
                | Command::Clip { .. } => None,
            })
            .ok_or_else(|| Error::new("the panel drew no button"))?;
        let mut call = Self {
            message,
            panel,
            over: middle(last),
            _node: node,
        };
        call.run()?;
        Ok(call)
    }

    /// The call. Returns the commands a View drew, or whether an Input was used.
    ///
    /// # Errors
    ///
    /// If the call fails.
    pub fn run(&mut self) -> Result<usize, Error> {
        let failed = |error| Error::context("the panel plugin", error);
        match self.message {
            PanelMessage::View => {
                let viewed = self.panel.view(view()).map_err(failed)?;
                Ok(viewed.commands.len())
            }
            PanelMessage::Input => {
                let handled = self.panel.input(pointer_move(self.over)).map_err(failed)?;
                Ok(usize::from(handled.used))
            }
        }
    }
}

/// The panel's area: a side panel 1,600 by 800 pixels, focused, which holds the ten rows of
/// ten buttons.
fn view() -> View {
    View {
        width: 1_600.0,
        height: 800.0,
        step: 1,
        focused: true,
    }
}

/// The pointer moving to `point`, over the panel's last button, which the panel finds by
/// hit-testing every button it placed.
fn pointer_move(point: Point) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point,
        modifiers: Modifiers::default(),
    }))
}

/// The middle of `rect`.
fn middle(rect: Rect) -> Point {
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}
