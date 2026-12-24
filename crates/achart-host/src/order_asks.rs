//! What a panel asks for in the user's name, between the plugin's call and the app (ADR 0105).

use achart_abi::orders::{OrderAsk, OrderNews};
use achart_abi::{CallValue as _, ErrorKind, HostError};
use achart_draw::Rect;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;
use core::mem;

use alloc::rc::{Rc, Weak};

use crate::link::{Inbox, WeakInbox};

mod press;

pub(crate) use press::Presses;

/// Something a panel asked for, from [`PluginPanel::take_orders`](crate::PluginPanel::take_orders):
/// the panel had the permission and a press or a key for it.
#[derive(Debug)]
pub struct AskedOrder {
    /// What it asks for.
    pub ask: OrderAsk,
    /// Where the control is that the user pressed, in the panel's pixels, as the plugin says. It
    /// may lie outside the panel.
    pub anchor: Option<Rect>,
    /// Tells the panel what becomes of it.
    pub reply: OrderReply,
}

/// Tells a panel what became of an order it asked for.
///
/// It holds nothing alive: once the plugin's instance is gone or has forgotten the call, the news
/// goes nowhere.
#[derive(Debug)]
pub struct OrderReply {
    id: u64,
    inbox: WeakInbox,
    asks: Weak<RefCell<OrderAsks>>,
}

impl OrderReply {
    /// Gives the panel `news`, which its node gets in its next update, so wake the node. After the
    /// [last](OrderNews::is_last) it gets nothing more.
    pub fn tell(&self, news: &OrderNews) {
        let (Some(inbox), Some(asks)) = (self.inbox.upgrade(), self.asks.upgrade()) else {
            return;
        };
        if !asks.borrow().open.contains(&self.id) {
            return;
        }
        // A name and a word fit in any length.
        let told = news
            .encode()
            .map(|news| inbox.push_from_app(self.id, &news));
        if news.is_last() || !matches!(told, Ok(Ok(()))) {
            asks.borrow_mut().open.remove(&self.id);
            inbox.finish_stream(self.id);
        }
    }
}

/// The asks of a panel that the host refused, from
/// [`PluginPanel::take_refused_orders`](crate::PluginPanel::take_refused_orders). It counts them, so
/// a plugin that asks all the time takes no more room than one that asks once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusedOrders {
    /// How many there were, never 0.
    pub times: u64,
    /// Why the latest was refused.
    pub latest: OrderRefusal,
}

/// Why the host refused a panel's ask for an order before the app heard of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OrderRefusal {
    /// The plugin wasn't granted the `orders` permission.
    NoPermission,
    /// The panel was handling no press or key, or had already asked for something with it.
    NoPress,
    /// The user has connected the panel to no broker.
    NotConnected,
}

impl fmt::Display for OrderRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoPermission => "the plugin wasn't granted the orders permission",
            Self::NoPress => {
                "a panel asks for an order only while it handles a press or a key, once for each"
            }
            Self::NotConnected => "the user has connected the panel to no broker",
        })
    }
}

/// What a panel's services, its [`PluginPanel`](crate::PluginPanel) and the replies share.
#[derive(Debug, Default)]
pub(crate) struct OrderAsks {
    /// Whether the app takes orders from panels at all.
    taken: bool,
    /// Whether the user has connected the panel to a broker.
    is_connected: bool,
    pub(crate) presses: Presses,
    /// What the app hasn't taken yet.
    waiting: Vec<(u64, OrderAsk, Option<Rect>)>,
    /// The calls that still get news.
    open: BTreeSet<u64>,
    refused: Option<RefusedOrders>,
}

impl OrderAsks {
    /// Takes orders from now on.
    pub(crate) fn take_from_now(&mut self) {
        self.taken = true;
    }

    /// Whether the panel can ask for an order.
    pub(crate) fn is_connected(&self) -> bool {
        self.taken && self.is_connected
    }

    /// Says whether the panel is connected, and returns whether that changed.
    pub(crate) fn connect(&mut self, is_connected: bool) -> bool {
        mem::replace(&mut self.is_connected, is_connected) != is_connected
    }

    /// Lets call `id` through for a plugin that `has_permission`, or says why not. What gets through
    /// has used up its press.
    pub(crate) fn admit(
        &mut self,
        (id, ask, anchor): (u64, OrderAsk, Option<Rect>),
        has_permission: bool,
    ) -> Result<(), HostError> {
        if !self.taken {
            return Err(HostError {
                kind: ErrorKind::Failed,
                message: "the app takes no orders from panels".into(),
            });
        }
        let refusal = if !has_permission {
            OrderRefusal::NoPermission
        } else if !self.presses.spend() {
            OrderRefusal::NoPress
        } else if !self.is_connected {
            OrderRefusal::NotConnected
        } else {
            self.waiting.push((id, ask, anchor));
            self.open.insert(id);
            return Ok(());
        };
        let times = self.refused.map_or(0, |refused| refused.times);
        self.refused = Some(RefusedOrders {
            times: times.saturating_add(1),
            latest: refusal,
        });
        Err(HostError {
            kind: ErrorKind::Denied,
            message: alloc::format!("{refusal}"),
        })
    }

    /// Stops the news of call `id`, and returns whether it still got some.
    pub(crate) fn forget(&mut self, id: u64) -> bool {
        self.open.remove(&id)
    }

    pub(crate) fn take_refused(&mut self) -> Option<RefusedOrders> {
        self.refused.take()
    }
}

/// Takes what waits in `asks` for the app.
pub(crate) fn take_orders(asks: &Rc<RefCell<OrderAsks>>, inbox: &Inbox) -> Vec<AskedOrder> {
    let waiting = mem::take(&mut asks.borrow_mut().waiting);
    let asked = |(id, ask, anchor)| AskedOrder {
        ask,
        anchor,
        reply: OrderReply {
            id,
            inbox: inbox.downgrade(),
            asks: Rc::downgrade(asks),
        },
    };
    waiting.into_iter().map(asked).collect()
}
