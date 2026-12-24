//! What a panel requests in the user's name, between the plugin's call and the app (ADR 0105).

use achart_abi::orders::{OrderNews, OrderRequest, not_sent};
use achart_abi::{CallValue as _, ErrorKind, HostError};
use achart_draw::Rect;
use alloc::string::ToString as _;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;
use core::mem;

use crate::link::{Inbox, WeakInbox};
use achart_abi::panel::Event;

mod press;

use press::Presses;

/// An order a panel requested, from [`PluginPanel::take_orders`](crate::PluginPanel::take_orders).
/// The panel had the permission, a connection, and a press or a key for it.
#[derive(Debug)]
pub struct RequestedOrder {
    /// What it requests.
    pub request: OrderRequest,
    /// Where the control is that the user pressed, in the panel's pixels, as the plugin says. It
    /// may lie outside the panel.
    pub anchor: Option<Rect>,
    /// The number of the [connection](crate::PluginPanel::connect_orders) the panel had then. If
    /// it has another by now, the request isn't for the broker of today.
    pub connection: u64,
    /// Tells the panel what becomes of it.
    pub reply: OrderReply,
}

/// Tells a panel what became of an order it requested.
///
/// It holds nothing alive: once the plugin's instance is gone or has forgotten the call, the news
/// goes nowhere. Keep it until the [last](OrderNews::is_last) news, since the panel waits for that.
/// If it is dropped before, the panel hears that the order is [unknown](OrderNews::Unknown) if it
/// had gone out, and otherwise that it wasn't sent because
/// [the broker changed](not_sent::BROKER_CHANGED). After an unknown one the call stays open, and
/// nothing more comes of it.
#[derive(Debug)]
pub struct OrderReply {
    id: u64,
    inbox: WeakInbox,
    /// The latest news, if there was any.
    latest: RefCell<Option<OrderNews>>,
}

impl OrderReply {
    /// Gives the panel `news`, which its node gets in its next update, so wake the node. After the
    /// [last](OrderNews::is_last) it gets nothing more.
    pub fn tell(&self, news: OrderNews) {
        let mut latest = self.latest.borrow_mut();
        if latest.as_ref().is_some_and(OrderNews::is_last) {
            return;
        }
        if let Some(inbox) = self.inbox.upgrade() {
            // It fails if the plugin has forgotten the call, which then wants no news. A name and a
            // word fit in any length.
            let _told = news
                .encode()
                .map(|news| inbox.push_from_app(self.id, &news));
            if news.is_last() {
                inbox.finish_stream(self.id);
            }
        }
        *latest = Some(news);
    }
}

impl Drop for OrderReply {
    fn drop(&mut self) {
        let news = match self.latest.get_mut() {
            None | Some(OrderNews::Asking) => OrderNews::NotSent(not_sent::BROKER_CHANGED.into()),
            Some(OrderNews::Sent(name)) => OrderNews::Unknown(*name),
            Some(
                OrderNews::Unknown(_)
                | OrderNews::Answered(_)
                | OrderNews::NotSent(_)
                | OrderNews::AlreadyEnded,
            ) => return,
        };
        self.tell(news);
    }
}

/// The requests of a panel that the host refused, from
/// [`PluginPanel::take_refused_orders`](crate::PluginPanel::take_refused_orders). It counts them,
/// so a plugin that asks all the time takes no more room than one that asks once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusedOrders {
    /// How many there were, never 0.
    pub times: u64,
    /// Why the latest was refused.
    pub latest: OrderRefusal,
}

/// Why the host refused a panel's request for an order before the app heard of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OrderRefusal {
    /// The plugin wasn't granted the `orders` permission.
    NoPermission,
    /// The panel was handling no press or key, or had already used its request.
    NoPress,
    /// The panel's window wasn't in front for long enough when the user pressed, so the press may
    /// have been meant for the window alone. It is also the reason if the system never says which
    /// window is in front. The plugin hears the words of [`NoPress`](Self::NoPress), and so nothing
    /// about the window.
    WindowNotInFront,
    /// The user has connected the panel to no broker.
    NotConnected,
    /// Too many requests waited for the app, which hadn't carried them out yet.
    TooManyWaiting,
}

impl OrderRefusal {
    /// What the plugin hears of it.
    fn for_plugin(self) -> Self {
        match self {
            Self::WindowNotInFront => Self::NoPress,
            Self::NoPermission | Self::NoPress | Self::NotConnected | Self::TooManyWaiting => self,
        }
    }
}

impl fmt::Display for OrderRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoPermission => "the plugin wasn't granted the orders permission",
            Self::NoPress => {
                "a panel requests an order only while it handles a press or a key, once for each"
            }
            Self::WindowNotInFront => {
                "the panel's window wasn't in front for long enough when the user pressed"
            }
            Self::NotConnected => "the user has connected the panel to no broker",
            Self::TooManyWaiting => "too many requests for orders wait for the app",
        })
    }
}

/// Whether a plugin was granted the `orders` permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Permitted {
    Yes,
    No,
}

/// A request that waits for the app to take it.
#[derive(Debug)]
struct Waiting {
    /// The id of the plugin's call.
    call: u64,
    request: OrderRequest,
    anchor: Option<Rect>,
}

/// What a panel's services and its [`PluginPanel`](crate::PluginPanel) share about orders.
#[derive(Debug, Default)]
pub(crate) struct PanelOrders {
    /// Whether the app takes orders from panels at all.
    are_taken: bool,
    /// The number of the panel's connection to a broker, while it has one.
    connection: Option<u64>,
    presses: Presses,
    /// Whether the press of the event that comes next, or is handled now, was meant for the panel's
    /// window.
    press_counts: bool,
    waiting: Vec<Waiting>,
    refused: Option<RefusedOrders>,
}

impl PanelOrders {
    /// Takes orders from now on.
    pub(crate) fn take_from_now(&mut self) {
        self.are_taken = true;
    }

    /// Whether a request of the panel can reach a broker.
    pub(crate) fn can_order(&self, permitted: Permitted) -> bool {
        self.are_taken && permitted == Permitted::Yes && self.connection.is_some()
    }

    /// Gives the panel `connection`, or none, and returns whether that changed anything. A change
    /// ends every press, since the user pressed with the old broker in view, and what the app
    /// hasn't taken yet isn't sent.
    pub(crate) fn connect(&mut self, connection: Option<u64>, inbox: &Inbox) -> bool {
        if self.connection == connection {
            return false;
        }
        self.presses.clear();
        for waiting in mem::take(&mut self.waiting) {
            let reply = reply(waiting.call, inbox);
            reply.tell(OrderNews::NotSent(not_sent::NOT_CONNECTED.into()));
        }
        self.connection = connection;
        true
    }

    /// Says that the press of the next event was meant for the panel's window.
    pub(crate) fn let_next_event_order(&mut self) {
        self.press_counts = true;
    }

    /// Ends every press, so what the user holds down now gives no request until it goes down again.
    pub(crate) fn end_presses(&mut self) {
        self.presses.clear();
    }

    /// Takes in `event`, which the panel handles next, and returns what to give to
    /// [`end_event`](Self::end_event) after it.
    pub(crate) fn begin_event(&mut self, event: &Event) -> usize {
        self.presses.begin(event);
        self.waiting.len()
    }

    /// Ends the event that began with `waited` requests waiting. If the plugin `failed` in it, the
    /// event counts as not used, so what it requested goes nowhere.
    pub(crate) fn end_event(&mut self, waited: usize, failed: bool, inbox: &Inbox) {
        self.presses.end();
        self.press_counts = false;
        if failed {
            for dropped in self.waiting.split_off(waited.min(self.waiting.len())) {
                drop(reply(dropped.call, inbox));
            }
        }
    }

    /// Lets the request of call `call` through, or says why not.
    ///
    /// With the permission a request uses up its press, whatever comes of it. If one that is
    /// refused for want of a broker kept it, the panel could try again until the app connects it,
    /// and order with a press that was made before.
    pub(crate) fn admit(
        &mut self,
        call: u64,
        (request, anchor): (OrderRequest, Option<Rect>),
        permitted: Permitted,
    ) -> Result<(), HostError> {
        if !self.are_taken {
            return Err(HostError {
                kind: ErrorKind::Failed,
                message: "the app takes no orders from panels".into(),
            });
        }
        let refusal = if permitted == Permitted::No {
            OrderRefusal::NoPermission
        } else if !self.presses.spend() {
            OrderRefusal::NoPress
        } else if !self.press_counts {
            OrderRefusal::WindowNotInFront
        } else if self.connection.is_none() {
            OrderRefusal::NotConnected
        } else {
            self.waiting.push(Waiting {
                call,
                request,
                anchor,
            });
            return Ok(());
        };
        let times = self.refused.map_or(0, |refused| refused.times);
        self.refused = Some(RefusedOrders {
            times: times.saturating_add(1),
            latest: refusal,
        });
        Err(HostError {
            kind: ErrorKind::Denied,
            message: refusal.for_plugin().to_string(),
        })
    }

    /// Takes what waits for the app, with replies that go to `inbox`.
    pub(crate) fn take(&mut self, inbox: &Inbox) -> Vec<RequestedOrder> {
        // Nothing waits without a connection.
        let Some(connection) = self.connection else {
            return Vec::new();
        };
        let requested = |waiting: Waiting| RequestedOrder {
            request: waiting.request,
            anchor: waiting.anchor,
            connection,
            reply: reply(waiting.call, inbox),
        };
        mem::take(&mut self.waiting)
            .into_iter()
            .map(requested)
            .collect()
    }

    pub(crate) fn take_refused(&mut self) -> Option<RefusedOrders> {
        self.refused.take()
    }
}

/// The reply to call `id` of the plugin whose results go to `inbox`.
fn reply(id: u64, inbox: &Inbox) -> OrderReply {
    OrderReply {
        id,
        inbox: inbox.downgrade(),
        latest: RefCell::new(None),
    }
}
