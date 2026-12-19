//! The bus that plugins and the app publish and subscribe on (DESIGN §6.4, ADR 0029), that
//! carries requests to the services plugins provide (ADR 0046), and that takes the commands the
//! app runs to the plugins that offer them (ADR 0052).

mod commands;

use achart_abi::commands::{Availability, Invocation};
use achart_abi::services::Needed;
use achart_abi::{CallValue, Commands, ErrorKind, HostError, Services};
use achart_core::{Licence, LicenceRule};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::NodeLink;
use crate::link::{Answer, Caller, Inbox, InstanceKind, WeakInbox};
use crate::service_registry::{Dependent, Provider, ServiceRegistry, UnmetNeed};

use commands::{CommandRegistry, CommandReports, Handler};
pub use commands::{InvokeError, InvokedBy, PluginCommands};
pub(crate) use commands::{NoSuchCommand, NotAToggle};

/// How many messages the bus holds between two deliveries. A publish past it is refused, so a
/// plugin that publishes in a loop can't fill the host's memory. A [`Listener`] keeps as many.
pub const MAX_QUEUED_BUS_MESSAGES: usize = 10_000;

/// How many invocations of its commands a node may hold unread between two of its updates. They
/// have their own budget, apart from the one its subscriptions, serve calls and connections
/// share, so messages on a busy topic can't crowd out the commands the user runs. The user runs
/// commands at their own pace, and the app wakes a node whose results wait at its next frame,
/// so this many unread means the node has stopped reading them.
pub const MAX_UNREAD_INVOCATIONS: usize = 1_000;

/// How many bytes of messages the bus holds between two deliveries: 16 MiB, as many as a node
/// may hold unread ([`MAX_UNREAD_SOCKET_BYTES`](crate::MAX_UNREAD_SOCKET_BYTES)). A
/// [`Listener`] keeps as many.
pub const MAX_QUEUED_BUS_BYTES: usize = 16 << 20;

/// How many requests a node that provides services may hold without answering them. A request
/// past it fails, so a provider that never answers can't fill the host's memory.
pub const MAX_UNANSWERED_REQUESTS: usize = 10_000;

/// The licence of a message whose publisher's reads the host couldn't see: it forbids every
/// use, so the message can't carry licensed rows past the checks.
pub(crate) const UNKNOWN_LICENCE: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Forbidden,
};

/// The bus: topics that plugins and the app publish messages on, and subscribe to.
///
/// The app makes one and gives a clone to each plugin's
/// [`HostServices`](crate::HostServices) with
/// [`with_bus`](crate::HostServices::with_bus). Clones share one bus. It holds an `Rc`, so the
/// bus and the nodes stay on one thread.
///
/// A message published during a step reaches no one until the app calls
/// [`deliver`](Self::deliver) after the step. That hands each message, in the order they were
/// published, to each of its topic's subscribers, in the order they subscribed, so what a node
/// sees doesn't depend on where the graph put it. A plugin gets each message as a result of its
/// subscribe call. The app then wakes every node whose link
/// [`has_results`](crate::NodeLink::has_results), as it does for I/O results.
///
/// Each message carries the licence of what its publisher had read, and that licence joins the
/// read record of each plugin it reaches, so a message can't carry licensed rows to a plugin
/// that sends them out of the app (ADR 0029). The app's own messages allow everything.
///
/// A plugin needs the `bus` permission for each topic it publishes on or subscribes to. The app
/// needs none: [`publish`](Self::publish) and [`listen`](Self::listen) are its own.
///
/// # Services
///
/// The bus also carries requests to the services plugins provide (ADR 0046). The app installs
/// each plugin's services, from [`read_services`](crate::read_services), with
/// [`install_services`](Self::install_services) when it loads the plugin, which reports the
/// needs no installed plugin meets, and forgets them with
/// [`remove_services`](Self::remove_services). Before it removes a plugin,
/// [`dependents`](Self::dependents) lists the plugins whose needs it meets.
///
/// A plugin that needs a service sends a request through its host calls, and the bus picks the
/// provider then: the installed plugin with the highest version the need's range takes. The
/// request reaches the first node of that plugin that serves the service, at the next
/// delivery, and its answer reaches the caller at the delivery after the provider sends it. A
/// request and an answer carry the licence of what their sender held, as a message does.
///
/// The app lists a service's [`providers`](Self::providers), sends a request to the catalog of
/// one of them with [`call_catalog`](Self::call_catalog) (ADR 0067), and sends a request to
/// the palette instance of one with [`call_palette`](Self::call_palette) (ADR 0075). Catalogs
/// and palette instances serve only the app: a plugin's service call never reaches either,
/// until #322 decides how a plugin calls every provider.
///
/// # Commands
///
/// The app installs each plugin's commands, with their keybindings and menu entries, from
/// [`read_commands`](crate::read_commands), with [`install_commands`](Self::install_commands),
/// and lists them with [`commands`](Self::commands) (ADR 0052). When the user runs one,
/// [`invoke`](Self::invoke) queues it for every node of the plugin that handles commands, and
/// [`invoke_node`](Self::invoke_node) for one node. It reaches them at the next delivery, in
/// the order of the queue, as messages do.
///
/// A plugin reports whether each of its toggle commands is on, and
/// [`command_state`](Self::command_state) reads the latest report while the instance that
/// made it runs (ADR 0078).
#[derive(Clone, Debug, Default)]
pub struct Bus(Rc<RefCell<Topics>>);

#[derive(Debug, Default)]
struct Topics {
    /// The messages, requests and answers sent since the last delivery, oldest first.
    queued: VecDeque<Queued>,
    /// The bytes of the queued messages, requests and answers.
    queued_bytes: usize,
    /// The subscribers, in the order they subscribed.
    subscribers: Vec<Subscriber>,
    /// The nodes that serve a service, in the order they started.
    servers: Vec<Server>,
    registry: ServiceRegistry,
    /// The nodes that handle commands, in the order they started.
    handlers: Vec<Handler>,
    commands: CommandRegistry,
    /// What the plugins reported of their toggle commands' states (ADR 0078).
    states: CommandReports<bool>,
    /// What the plugins reported of their commands' availability (ADR 0078's amendment for
    /// #698).
    availability: CommandReports<Availability>,
}

/// What waits for the next delivery.
#[derive(Debug)]
enum Queued {
    /// A message published on `topic`.
    Message { topic: String, delivered: Delivered },
    /// A request to `service`, for a node, catalog or palette instance of `provider`,
    /// depending on `target`.
    Request {
        provider: String,
        service: String,
        target: InstanceKind,
        caller: Caller,
        delivered: Delivered,
    },
    /// The answer to a request.
    Answer {
        caller: Caller,
        delivered: Delivered,
    },
    /// A command the app ran, encoded as an [`Invocation`], for the nodes of `plugin` that
    /// handle commands, or only for the one whose inbox is `node`.
    Invocation {
        plugin: String,
        node: Option<WeakInbox>,
        invocation: Invocation,
        by: InvokedBy,
        encoded: Vec<u8>,
    },
}

/// An invocation that reached no node at a delivery, so the app tells the user the command did
/// nothing: no node it was for handled commands then, or each one it was for was gone, had
/// failed, or was over [`MAX_UNREAD_INVOCATIONS`], which fails its call.
#[derive(Clone, Debug, PartialEq)]
pub struct Unreached {
    /// The plugin whose command it was.
    pub plugin: String,
    /// The invocation.
    pub invocation: Invocation,
    /// Who started it, so the app can tell them the command reached no node.
    pub by: InvokedBy,
}

/// An instance's serve call: it takes the requests to `service` sent to `plugin` for `target`.
#[derive(Debug)]
struct Server {
    plugin: String,
    service: String,
    /// Whether this server is a node, a catalog or a palette instance.
    target: InstanceKind,
    inbox: WeakInbox,
    /// The id of the serve call.
    id: u64,
}

impl Server {
    /// Whether the node is still there and its serve call takes requests: the plugin hasn't
    /// forgotten it, and it hasn't failed.
    fn is_serving(&self) -> bool {
        self.inbox
            .upgrade()
            .is_some_and(|inbox| inbox.is_serving(self.id))
    }
}

#[derive(Debug)]
struct Subscriber {
    topic: String,
    to: Recipient,
}

#[derive(Debug)]
enum Recipient {
    /// A plugin's subscribe call, whose results go to its node's inbox. The inbox is weak, so
    /// a removed node stops getting messages without telling the bus.
    Plugin { inbox: WeakInbox, id: u64 },
    /// The app, through a [`Listener`] it holds. The bus drops the subscriber when the app
    /// drops the listener.
    App(Rc<RefCell<Mailbox>>),
}

/// A message the bus delivered to the app, with the licence of what its publisher had read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivered {
    /// The message, MessagePack in the layout its topic defines.
    pub message: Vec<u8>,
    /// What the message's rows allow. Showing it in the app is always allowed; check
    /// [`Licence::redistribute`] before sending it anywhere else.
    pub licence: Licence,
}

/// The bus is full: it holds [`MAX_QUEUED_BUS_MESSAGES`] messages, or
/// [`MAX_QUEUED_BUS_BYTES`] bytes of them, until the next delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusFull;

impl fmt::Display for BusFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the bus holds as many messages as it may until the next delivery")
    }
}

impl core::error::Error for BusFull {}

impl Bus {
    /// A bus with no subscribers and no messages.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `message` on `topic`, for the next [`deliver`](Self::deliver). The app publishes
    /// with this, and its messages allow everything; a plugin publishes through its host calls.
    ///
    /// # Errors
    ///
    /// [`BusFull`] if the queue is at [`MAX_QUEUED_BUS_MESSAGES`] or the message would take it
    /// past [`MAX_QUEUED_BUS_BYTES`].
    pub fn publish(&self, topic: &str, message: Vec<u8>) -> Result<(), BusFull> {
        self.publish_under(topic, message, Licence::default())
    }

    /// Subscribes the app to `topic`. The messages delivered on it wait in the [`Listener`]
    /// until the app takes them, and stop when it drops the listener.
    #[must_use]
    pub fn listen(&self, topic: &str) -> Listener {
        let mailbox = Rc::new(RefCell::new(Mailbox::default()));
        self.0.borrow_mut().subscribers.push(Subscriber {
            topic: topic.into(),
            to: Recipient::App(Rc::clone(&mailbox)),
        });
        Listener { mailbox }
    }

    /// Hands every queued message to its topic's subscribers, and empties the queue. Call it
    /// after each step, then wake the nodes whose links have results.
    ///
    /// A subscriber that's gone stops getting messages: an app's listener that was dropped, a
    /// plugin's subscription that it forgot, and the subscriptions of a node that was removed.
    /// So does a plugin's subscription that falls behind its node's limits, which fails it
    /// (see [`HostServices`](crate::HostServices)).
    ///
    /// It also hands each queued request to the first instance of the right kind that serves
    /// it — a node for a plugin's call, a catalog for [`call_catalog`](Self::call_catalog), or
    /// a palette instance for [`call_palette`](Self::call_palette) — and each answer to its
    /// caller. A request whose provider has no such instance fails, and one whose [`Reply`]
    /// the app dropped goes nowhere.
    /// Each invocation goes to the nodes it's for that handle commands, and it returns the
    /// invocations that reached none ([`Unreached`]), in the order the app ran them. They are at
    /// most as many as the bus holds ([`MAX_QUEUED_BUS_MESSAGES`]).
    #[must_use = "an invocation that reached no node did nothing, which the app tells the user"]
    pub fn deliver(&self) -> Vec<Unreached> {
        let mut topics = self.0.borrow_mut();
        let Topics {
            queued,
            queued_bytes,
            subscribers,
            servers,
            handlers,
            ..
        } = &mut *topics;
        *queued_bytes = 0;
        let mut unreached = Vec::new();
        for queued in queued.drain(..) {
            match queued {
                // Each `retain` hands the item to every recipient it's for, and drops one whose
                // node is gone or whose call failed now, which `receive` reports as false.
                Queued::Message { topic, delivered } => subscribers.retain(|subscriber| {
                    subscriber.topic != topic || subscriber.to.receive(&delivered)
                }),
                Queued::Request {
                    provider,
                    service,
                    target,
                    caller,
                    delivered,
                } => {
                    let to = Route {
                        provider: &provider,
                        service: &service,
                        target,
                    };
                    deliver_request(servers, &to, &caller, &delivered);
                }
                Queued::Answer { caller, delivered } => {
                    caller.answer(Ok(&delivered.message), delivered.licence);
                }
                Queued::Invocation {
                    plugin,
                    node,
                    invocation,
                    by,
                    encoded,
                } => {
                    if !deliver_invocation(handlers, &plugin, node.as_ref(), &encoded) {
                        unreached.push(Unreached {
                            plugin,
                            invocation,
                            by,
                        });
                    }
                }
            }
        }
        subscribers.retain(|subscriber| subscriber.to.is_alive());
        servers.retain(Server::is_serving);
        handlers.retain(Handler::is_handling);
        unreached
    }

    /// Records the commands `plugin` offers, with their keybindings and menu entries, in place
    /// of those it had. Call it when the app loads a plugin, with what
    /// [`read_commands`](crate::read_commands) read.
    ///
    /// It forgets the states and availability the plugin reported of its commands, which its
    /// new commands may not have.
    pub fn install_commands(&self, plugin: &str, commands: Commands) {
        let mut topics = self.0.borrow_mut();
        topics.commands.install(plugin, commands);
        topics.states.forget(plugin);
        topics.availability.forget(plugin);
    }

    /// Forgets the commands of `plugin`, and the states and availability it reported of them,
    /// when the app removes it. The invocations already queued still reach its nodes.
    pub fn remove_commands(&self, plugin: &str) {
        let mut topics = self.0.borrow_mut();
        topics.commands.remove(plugin);
        topics.states.forget(plugin);
        topics.availability.forget(plugin);
    }

    /// Whether the user can see and run `command` of `plugin`, as the plugin last reported
    /// with [`HostRequest::CommandAvailability`](achart_abi::HostRequest::CommandAvailability)
    /// (ADR 0078). [`Availability::Enabled`] until a report arrives, and
    /// once the instance that made the latest report is gone or has failed, as for
    /// [`command_state`](Self::command_state).
    #[must_use]
    pub fn command_availability(&self, plugin: &str, command: &str) -> Availability {
        self.0
            .borrow()
            .availability
            .get(plugin, command)
            .unwrap_or_default()
    }

    /// Records that the instance with `inbox`, an instance of `plugin`, reported `command`'s
    /// availability.
    ///
    /// # Errors
    ///
    /// [`NoSuchCommand`] if `plugin`'s installed commands have no `command`.
    pub(crate) fn report_availability(
        &self,
        plugin: &str,
        command: &str,
        availability: Availability,
        inbox: &Inbox,
    ) -> Result<(), NoSuchCommand> {
        let mut topics = self.0.borrow_mut();
        if topics.commands.command(plugin, command).is_none() {
            return Err(NoSuchCommand);
        }
        topics
            .availability
            .report(plugin, command, availability, inbox);
        Ok(())
    }

    /// Whether the toggle command `command` of `plugin` is on, as the plugin last reported
    /// with [`HostRequest::CommandState`](achart_abi::HostRequest::CommandState) (ADR 0078).
    /// `None` until a report arrives, and once the node or shell that made the latest report
    /// is gone or has failed, which a trap, running out of fuel or an error answer does.
    #[must_use]
    pub fn command_state(&self, plugin: &str, command: &str) -> Option<bool> {
        self.0.borrow().states.get(plugin, command)
    }

    /// Records that the instance with `inbox`, an instance of `plugin`, reported that its
    /// toggle `command` is `on`.
    ///
    /// # Errors
    ///
    /// [`NotAToggle`] if `plugin`'s installed commands have no toggle `command`.
    pub(crate) fn report_state(
        &self,
        plugin: &str,
        command: &str,
        on: bool,
        inbox: &Inbox,
    ) -> Result<(), NotAToggle> {
        let mut topics = self.0.borrow_mut();
        let toggle = topics
            .commands
            .command(plugin, command)
            .is_some_and(|declared| declared.flags.toggle);
        if !toggle {
            return Err(NotAToggle);
        }
        topics.states.report(plugin, command, on, inbox);
        Ok(())
    }

    /// The commands of every installed plugin that offers some, in the byte order of their
    /// ids, so a settings screen lists them the same way whatever order the app loaded them in.
    #[must_use]
    pub fn commands(&self) -> Vec<PluginCommands> {
        self.0.borrow().commands.list()
    }

    /// Queues `invocation` of a command of `plugin` for every node of the plugin that handles
    /// commands, in the order they started, at the next [`deliver`](Self::deliver). `by` says
    /// who started it; the host keeps it, and each node sees only the invocation. Each node it
    /// reaches gets it as a result of its handle-commands call, and the app wakes the node to
    /// read it. If no node
    /// handles commands at that delivery, the invocation goes nowhere, and
    /// [`deliver`](Self::deliver) returns it.
    ///
    /// # Errors
    ///
    /// - [`InvokeError::UnknownCommand`] if the installed commands of `plugin` don't include the
    ///   invocation's command.
    /// - [`InvokeError::UnexpectedArguments`] if the invocation carries arguments for a command
    ///   that declares no parameters (ADR 0075).
    /// - [`InvokeError::InvalidArguments`] if the arguments don't fit the command's parameters.
    /// - [`InvokeError::Unavailable`] if `by` is the user and the plugin reported the command
    ///   disabled or hidden.
    /// - [`InvokeError::Full`] if the bus is full.
    pub fn invoke(
        &self,
        plugin: &str,
        invocation: &Invocation,
        by: InvokedBy,
    ) -> Result<(), InvokeError> {
        self.queue_invocation(plugin, None, invocation, by)
    }

    /// Queues `invocation` of a command of `plugin`, started by `by`, for the node whose link is
    /// `node`, as a menu entry on that node does, if it handles commands.
    ///
    /// # Errors
    ///
    /// As [`invoke`](Self::invoke).
    pub fn invoke_node(
        &self,
        plugin: &str,
        node: &NodeLink,
        invocation: &Invocation,
        by: InvokedBy,
    ) -> Result<(), InvokeError> {
        self.queue_invocation(plugin, Some(node.inbox().downgrade()), invocation, by)
    }

    fn queue_invocation(
        &self,
        plugin: &str,
        node: Option<WeakInbox>,
        invocation: &Invocation,
        by: InvokedBy,
    ) -> Result<(), InvokeError> {
        let mut topics = self.0.borrow_mut();
        let command = topics
            .commands
            .command(plugin, &invocation.command)
            .ok_or(InvokeError::UnknownCommand)?;
        // The app's own invocations, such as an undo that runs a toggle again (#512), still
        // reach a command its plugin disabled: only the user is held to what the menus show.
        let availability = topics
            .availability
            .get(plugin, &invocation.command)
            .unwrap_or_default();
        if by == InvokedBy::User && !availability.can_run() {
            return Err(InvokeError::Unavailable(availability));
        }
        if let Some(arguments) = &invocation.arguments {
            let Some(parameters) = &command.parameters else {
                return Err(InvokeError::UnexpectedArguments);
            };
            parameters
                .check(arguments)
                .map_err(InvokeError::InvalidArguments)?;
        }
        // An invocation past `u32::MAX` would also exceed `MAX_QUEUED_BUS_BYTES`, so `Full`
        // covers it rather than adding a variant no caller sees.
        let encoded = invocation
            .encode()
            .map_err(|_too_large| InvokeError::Full)?;
        topics
            .enqueue(Queued::Invocation {
                plugin: plugin.into(),
                node,
                invocation: invocation.clone(),
                by,
                encoded,
            })
            .map_err(|BusFull| InvokeError::Full)
    }

    /// Records the services `plugin` provides and needs, in place of those it had, and
    /// returns the needs of `plugin` that no installed plugin meets. Call it when the app
    /// loads a plugin, with what [`read_services`](crate::read_services) read.
    ///
    /// Installing a provider can meet other plugins' needs, and [`unmet_needs`](Self::unmet_needs)
    /// lists those that are still unmet.
    #[must_use = "the needs no installed plugin meets are worth telling the user"]
    pub fn install_services(&self, plugin: &str, services: Services) -> Vec<UnmetNeed> {
        let mut topics = self.0.borrow_mut();
        topics.registry.install(plugin, services);
        topics.registry.unmet_needs_of(plugin)
    }

    /// Forgets the services of `plugin`, when the app removes it. Later calls don't resolve to
    /// it, and the requests already queued for it still reach its nodes that serve.
    pub fn remove_services(&self, plugin: &str) {
        self.0.borrow_mut().registry.remove(plugin);
    }

    /// The needs of the installed plugins that no installed plugin meets, by plugin id.
    #[must_use]
    pub fn unmet_needs(&self) -> Vec<UnmetNeed> {
        self.0.borrow().registry.unmet_needs()
    }

    /// Every installed plugin that provides `service`, with the version it provides, in the
    /// byte order of their ids. The app lists the sources with a catalog (ADR 0067) and the
    /// palette providers (ADR 0075) this way: those that provide the contract in a version its
    /// range takes.
    #[must_use]
    pub fn providers(&self, service: &str) -> Vec<Provider> {
        self.0.borrow().registry.providers(service)
    }

    /// Queues the app's `request` to `service` for the catalog of `plugin`, for the next
    /// [`deliver`](Self::deliver), and returns where its answer will wait (ADR 0067).
    ///
    /// The app names the plugin, since it lists every source with a catalog, while a plugin's
    /// call resolves to one provider. The delivery hands the request to the first instance of
    /// `plugin` made with [`HostServices::for_catalog`](crate::HostServices::for_catalog)
    /// that serves `service`, and never to a node or a palette instance; a plugin's own call
    /// never reaches a catalog. The catalog's answer reaches the [`Reply`] at the delivery
    /// after it answers, or the reply fails at the next delivery if no catalog of `plugin`
    /// serves `service` then. The app's request allows everything, as its messages do.
    ///
    /// Dropping the reply drops the answer, and the request too if it hasn't been delivered,
    /// so an app that stops waiting for a page throws away an answer that comes later.
    ///
    /// # Errors
    ///
    /// [`BusFull`] if the bus is full.
    pub fn call_catalog(
        &self,
        plugin: &str,
        service: &str,
        request: Vec<u8>,
    ) -> Result<Reply, BusFull> {
        let to = Route {
            provider: plugin,
            service,
            target: InstanceKind::Catalog,
        };
        let delivered = Delivered {
            message: request,
            licence: Licence::default(),
        };
        self.call_instance(to, delivered)
    }

    /// Queues the app's `request` to `service` for the palette instance of `plugin`, carrying
    /// `licence`, for the next [`deliver`](Self::deliver), and returns where its answer will
    /// wait (ADR 0075).
    ///
    /// The app names the plugin, as for [`call_catalog`](Self::call_catalog). The delivery
    /// hands the request to the first instance of `plugin` made with
    /// [`HostServices::for_palette`](crate::HostServices::for_palette) that serves `service`,
    /// and never to a node or a catalog; a plugin's own service call never reaches a palette
    /// instance. The provider's answer reaches the [`Reply`] at the delivery after it answers,
    /// or the reply fails at the next delivery if no palette instance of `plugin` serves
    /// `service` then.
    ///
    /// `licence` joins the palette instance's received licence record when the request is
    /// delivered (ADR 0046). Pass [`Licence::default()`] for `palette.search` requests and for
    /// `palette.ask` requests that carry no restricted rows, and the rows' licence for any
    /// `palette.ask` request that carries licensed data: once the instance's record forbids
    /// redistribution, its network calls are refused, and its answers carry the record.
    ///
    /// Dropping the reply drops the answer, and the request too if it hasn't been delivered.
    ///
    /// # Errors
    ///
    /// [`BusFull`] if the bus is full.
    pub fn call_palette(
        &self,
        plugin: &str,
        service: &str,
        request: Vec<u8>,
        licence: Licence,
    ) -> Result<Reply, BusFull> {
        let to = Route {
            provider: plugin,
            service,
            target: InstanceKind::Palette,
        };
        let delivered = Delivered {
            message: request,
            licence,
        };
        self.call_instance(to, delivered)
    }

    fn call_instance(&self, to: Route<'_>, delivered: Delivered) -> Result<Reply, BusFull> {
        let slot = Rc::new(RefCell::new(None));
        self.0.borrow_mut().enqueue(Queued::Request {
            provider: to.provider.into(),
            service: to.service.into(),
            target: to.target,
            caller: Caller::App(Rc::downgrade(&slot)),
            delivered,
        })?;
        Ok(Reply { slot })
    }

    /// The plugins whose needs `plugin` meets, by plugin id, with the provider each would turn
    /// to without it. An app asks before it removes `plugin`, and can warn about each
    /// dependent without a fallback.
    #[must_use]
    pub fn dependents(&self, plugin: &str) -> Vec<Dependent> {
        self.0.borrow().registry.dependents(plugin)
    }

    /// Queues `message` on `topic`, carrying `licence`.
    pub(crate) fn publish_under(
        &self,
        topic: &str,
        message: Vec<u8>,
        licence: Licence,
    ) -> Result<(), BusFull> {
        self.0.borrow_mut().enqueue(Queued::Message {
            topic: topic.into(),
            delivered: Delivered { message, licence },
        })
    }

    /// Queues `request` from `caller` of `plugin` to the provider `need` resolves to now.
    ///
    /// # Errors
    ///
    /// Failed if no installed plugin meets the need, and Too large if the bus is full.
    pub(crate) fn call_service(
        &self,
        plugin: &str,
        need: &Needed,
        request: Delivered,
        caller: Caller,
    ) -> Result<(), HostError> {
        let mut topics = self.0.borrow_mut();
        let provider = topics
            .registry
            .resolve(plugin, need, None)
            .map_err(|problem| HostError {
                kind: ErrorKind::Failed,
                message: UnmetNeed {
                    plugin: plugin.into(),
                    need: need.clone(),
                    problem,
                }
                .to_string(),
            })?;
        topics
            .enqueue(Queued::Request {
                provider: provider.plugin,
                service: need.name.clone(),
                target: InstanceKind::Node,
                caller,
                delivered: request,
            })
            .map_err(|full| HostError {
                kind: ErrorKind::TooLarge,
                message: full.to_string(),
            })
    }

    /// Queues `answer` for `caller`.
    pub(crate) fn answer(&self, caller: Caller, answer: Delivered) -> Result<(), BusFull> {
        self.0.borrow_mut().enqueue(Queued::Answer {
            caller,
            delivered: answer,
        })
    }

    /// Records that serve call `id` of the instance with `inbox` takes the requests `served`
    /// names: other plugins' for a node, [`call_catalog`](Self::call_catalog)'s for a catalog,
    /// or [`call_palette`](Self::call_palette)'s for a palette instance. Each request goes to
    /// the earliest such call still serving.
    pub(crate) fn add_server(&self, served: &Route<'_>, inbox: &Inbox, id: u64) {
        let Route {
            provider: plugin,
            service,
            target,
        } = *served;
        let mut topics = self.0.borrow_mut();
        // A plugin that serves and forgets in a loop would otherwise pile up servers until the
        // next delivery.
        topics.servers.retain(Server::is_serving);
        topics.servers.push(Server {
            plugin: plugin.into(),
            service: service.into(),
            target,
            inbox: inbox.downgrade(),
            id,
        });
    }

    /// Records that handle-commands call `id` of the node with `inbox`, a node of `plugin`,
    /// takes the commands the app runs.
    pub(crate) fn add_handler(&self, plugin: &str, inbox: &Inbox, id: u64) {
        let mut topics = self.0.borrow_mut();
        // As for servers, a plugin that handles and forgets in a loop would otherwise pile up
        // handlers until the next delivery.
        topics.handlers.retain(Handler::is_handling);
        topics.handlers.push(Handler::new(plugin, inbox, id));
    }

    /// How many handle-commands calls the bus holds, for tests.
    #[cfg(test)]
    pub(crate) fn handler_count(&self) -> usize {
        self.0.borrow().handlers.len()
    }

    /// Subscribes call `id` of the node whose inbox is `inbox` to `topic`.
    pub(crate) fn subscribe(&self, topic: &str, inbox: &Inbox, id: u64) {
        self.0.borrow_mut().subscribers.push(Subscriber {
            topic: topic.into(),
            to: Recipient::Plugin {
                inbox: inbox.downgrade(),
                id,
            },
        });
    }
}

impl Topics {
    /// Queues `queued` for the next delivery.
    fn enqueue(&mut self, queued: Queued) -> Result<(), BusFull> {
        let len = match &queued {
            Queued::Message { delivered, .. }
            | Queued::Request { delivered, .. }
            | Queued::Answer { delivered, .. } => delivered.message.len(),
            Queued::Invocation { encoded, .. } => encoded.len(),
        };
        let bytes = self.queued_bytes.saturating_add(len);
        if self.queued.len() >= MAX_QUEUED_BUS_MESSAGES || bytes > MAX_QUEUED_BUS_BYTES {
            return Err(BusFull);
        }
        self.queued_bytes = bytes;
        self.queued.push_back(queued);
        Ok(())
    }
}

/// Where a request goes: a service of a plugin, served by one of its nodes, its catalog or its
/// palette instance.
#[derive(Clone, Copy)]
pub(crate) struct Route<'a> {
    pub(crate) provider: &'a str,
    pub(crate) service: &'a str,
    pub(crate) target: InstanceKind,
}

/// Hands `delivered`, a request from `caller`, to the first server in `servers` that `to`
/// names, or fails the caller's call. A request whose caller stopped waiting goes nowhere.
fn deliver_request(servers: &[Server], to: &Route<'_>, caller: &Caller, delivered: &Delivered) {
    if !caller.is_waiting() {
        return;
    }
    let Route {
        provider,
        service,
        target: kind,
    } = *to;
    let target = servers
        .iter()
        .find(|server| {
            server.plugin == provider
                && server.service == service
                && server.target == kind
                && server.is_serving()
        })
        .and_then(|server| Some((server.inbox.upgrade()?, server.id)));
    let Some((inbox, serve)) = target else {
        let server = match kind {
            InstanceKind::Node => "node",
            InstanceKind::Catalog => "catalog",
            InstanceKind::Palette => "palette instance",
        };
        caller.fail(
            ErrorKind::Failed,
            &format!("no {server} of `{provider}` serves `{service}`"),
        );
        return;
    };
    let pushed = inbox.push_request(serve, &delivered.message, delivered.licence, caller.clone());
    if let Err(error) = pushed {
        caller.answer(Err(error), Licence::default());
    }
}

impl Recipient {
    /// Hands over `delivered`. Returns whether the recipient is still alive to take more.
    fn receive(&self, delivered: &Delivered) -> bool {
        match self {
            Self::Plugin { inbox, id } => inbox.upgrade().is_some_and(|inbox| {
                inbox
                    .push_message(*id, &delivered.message, delivered.licence)
                    .is_ok()
            }),
            Self::App(mailbox) => {
                mailbox.borrow_mut().push(delivered.clone());
                self.is_alive()
            }
        }
    }

    /// Whether the recipient still wants messages: the node and its subscription are still
    /// there, or the app still holds the listener.
    fn is_alive(&self) -> bool {
        match self {
            Self::Plugin { inbox, id } => {
                inbox.upgrade().is_some_and(|inbox| inbox.knows_stream(*id))
            }
            // The bus holds one count, and the listener the other.
            Self::App(mailbox) => Rc::strong_count(mailbox) > 1,
        }
    }
}

/// The messages delivered on a topic the app listens to, from [`Bus::listen`]. Dropping it
/// unsubscribes the app.
///
/// It keeps the newest messages, at most [`MAX_QUEUED_BUS_MESSAGES`] of them and
/// [`MAX_QUEUED_BUS_BYTES`] of bytes, and counts the ones it dropped, so an app that takes
/// them rarely doesn't let a plugin fill its memory.
#[derive(Debug)]
pub struct Listener {
    mailbox: Rc<RefCell<Mailbox>>,
}

#[derive(Debug, Default)]
struct Mailbox {
    messages: VecDeque<Delivered>,
    /// The bytes of `messages`.
    bytes: usize,
    dropped: u64,
}

impl Mailbox {
    /// Adds `delivered`, dropping the oldest messages to stay within the limits. A message
    /// past the byte limit on its own is dropped whole.
    fn push(&mut self, delivered: Delivered) {
        let len = delivered.message.len();
        if len > MAX_QUEUED_BUS_BYTES {
            self.dropped += 1;
            return;
        }
        while self.messages.len() >= MAX_QUEUED_BUS_MESSAGES
            || self.bytes + len > MAX_QUEUED_BUS_BYTES
        {
            let Some(oldest) = self.messages.pop_front() else {
                break;
            };
            self.bytes -= oldest.message.len();
            self.dropped += 1;
        }
        self.bytes += len;
        self.messages.push_back(delivered);
    }
}

impl Listener {
    /// Removes and returns the messages delivered since the last call, oldest first.
    #[must_use]
    pub fn take(&self) -> Vec<Delivered> {
        let mut mailbox = self.mailbox.borrow_mut();
        mailbox.bytes = 0;
        mailbox.messages.drain(..).collect()
    }

    /// How many messages the listener has dropped to stay within its limits.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.mailbox.borrow().dropped
    }
}

/// Where the answer to the app's call to a catalog or palette instance waits, from
/// [`Bus::call_catalog`] or [`Bus::call_palette`].
///
/// The engine reads no clock, so the app measures how long a request takes and drops the reply
/// of one it gives up on: the answer is then thrown away when it comes.
#[derive(Debug)]
pub struct Reply {
    slot: Rc<RefCell<Option<Answer>>>,
}

impl Reply {
    /// The answer, with the licence of what the provider held when it answered, or why the
    /// call failed, once a delivery has brought it. Each answer is taken once; `None` until it
    /// comes and after it was taken.
    ///
    /// # Errors
    ///
    /// Failed if no matching instance of the plugin served the service at the delivery, or the
    /// instance stopped serving it, failed or was closed before it answered. Too large if the
    /// instance held as many requests as it may.
    #[must_use]
    pub fn take(&self) -> Option<Result<Delivered, HostError>> {
        self.slot.borrow_mut().take()
    }
}

/// Hands `invocation` to each handler it's for, and drops one whose node is gone or whose call
/// failed now. Returns whether any of them took it.
fn deliver_invocation(
    handlers: &mut Vec<Handler>,
    plugin: &str,
    node: Option<&WeakInbox>,
    invocation: &[u8],
) -> bool {
    let mut reached = false;
    handlers.retain(|handler| {
        if !handler.takes(plugin, node) {
            return true;
        }
        let received = handler.receive(invocation);
        reached |= received;
        received
    });
    reached
}

/// Delivers what `bus` holds, for a test that only moves messages.
#[cfg(test)]
pub(crate) fn deliver_all(bus: &Bus) {
    let _unreached = bus.deliver();
}

#[cfg(test)]
mod tests;
