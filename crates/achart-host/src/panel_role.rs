//! Runs a panel plugin's messages between steps, on the instance its node runs (ADR 0063).

use achart_abi::panel::{
    AppData, Event, Handled, PanelRequest, PanelResponse, ThemeValues, View, Viewed,
};
use achart_core::Licence;
use achart_draw::input::{Input, Key, NamedKey};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::link::PanelMessage;
use crate::node::call_export;
use crate::{NodeLink, Plugin, PluginError, RefusedOrders, RequestedOrder};

/// One plugin instance that a panel's [`PluginNode`](crate::PluginNode) and its
/// [`PluginPanel`] share. Clones share the instance. It holds an `Rc`, so the node and the
/// panel stay on one thread.
///
/// A call that fails, by a trap, running out of fuel, passing its deadline or breaking the ABI,
/// may leave the plugin's memory half changed, so every later call through any clone fails with
/// the same error. A panel's failed View fails its node's next Update, and a failed Update
/// fails the panel's next message, as ADR 0063 says: the panel is the node. A backend's
/// refusal to set a deadline says nothing about the instance, so it fails no later call.
pub struct SharedPlugin<P>(Rc<Shared<P>>);

struct Shared<P> {
    plugin: RefCell<P>,
    /// The call that failed, after which the plugin isn't called again.
    failed: RefCell<Option<PluginError>>,
}

impl<P> SharedPlugin<P> {
    /// Shares `plugin`, which nothing has failed in yet.
    #[must_use]
    pub fn new(plugin: P) -> Self {
        Self(Rc::new(Shared {
            plugin: RefCell::new(plugin),
            failed: RefCell::new(None),
        }))
    }

    /// The error of the call that failed in the plugin, if one did.
    #[must_use]
    pub fn failed(&self) -> Option<PluginError> {
        self.0.failed.try_borrow().ok()?.clone()
    }

    /// Runs `run` on the plugin, unless a call failed before or the plugin is already busy,
    /// and remembers the error if `run` fails.
    fn with<T>(
        &self,
        run: impl FnOnce(&mut P) -> Result<T, PluginError>,
    ) -> Result<T, PluginError> {
        if let Some(error) = self.failed() {
            return Err(error);
        }
        let mut plugin = self.0.plugin.try_borrow_mut().map_err(|_busy| busy())?;
        let result = run(&mut plugin);
        if let (Err(error), Ok(mut failed)) = (&result, self.0.failed.try_borrow_mut()) {
            *failed = Some(error.clone());
        }
        result
    }
}

impl<P> Clone for SharedPlugin<P> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<P> fmt::Debug for SharedPlugin<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedPlugin")
            .field("failed", &self.failed())
            .finish_non_exhaustive()
    }
}

impl<P: Plugin> Plugin for SharedPlugin<P> {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        self.with(|plugin| plugin.call(name, args))
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        self.with(|plugin| plugin.read(ptr, buffer))
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        self.with(|plugin| plugin.write(ptr, bytes))
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.with(|plugin| plugin.set_fuel(fuel))
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        self.with(|plugin| plugin.fuel())
    }

    fn memory_refused(&self) -> bool {
        self.0
            .plugin
            .try_borrow()
            .is_ok_and(|plugin| plugin.memory_refused())
    }

    fn set_deadline(&mut self, ticks: Option<u64>) -> Result<Option<u64>, PluginError> {
        if let Some(error) = self.failed() {
            return Err(error);
        }
        let mut plugin = self.0.plugin.try_borrow_mut().map_err(|_busy| busy())?;
        plugin.set_deadline(ticks)
    }
}

/// A panel plugin's side between steps: the Theme, View, Input and App data messages, sent to
/// the instance its node runs (ADR 0063, ADR 0102).
///
/// The app starts the plugin, shares it with [`SharedPlugin::new`], builds the node with
/// [`PluginNode::new`](crate::PluginNode::new) and [`Role::Panel`](achart_abi::manifest::Role)
/// on one clone and puts it in the graph, and keeps a `PluginPanel` on the other with the
/// node's link. Each message runs on a fresh tank of the node's `fuel`, so a panel that loops
/// stops at the same point every time. A restart, a settings edit that replaces the node, or a
/// reload builds a new instance for the node, so the app builds a new `PluginPanel` on it too
/// (#304).
///
/// Each message's fuel and time go into the node's [`Meter`](crate::Meter), apart from its
/// updates, which [`Meter::take_panel`](crate::Meter::take_panel) gives (#455). A message whose
/// fuel couldn't be set never reached the plugin, and isn't recorded.
///
/// The plugin's own error answer, and an answer that doesn't decode or answers another
/// request, fail only that message. A failed call (a trap, running out of fuel, passing the
/// deadline, or a broken buffer) fails the plugin, so its node's next Update fails too, and the
/// app shows the panel's notice with restart and close.
///
/// While the plugin answers a Theme, a View or an App data, its
/// [`HostServices`](crate::HostServices) refuse every host call but a log, a text measure and
/// `can_order`. During an Input it may make any call its grants allow, with the licence of what its
/// node read by its last Update, and the results of the pending ones arrive in its next Update.
#[derive(Debug)]
pub struct PluginPanel<P> {
    plugin: SharedPlugin<P>,
    link: NodeLink,
    fuel: u64,
    /// The deadline of each export call during a View, in the backend's ticks, if the app
    /// gives one.
    view_deadline: Option<u64>,
}

impl<P: Plugin> PluginPanel<P> {
    /// The panel of the node whose plugin is `plugin` and whose link is `link`, giving each
    /// message `fuel`, the fuel the node gives each request.
    #[must_use]
    pub fn new(plugin: SharedPlugin<P>, link: NodeLink, fuel: u64) -> Self {
        Self {
            plugin,
            link,
            fuel,
            view_deadline: None,
        }
    }

    /// Makes the panel's Views stop after `ticks` of the backend's clock, besides running out
    /// of fuel. As [`Limits::deadline_ticks`](crate::Limits::deadline_ticks) does, the deadline
    /// counts from the start of each export call the View makes, such as `call`, not from the
    /// start of the View. A call it stops fails the panel, so in live use the app sets a deadline
    /// far past the View's budget. It sets none in tests and replays, which never ask for a View.
    /// Every other call keeps the deadline the plugin was started with.
    ///
    /// # Errors
    ///
    /// The backend's refusal, if it has no deadlines, or the error of an earlier failed call.
    /// The panel then keeps the deadline it had and stays usable.
    pub fn set_view_deadline(&mut self, ticks: u64) -> Result<(), PluginError> {
        // Set and put back at once, so a backend without deadlines says so now rather than at
        // the first View.
        let previous = self.plugin.set_deadline(Some(ticks))?;
        self.plugin.set_deadline(previous)?;
        self.view_deadline = Some(ticks);
        Ok(())
    }

    /// The error of the call that failed in the plugin, if one did, during a panel message or
    /// one of its node's.
    #[must_use]
    pub fn failed(&self) -> Option<PluginError> {
        self.plugin.failed()
    }

    /// Sends the theme's resolved lengths and durations, before the first View and whenever
    /// one of them changes. Ask for a View after it.
    ///
    /// # Errors
    ///
    /// The [`PanelCallError`] of the message.
    pub fn theme(&mut self, values: ThemeValues) -> Result<(), PanelCallError> {
        let answer = self.ask(PanelMessage::Theme, &PanelRequest::Theme(values))?;
        let PanelResponse::Done = answer else {
            return Err(wrong_answer("Theme", &answer));
        };
        Ok(())
    }

    /// Asks what to draw in the panel's area: the draw list in its own pixels, its title, the
    /// focused text field and a popover.
    ///
    /// # Errors
    ///
    /// The [`PanelCallError`] of the message. After a [`PanelCallError::Plugin`] or
    /// [`PanelCallError::Answer`], the app draws the panel's last list with an error mark and
    /// asks again at the next redraw.
    pub fn view(&mut self, view: View) -> Result<Viewed, PanelCallError> {
        let request = PanelRequest::View(view);
        let answer = match self.view_deadline {
            Some(ticks) => {
                self.with_deadline(ticks, |panel| panel.ask(PanelMessage::View, &request))?
            }
            None => self.ask(PanelMessage::View, &request)?,
        };
        let PanelResponse::Viewed(viewed) = answer else {
            return Err(wrong_answer("View", &answer));
        };
        Ok(viewed)
    }

    /// Sends one input event, in the panel's pixels, and returns what it did. After an answer
    /// with `wake`, the app wakes the panel's node with `Graph::wake`, and after one with
    /// `redraw` it asks for a View.
    ///
    /// # Errors
    ///
    /// The [`PanelCallError`] of the message. The app then treats the event as not used, and an
    /// order the panel requested in it goes nowhere.
    pub fn input(&mut self, mut event: Event) -> Result<Handled, PanelCallError> {
        hide_menu_from_abi_11_plugins(&mut event);
        // The panel's calls may carry what it read out of the app, so they get the licence of
        // what its node read by its last Update, as the node's own calls do (ADR 0016).
        self.link.read_licence().set(self.link.last_read());
        let waited = self.link.panel_orders().borrow_mut().begin_event(&event);
        let answer = self.ask(PanelMessage::Input, &PanelRequest::Input(event));
        let mut orders = self.link.panel_orders().borrow_mut();
        let is_handled = matches!(answer, Ok(PanelResponse::Handled(_)));
        orders.end_event(waited, !is_handled, self.link.inbox());
        drop(orders);
        self.link.read_licence().set(None);
        let answer = answer?;
        let PanelResponse::Handled(handled) = answer else {
            return Err(wrong_answer("Input", &answer));
        };
        Ok(handled)
    }

    /// Hands the panel `data`, which the app set and whose content `licence` covers (ADR 0102).
    /// Send it before the first View and whenever it changes, and ask for a View after it.
    ///
    /// The panel [holds the licence](Self::hold_licence) before the message goes out.
    ///
    /// # Errors
    ///
    /// The [`PanelCallError`] of the message. A plugin built before App data existed answers
    /// with an error, which fails only this message.
    pub fn app_data(&mut self, data: AppData, licence: Licence) -> Result<(), PanelCallError> {
        self.hold_licence(licence);
        let answer = self.ask(PanelMessage::AppData, &PanelRequest::AppData(data))?;
        let PanelResponse::Done = answer else {
            return Err(wrong_answer("App data", &answer));
        };
        Ok(())
    }

    /// Adds `licence` to what the panel's node has received, as for data it already has whose
    /// licence turns out stricter. The services then refuse its network calls if the licence
    /// forbids redistribution, and its copies if it forbids export, for as long as the instance
    /// runs (ADR 0016).
    pub fn hold_licence(&self, licence: Licence) {
        self.link.inbox().receive_licence(licence);
    }

    /// Connects the panel to a broker, under a number the app gives each connection, and returns
    /// whether that changed anything (ADR 0105). After a change ask for a View, so the plugin
    /// notices: it asks with [`HostRequest::CanOrder`](achart_abi::HostRequest::CanOrder). The
    /// number it has already changes nothing. A panel isn't connected at first.
    ///
    /// Never use a number again: not for another broker, nor for the same one after it was changed
    /// or the panel was disconnected. A change ends every
    /// press the user holds in the panel, so none that was made with the old broker in view orders
    /// at the new one. What the app hasn't [taken](Self::take_orders) yet isn't sent.
    #[must_use = "after a change the panel needs a View"]
    pub fn connect_orders(&self, connection: u64) -> bool {
        self.set_connection(Some(connection))
    }

    /// Ends the panel's connection to a broker, and returns whether it had one. Otherwise it does
    /// what [`connect_orders`](Self::connect_orders) does.
    #[must_use = "after a change the panel needs a View"]
    pub fn disconnect_orders(&self) -> bool {
        self.set_connection(None)
    }

    fn set_connection(&self, connection: Option<u64>) -> bool {
        let mut orders = self.link.panel_orders().borrow_mut();
        orders.connect(connection, self.link.inbox())
    }

    /// Says that the user meant the press of the next [`input`](Self::input) for the panel's
    /// window, so the panel may request an order in it (ADR 0105). It holds for that one event.
    /// Without it the host refuses with [`OrderRefusal::WindowNotInFront`](crate::OrderRefusal),
    /// since a press that only brought the window to the front reaches the panel like any other.
    pub fn let_next_input_order(&self) {
        let mut orders = self.link.panel_orders().borrow_mut();
        orders.let_next_event_order();
    }

    /// Ends every press the user holds in the panel: a button, a finger or a key gives it no
    /// request for an order until it goes down again. Call it when the panel leaves its window or
    /// loses the keyboard. The panel hears nothing of it.
    pub fn end_presses(&self) {
        self.link.panel_orders().borrow_mut().end_presses();
    }

    /// Takes what the panel has requested in the user's name since the last call (ADR 0105), at
    /// most one for each press or key. Take it after each Input: what the panel requests goes
    /// nowhere else.
    #[must_use]
    pub fn take_orders(&self) -> Vec<RequestedOrder> {
        let mut orders = self.link.panel_orders().borrow_mut();
        orders.take(self.link.inbox())
    }

    /// Takes how many requests for an order the host has refused the panel since the last call, and
    /// why, or `None` if it has refused none. The app never hears of these from
    /// [`take_orders`](Self::take_orders).
    #[must_use]
    pub fn take_refused_orders(&self) -> Option<RefusedOrders> {
        self.link.panel_orders().borrow_mut().take_refused()
    }

    /// Runs `ask` with the plugin's deadline set to `ticks`, and puts the deadline back after.
    fn with_deadline(
        &mut self,
        ticks: u64,
        ask: impl FnOnce(&mut Self) -> Result<PanelResponse, PanelCallError>,
    ) -> Result<PanelResponse, PanelCallError> {
        let previous = self
            .plugin
            .set_deadline(Some(ticks))
            .map_err(PanelCallError::Failed)?;
        let answer = ask(self);
        let restored = self.plugin.set_deadline(previous);
        let answer = answer?;
        restored.map_err(PanelCallError::Failed)?;
        Ok(answer)
    }

    /// Sends `request` as `message` and returns the plugin's answer, or why there is none.
    fn ask(
        &mut self,
        message: PanelMessage,
        request: &PanelRequest,
    ) -> Result<PanelResponse, PanelCallError> {
        let request = request
            .encode()
            .map_err(|_too_large| PanelCallError::TooLarge)?;
        let meter = self.link.meter();
        let started_at_tick = meter.read_clock();
        self.link.set_panel_message(Some(message));
        let answer = self.plugin.set_fuel(self.fuel).map(|()| {
            let answer = call_export(&mut self.plugin, &request);
            // Read before the answer is checked, so a message that fails is recorded too. A
            // call that ran out of fuel spent all of it; another failed call leaves the gauge
            // unreadable, and the fuel unknown.
            let spent = if matches!(answer, Err(PluginError::OutOfFuel)) {
                Some(self.fuel)
            } else {
                let left = self.plugin.fuel().ok();
                left.map(|left| self.fuel.saturating_sub(left))
            };
            (answer, spent)
        });
        self.link.set_panel_message(None);
        let answer = match answer {
            Ok((answer, spent)) => {
                meter.record_panel(message, started_at_tick, spent);
                answer
            }
            Err(error) => Err(error),
        };
        // A plugin that is busy refuses the message too, but no call into it failed.
        if let Err(error) = &answer
            && self.plugin.failed().is_some()
        {
            self.link.stop_record().note_error(error);
        }
        match PanelResponse::decode(&answer.map_err(PanelCallError::Failed)?) {
            Ok(PanelResponse::Error(message)) => Err(PanelCallError::Plugin(message)),
            Ok(response) => Ok(response),
            Err(error) => Err(PanelCallError::Answer(format!(
                "couldn't decode the plugin's answer: {error}"
            ))),
        }
    }
}

/// Why a message to a [`PluginPanel`] failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelCallError {
    /// The plugin answered with this error. Only this message failed.
    Plugin(String),
    /// The plugin's answer didn't decode, such as one naming a theme token this host doesn't
    /// know, or answered another request. Only this message failed.
    Answer(String),
    /// The call failed in the plugin: a trap, running out of fuel, passing the deadline, or a
    /// buffer that breaks the ABI. The panel's node has failed too, and every later message
    /// fails with this.
    Failed(PluginError),
    /// The request has a list or a string longer than `u32::MAX`, which the ABI can't carry.
    TooLarge,
}

impl fmt::Display for PanelCallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugin(message) | Self::Answer(message) => f.write_str(message),
            Self::Failed(error) => write!(f, "{error}"),
            Self::TooLarge => f.write_str("the request is too large for the ABI"),
        }
    }
}

impl core::error::Error for PanelCallError {}

/// The error for an answer of the wrong kind to `request`.
fn wrong_answer(request: &str, answer: &PanelResponse) -> PanelCallError {
    let name = match answer {
        PanelResponse::Done => "done",
        PanelResponse::Viewed(_) => "a view",
        PanelResponse::Handled(_) => "a handled input",
        PanelResponse::Error(_) => "an error",
    };
    PanelCallError::Answer(format!("the plugin answered {request} with {name}"))
}

/// The error for a call while the plugin is already answering one, which the host never makes.
fn busy() -> PluginError {
    PluginError::Trap("the plugin is already answering".into())
}

/// Replaces Menu with `Key::Other` in both key fields of panel and shell input.
///
/// ABI 11 plugins built before Menu had tag 30 reject the whole event. The manifest
/// doesn't distinguish those decoders, so keep this conversion until the next ABI version.
pub(crate) fn hide_menu_from_abi_11_plugins(event: &mut Event) {
    if let Event::Input(Input::Key(event)) = event {
        for key in [&mut event.key, &mut event.unmodified] {
            if *key == Key::Named(NamedKey::ContextMenu) {
                *key = Key::Other;
            }
        }
    }
}

#[cfg(test)]
mod clipboard_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod tests;
