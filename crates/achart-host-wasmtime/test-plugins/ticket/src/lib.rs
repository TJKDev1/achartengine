//! A panel plugin for the tests of orders a panel requests in the user's name (ADR 0105). It asks
//! whenever it can, so a test sees that the host takes only what the user pressed for.
//!
//! It asks in each Input, and with the setting `on` set to `release`, only in one that ends a
//! press. With `always` it also asks in each View and each update. It asks `tries` times at once, 2
//! if that isn't set. The key that is pressed says what for: `s` a stop that sells below the price,
//! `c` a close, and `x` a cancel of the last order it heard the name of. These replace that order:
//! `r` by one with a limit, `n` by one the test broker refuses, `m` by a stop closer to the price,
//! `f` by one at next to nothing, and `l` by one at the same price with a limit too. Everything
//! else asks to buy one at the market.
//!
//! With `names` set to the second in which some order by hand was placed, it names that one until
//! it hears of one of its own. It never learnt of it from the host.
//!
//! With `writes` it also sends an order in each update, on an output with every tag that one for
//! orders can have, and its title begins with the tags it declares.
//!
//! Its title lists what the host answered each time and the news of each order, oldest first. With
//! `reads` it also has an input for what a broker holds, which may be empty, and the title is only
//! that: `holds 1`, or `holds nothing` without a row.

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp, Validity,
};
use achart_sdk::draw::input::{Input as Event, Key, KeyState, PointerAction, TouchPhase};
use achart_sdk::draw::text::Measure;
use achart_sdk::draw::theme::{ColorToken, Lengths};
use achart_sdk::draw::{Command, Point, Rect};
use achart_sdk::host::order::{
    NewOrder, OrderCall, OrderName, OrderNews, OrderRequest, can_order, request_order,
};
use achart_sdk::panel::{self, Handled, Popover, View, Viewed};
use achart_sdk::{Orders, Panel, Permission, Settings};

/// How far from the pointer the control it says was pressed reaches.
const REACH: f32 = 5.0;

/// When it asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum On {
    /// In each Input.
    Input,
    /// In each Input that ends a press.
    Release,
    /// In each Input, View and update.
    Always,
}

#[derive(Debug)]
struct Ticket {
    on: On,
    tries: i64,
    /// Whether a popover shows below the panel.
    has_popover: bool,
    /// Whether it has an output for orders.
    writes: bool,
    /// Whether it has an input for what a broker holds.
    reads: bool,
    /// The last row of that input.
    held: Option<f64>,
    calls: Vec<OrderCall>,
    /// The last order it heard the name of.
    name: Option<OrderName>,
    heard: Vec<String>,
}

impl Ticket {
    fn ask(&mut self, request: OrderRequest, anchor: Option<Rect>) {
        for _ in 0..self.tries {
            self.heard.push(match request_order(request, anchor) {
                Ok(call) => {
                    self.calls.push(call);
                    "taken".into()
                }
                Err(error) => error.message,
            });
        }
    }

    fn hear(&mut self) {
        for call in &mut self.calls {
            while let Some(news) = call.next_news() {
                self.heard.push(match news {
                    Ok(OrderNews::Asking) => "asking".into(),
                    Ok(OrderNews::Sent(name)) => {
                        self.name = Some(name);
                        "sent".into()
                    }
                    Ok(OrderNews::Answered(_)) => "answered".into(),
                    Ok(OrderNews::Unknown(_)) => "unknown".into(),
                    Ok(OrderNews::NotSent(why)) => format!("not sent: {why}"),
                    Ok(OrderNews::AlreadyEnded) => "already ended".into(),
                    Err(error) => error.message,
                });
            }
        }
        self.calls.retain(|call| !call.has_ended());
    }

    /// What the key `key` asks for.
    fn for_key(&self, key: &Key) -> OrderRequest {
        let Key::Character(key) = key else {
            return BUY;
        };
        match (key.as_str(), self.name) {
            ("s", _) => OrderRequest::Place(NewOrder {
                stop: Some(STOP_PRICE),
                ..NewOrder::market(-1.0)
            }),
            ("c", _) => OrderRequest::Close,
            ("x", Some(name)) => OrderRequest::Cancel(name),
            (key, Some(order)) => match in_place_of_a_stop(key) {
                Some(with) => OrderRequest::Replace { order, with },
                None => BUY,
            },
            (_, None) => BUY,
        }
    }
}

/// The price of the stop that `s` asks for.
const STOP_PRICE: f64 = 50.0;

/// What the key `key` asks for in place of the last order it heard the name of.
fn in_place_of_a_stop(key: &str) -> Option<NewOrder> {
    let stop_at = |price| NewOrder {
        stop: Some(price),
        closes: true,
        until: Some(NewOrder::UNTIL_CANCELLED),
        ..NewOrder::market(-1.0)
    };
    let limit_for = |quantity| NewOrder {
        limit: Some(90.0),
        ..NewOrder::market(quantity)
    };
    match key {
        "r" => Some(limit_for(1.0)),
        "n" => Some(limit_for(13.0)),
        "m" => Some(stop_at(STOP_PRICE + 10.0)),
        "f" => Some(stop_at(0.01)),
        "l" => Some(NewOrder {
            limit: Some(STOP_PRICE - 1.0),
            ..stop_at(STOP_PRICE)
        }),
        _ => None,
    }
}

const BUY: OrderRequest = OrderRequest::Place(NewOrder::market(1.0));

impl Node for Ticket {
    fn inputs(&self) -> Vec<Schema> {
        if !self.reads {
            return Vec::new();
        }
        vec![Schema {
            columns: vec![
                ColumnSpec::new("time", ColumnType::Timestamp),
                ColumnSpec::new("position", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn input_is_optional(&self, _: usize) -> bool {
        true
    }

    fn outputs(&self) -> Vec<Schema> {
        if !self.writes {
            return Vec::new();
        }
        let tags = [
            "orders",
            "orders-live",
            "orders-by-hand",
            "orders-by-hand-live",
        ];
        vec![Schema {
            columns: ORDERS
                .iter()
                .map(|&(name, kind)| ColumnSpec::new(name, kind))
                .collect(),
            key: Some(ColumnType::Timestamp),
            tags: tags.map(str::to_owned).into(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.held = inputs
            .first()
            .and_then(|input| last_position(input.dataset));
        self.hear();
        if self.on == On::Always {
            self.ask(BUY, None);
        }
        if !self.writes {
            return Ok(Vec::new());
        }
        let order = buy_at(context.now())?;
        Ok(vec![vec![if context.starting_over() {
            Change::Reset(order)
        } else {
            Change::Append(order)
        }]])
    }
}

/// What a broker holds by the last row of `rows`.
fn last_position(rows: &Dataset) -> Option<f64> {
    match &rows.column("position")?.values {
        ColumnValues::F64(held) => held.last().copied(),
        ColumnValues::I64(_)
        | ColumnValues::Timestamp(_)
        | ColumnValues::Str(_)
        | ColumnValues::Bool(_) => None,
    }
}

/// The columns of an output for orders.
const ORDERS: [(&str, ColumnType); 12] = [
    ("time", ColumnType::Timestamp),
    ("id", ColumnType::I64),
    ("quantity", ColumnType::F64),
    ("limit", ColumnType::F64),
    ("stop", ColumnType::F64),
    ("until", ColumnType::Timestamp),
    ("cancels", ColumnType::Timestamp),
    ("closes", ColumnType::Bool),
    ("replaces", ColumnType::Timestamp),
    ("stop_loss", ColumnType::F64),
    ("take_profit", ColumnType::F64),
    ("strategy", ColumnType::Bool),
];

/// The row of an order that buys one at the market at `time`.
fn buy_at(time: Timestamp) -> Result<Dataset, NodeError> {
    let column = |&(name, kind): &(&str, ColumnType)| {
        let is_set = matches!(name, "time" | "id" | "quantity" | "closes" | "strategy");
        let values = match kind {
            ColumnType::Timestamp => ColumnValues::Timestamp(vec![time]),
            ColumnType::I64 => ColumnValues::I64(vec![0]),
            ColumnType::F64 => ColumnValues::F64(vec![1.0]),
            ColumnType::Bool => ColumnValues::Bool(vec![false]),
            ColumnType::Str => return None,
        };
        Some(Column::with_validity(
            name,
            values,
            Validity::from_bools([is_set]),
        ))
    };
    let columns = ORDERS.iter().filter_map(column).collect();
    Dataset::new(columns, Some("time")).map_err(|error| NodeError {
        message: error.to_string(),
    })
}

impl Panel for Ticket {
    fn view(
        &mut self,
        view: &View,
        _lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        if self.on == On::Always {
            self.ask(BUY, None);
        }
        let color = if can_order().unwrap_or(false) {
            ColorToken::Accent
        } else {
            ColorToken::Surface2
        };
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: view.width,
            height: view.height,
        };
        let fill = |rect| Command::FillRects {
            color: color.into(),
            rects: vec![rect],
        };
        let below = Rect {
            y: view.height,
            height: 20.0,
            ..area
        };
        Ok(Viewed {
            commands: vec![fill(area)],
            title: match self.held {
                _ if !self.reads => self.heard.join("; "),
                Some(held) => format!("holds {held}"),
                None => "holds nothing".into(),
            },
            text_area: None,
            popover: (self.has_popover && view.focused).then(|| Popover {
                rect: below,
                commands: vec![fill(below)],
            }),
        })
    }

    fn input(
        &mut self,
        event: &panel::Event,
        _lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let (ends, point) = match event {
            panel::Event::Input(Event::Pointer(pointer)) => (
                matches!(pointer.action, PointerAction::Released(_)),
                Some(pointer.point),
            ),
            panel::Event::Input(Event::Touch(touch)) => {
                (touch.phase == TouchPhase::Ended, Some(touch.point))
            }
            panel::Event::Input(Event::Key(key)) => (key.state == KeyState::Released, None),
            panel::Event::Input(Event::Wheel(_)) | panel::Event::Text(_) => (false, None),
        };
        if ends || self.on != On::Release {
            let request = match event {
                panel::Event::Input(Event::Key(key)) => self.for_key(&key.unmodified),
                panel::Event::Input(_) | panel::Event::Text(_) => BUY,
            };
            self.ask(request, point.map(around));
        }
        Ok(Handled {
            used: true,
            redraw: true,
            ..Handled::default()
        })
    }
}

/// The control at `point`.
fn around(point: Point) -> Rect {
    Rect {
        x: point.x - REACH,
        y: point.y - REACH,
        width: 2.0 * REACH,
        height: 2.0 * REACH,
    }
}

fn ticket(settings: &Settings) -> Result<Ticket, String> {
    let on = match settings.get("on") {
        None => On::Input,
        Some(_) => match settings.str("on")? {
            "release" => On::Release,
            "always" => On::Always,
            _ => return Err("on must be release or always".into()),
        },
    };
    let tries = match settings.get("tries") {
        None => 2,
        Some(_) => settings.int("tries")?,
    };
    let mut ticket = Ticket {
        on,
        tries,
        has_popover: settings.get("popover").is_some() && settings.bool("popover")?,
        writes: settings.get("writes").is_some() && settings.bool("writes")?,
        reads: settings.get("reads").is_some() && settings.bool("reads")?,
        held: None,
        calls: Vec::new(),
        name: match settings.get("names") {
            None => None,
            Some(_) => Some(OrderName {
                strategy: false,
                time: Timestamp(settings.int("names")? * 1_000_000_000),
                id: 0,
            }),
        },
        heard: Vec::new(),
    };
    for output in ticket.outputs() {
        let declared = format!("declares {}", output.tags.join(" "));
        ticket.heard.push(declared);
    }
    Ok(ticket)
}

achart_sdk::panel_plugin!(
    ticket,
    id = "test.ticket",
    permissions = [Permission::Orders(Orders::Paper)]
);
