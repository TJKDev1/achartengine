//! A step in which a paper broker answers a strategy's orders, whose names the host keeps until
//! then (ADR 0105).
//!
//! The broker is a stub: its answer lies ready in its memory, so what is measured is the host's
//! work and none of a plugin's.

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::Response;
use achart_abi::manifest::Role;
use achart_abi::tags::ORDERS;
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node as _, Rng,
    Schema, Timestamp,
};
use achart_host::{NodeLink, Plugin, PluginError, PluginNode, Region};

use crate::plugins::FUEL;
use crate::{Error, SEED};

/// How the broker sends its fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answers {
    /// The strategy sends all its orders in one step, and the broker appends a fill for each.
    Burst,
    /// The strategy sends one order while [`WAITING`] others wait, and the broker sends every fill it
    /// ever had as a reset, as ADR 0105 advises against. The last row answers the order.
    WholeFills,
}

impl Answers {
    /// The case's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Burst => "burst",
            Self::WholeFills => "whole_fills",
        }
    }
}

/// The orders to which the broker never says anything, in [`Answers::WholeFills`].
pub const WAITING: usize = 100;

/// Where the stub puts its answers, past the `null` that `alloc` returns when it's out of memory.
const ANSWER_AT: u32 = 8;

/// A plugin that takes any request and answers each with what `answer` holds.
#[derive(Debug)]
struct Stub {
    answer: Rc<RefCell<Vec<u8>>>,
}

impl Plugin for Stub {
    fn call(&mut self, name: &str, _args: &[u64]) -> Result<Vec<u64>, PluginError> {
        match name {
            "alloc" => Ok(vec![u64::from(ANSWER_AT)]),
            "free" => Ok(Vec::new()),
            "call" => {
                let len = u32::try_from(self.answer.borrow().len());
                let len = len.map_err(|error| PluginError::Abi(error.to_string()))?;
                let ptr = ANSWER_AT;
                Ok(vec![Region { ptr, len }.pack()])
            }
            _ => Err(PluginError::NoSuchExport(name.into())),
        }
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        let answer = self.answer.borrow();
        let len = buffer.len();
        // The host reads the last byte first, to see whether the answer is all there.
        let from = ptr.checked_sub(ANSWER_AT);
        let bytes = from.and_then(|from| answer.get(from as usize..)?.get(..len));
        buffer.copy_from_slice(bytes.ok_or(PluginError::OutOfBounds { ptr, len })?);
        Ok(())
    }

    fn write(&mut self, _ptr: u32, _bytes: &[u8]) -> Result<(), PluginError> {
        Ok(())
    }

    fn set_fuel(&mut self, _fuel: u64) -> Result<(), PluginError> {
        Ok(())
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        Ok(FUEL)
    }
}

/// A paper broker's node, and how many fills it sends in a step.
#[derive(Debug)]
pub struct OrderStep {
    answers: Answers,
    rows: usize,
    node: PluginNode<Stub>,
    link: NodeLink,
    answer: Rc<RefCell<Vec<u8>>>,
    rng: Rng,
    now: Timestamp,
}

/// The orders of one step, and the broker's encoded answer.
#[derive(Debug)]
pub struct StepInput {
    orders: Change,
    answer: Vec<u8>,
}

impl OrderStep {
    /// A broker that sends `rows` fills in each step, after its first step.
    ///
    /// # Errors
    ///
    /// If the host refuses the stub's ports or its first answer.
    pub fn new(answers: Answers, rows: usize) -> Result<Self, Error> {
        let answer = Rc::new(RefCell::new(encoded(&ports())?));
        let stub = Stub {
            answer: Rc::clone(&answer),
        };
        let link = NodeLink::default();
        let node = PluginNode::new(stub, Role::Compute, &[], FUEL, link.clone())
            .map_err(|error| Error::context("the broker's Init", error))?;
        let mut step = Self {
            answers,
            rows,
            node,
            link,
            answer,
            rng: Rng::new(SEED),
            now: Timestamp(0),
        };
        if answers == Answers::WholeFills {
            let sent = named_rows("time", "quantity", 1.0, Timestamp(-1), WAITING)?;
            let nothing = encoded(&step.changes(Vec::new()))?;
            let waiting = StepInput {
                orders: Change::Append(sent),
                answer: nothing,
            };
            step.expect(waiting, WAITING)?;
        }
        // The first orders wait for a step, so one that the host never noted shows here.
        let mut first = step.prepare()?;
        let answer = std::mem::replace(&mut first.answer, encoded(&step.changes(Vec::new()))?);
        let (left, sent) = (step.left(), rows_of(&first.orders).row_count());
        step.expect(first, left + sent)?;
        let no_orders = named_rows("time", "quantity", 1.0, step.now, 0)?;
        let second = StepInput {
            orders: Change::Append(no_orders),
            answer,
        };
        step.expect(second, left)?;
        Ok(step)
    }

    /// How many orders have no answer after each step.
    #[must_use]
    pub const fn left(&self) -> usize {
        match self.answers {
            Answers::Burst => 0,
            Answers::WholeFills => WAITING,
        }
    }

    /// Runs `input` and fails unless `left` orders have no answer after it.
    fn expect(&mut self, mut input: StepInput, left: usize) -> Result<(), Error> {
        let found = self.run(&mut input)?;
        if found == left {
            Ok(())
        } else {
            Err(Error::new(format!(
                "{found} orders wait in place of {left}"
            )))
        }
    }

    fn changes(&self, fills: Vec<Change>) -> Response {
        Response::Changes {
            outputs: vec![fills, Vec::new()],
            rng: self.rng.clone(),
            update_again: false,
        }
    }

    /// Prepares the next step outside the measurement: new orders, and the broker's answer to all
    /// of them.
    ///
    /// # Errors
    ///
    /// If the rows don't fit together, or the answer can't be encoded.
    pub fn prepare(&mut self) -> Result<StepInput, Error> {
        self.now = Timestamp(self.now.0 + 1);
        let (orders, fills) = match self.answers {
            Answers::Burst => {
                let orders = named_rows("time", "quantity", 1.0, self.now, self.rows)?;
                let fills = named_rows("order", "remaining", 0.0, self.now, self.rows)?;
                (orders, Change::Append(fills))
            }
            Answers::WholeFills => {
                // The order has the last of the ids that the fills have.
                let fills = named_rows("order", "remaining", 0.0, self.now, self.rows)?;
                let all = named_rows("time", "quantity", 1.0, self.now, self.rows)?;
                let last = all.copy_rows(self.rows.saturating_sub(1)..self.rows);
                let last = last.ok_or_else(|| Error::new("no order"))?;
                (last, Change::Reset(fills))
            }
        };
        let answer = encoded(&self.changes(vec![fills]))?;
        Ok(StepInput {
            orders: Change::Append(orders),
            answer,
        })
    }

    /// The measured step. Returns how many orders have no answer after it, which is
    /// [`left`](Self::left).
    ///
    /// # Errors
    ///
    /// If the broker's update fails.
    pub fn run(&mut self, input: &mut StepInput) -> Result<usize, Error> {
        self.answer
            .swap(&RefCell::new(std::mem::take(&mut input.answer)));
        let inputs = [Input {
            dataset: rows_of(&input.orders),
            changes: core::slice::from_ref(&input.orders),
        }];
        let mut context = Context::new(self.now, &mut self.rng, false);
        self.node
            .update(&mut context, &inputs)
            .map_err(|error| Error::context("the broker's Update", error))?;
        Ok(self.link.unanswered_orders().list().len())
    }
}

/// The ports of the broker, in answer to its Init.
fn ports() -> Response {
    let schema = |key: &str, more: &[(&str, ColumnType)], tags: Vec<String>| Schema {
        columns: [(key, ColumnType::Timestamp), ("id", ColumnType::I64)]
            .iter()
            .chain(more)
            .map(|&(name, kind)| ColumnSpec::new(name, kind))
            .collect(),
        key: None,
        tags,
    };
    let number = |name| (name, ColumnType::F64);
    let mut orders = schema("time", &[number("quantity")], vec![ORDERS.into()]);
    orders.key = Some(ColumnType::Timestamp);
    let resting = [
        ("strategy", ColumnType::Bool),
        number("remaining"),
        number("stop"),
    ];
    Response::Ports {
        inputs: vec![orders],
        outputs: vec![
            schema("order", &[number("remaining")], Vec::new()),
            schema("time", &resting, Vec::new()),
        ],
        optional_inputs: Vec::new(),
    }
}

const fn rows_of(change: &Change) -> &Dataset {
    let (Change::Append(rows)
    | Change::Reset(rows)
    | Change::UpdateLast(rows)
    | Change::Revise { with: rows, .. }) = change;
    rows
}

/// `count` rows about orders that were all placed at `placed`, with the ids from 0 on, the time in the
/// column `time` and `value` in the column `number`.
fn named_rows(
    time: &str,
    number: &str,
    value: f64,
    placed: Timestamp,
    count: usize,
) -> Result<Dataset, Error> {
    let columns = vec![
        Column::new(time, ColumnValues::Timestamp(vec![placed; count])),
        Column::new("id", ColumnValues::I64((0..).take(count).collect())),
        Column::new(number, ColumnValues::F64(vec![value; count])),
    ];
    let key = Some(time).filter(|&time| time == "time");
    Dataset::new(columns, key).map_err(|error| Error::context("the rows", error))
}

fn encoded(response: &Response) -> Result<Vec<u8>, Error> {
    let encoded = response.encode();
    encoded.map_err(|error| Error::context("encoding the broker's answer", error))
}
