//! A compute plugin for `achart-host-wasmtime`'s tests, which holds a WebSocket open through
//! the host.
//!
//! When it's built, it connects to `wss://stream.example.com/trades`, offering the subprotocol
//! `v1`. Once the connection opens, it sends `subscribe`. Each update outputs one row at the
//! update's time: how many text messages have arrived, and the bytes of the last one. An update
//! that brings no message outputs nothing, and the update that brings the end of the connection
//! fails with its close code or error. It has no settings and no inputs, so it updates only when
//! it's woken.

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::host::{SocketEvent, net};

/// Where the plugin connects.
const URL: &str = "wss://stream.example.com/trades";

/// Counts the text messages on one connection.
#[derive(Debug)]
struct Listener {
    feed: net::Connection,
    messages: i64,
}

impl Node for Listener {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![
                ColumnSpec::new("messages", ColumnType::I64),
                ColumnSpec::new("last_bytes", ColumnType::I64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut last_bytes = None;
        while let Some(event) = self.feed.next_event() {
            match event.map_err(|error| node_error(error.message))? {
                SocketEvent::Opened { .. } => {
                    self.feed
                        .send_text("subscribe")
                        .map_err(|error| node_error(error.message))?;
                }
                SocketEvent::Text(text) => {
                    self.messages += 1;
                    last_bytes = Some(text.len());
                }
                SocketEvent::Binary(_) | SocketEvent::ServerEvent { .. } => {}
                SocketEvent::Closed { code, reason } => {
                    return Err(node_error(format!("closed with {code}: {reason}")));
                }
            }
        }
        let Some(last_bytes) = last_bytes else {
            return Ok(vec![Vec::new()]);
        };
        let last_bytes = i64::try_from(last_bytes)
            .map_err(|_too_long| node_error("the message is longer than i64::MAX bytes".into()))?;
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("messages", ColumnValues::I64(vec![self.messages])),
                Column::new("last_bytes", ColumnValues::I64(vec![last_bytes])),
            ],
            Some("time"),
        )
        .map_err(|error| node_error(error.to_string()))?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

fn node_error(message: String) -> NodeError {
    NodeError { message }
}

/// Opens the connection.
fn listener(_settings: &Settings) -> Result<Listener, String> {
    let feed = net::connect(URL, &["v1"]).map_err(|error| error.message)?;
    Ok(Listener { feed, messages: 0 })
}

achart_sdk::compute_plugin!(
    listener,
    id = "test.listener",
    permissions = [achart_sdk::Permission::Net(&["stream.example.com"])]
);

#[cfg(test)]
mod tests;
