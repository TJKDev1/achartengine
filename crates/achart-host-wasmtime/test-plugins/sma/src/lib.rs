//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-indicators`' [`Sma`], built for
//! wasm32 and run behind the ABI, so the tests can check that it gives the native results to
//! the bit.
//!
//! It speaks the ABI without an SDK, which #95 will add. [`SmaPlugin`] answers the messages and
//! builds for any target, so its tests run natively. The exports exist only on wasm32.
//!
//! The settings are the period as a little-endian `u32`, followed by the column's name in UTF-8.

#![cfg_attr(
    target_arch = "wasm32",
    expect(
        unsafe_code,
        reason = "the exports read and write the buffers the host hands over by pointer"
    )
)]

#[cfg(target_arch = "wasm32")]
mod exports;

use achart_abi::{ABI_VERSION, Request, Response};
use achart_core::{Change, Context, Dataset, Input, Node, Recomputed, Rng, Timestamp};
use achart_indicators::Sma;

/// The plugin's state between requests.
#[derive(Debug)]
pub struct SmaPlugin {
    /// The node, once Init has set it up.
    node: Option<Recomputed<Sma>>,
    /// The plugin's copy of its one input, kept by applying the changes. `None` until the first
    /// reset.
    input: Option<Dataset>,
    /// The SMA draws no random numbers, but a [`Context`] needs a generator.
    rng: Rng,
}

impl Default for SmaPlugin {
    fn default() -> Self {
        Self {
            node: None,
            input: None,
            rng: Rng::new(0),
        }
    }
}

impl SmaPlugin {
    /// Answers an encoded request with an encoded response.
    pub fn answer_bytes(&mut self, request: &[u8]) -> Vec<u8> {
        let response = match Request::decode(request) {
            Ok(request) => self.answer_request(request).unwrap_or_else(Response::Error),
            Err(error) => Response::Error(format!("couldn't decode the request: {error}")),
        };
        // Encoding fails only for a column over 4 GiB, which wasm32 memory can't hold, so the
        // empty fallback never runs.
        response
            .encode()
            .or_else(|too_large| Response::Error(too_large.to_string()).encode())
            .unwrap_or_default()
    }

    fn answer_request(&mut self, request: Request) -> Result<Response, String> {
        match request {
            Request::Init {
                abi_version,
                settings,
            } => self.init(abi_version, &settings),
            Request::Update {
                now,
                starting_over,
                inputs,
            } => self.update(now, starting_over, &inputs),
        }
    }

    /// Handles Init: sets up the SMA and answers with its ports.
    fn init(&mut self, abi_version: u32, settings: &[u8]) -> Result<Response, String> {
        if abi_version != ABI_VERSION {
            return Err(format!(
                "built for ABI version {ABI_VERSION}, but the host speaks {abi_version}"
            ));
        }
        let node = Recomputed::new(sma(settings)?);
        let ports = Response::Ports {
            inputs: node.inputs(),
            outputs: node.outputs(),
        };
        self.node = Some(node);
        self.input = None;
        Ok(ports)
    }

    /// Handles Update: applies the changes to the plugin's copy of the input and answers with
    /// the SMA's changes.
    fn update(
        &mut self,
        now: Timestamp,
        starting_over: bool,
        inputs: &[Vec<Change>],
    ) -> Result<Response, String> {
        let node = self.node.as_mut().ok_or("Update came before Init")?;
        let [changes] = inputs else {
            return Err(format!("an SMA has one input, got {}", inputs.len()));
        };
        for change in changes {
            apply(&mut self.input, change)?;
        }
        let dataset = self.input.as_ref().ok_or("the input has had no reset")?;
        let mut context = Context::new(now, &mut self.rng, starting_over);
        node.update(&mut context, &[Input { dataset, changes }])
            .map(Response::Changes)
            .map_err(|error| error.message)
    }
}

/// The SMA the settings describe.
fn sma(settings: &[u8]) -> Result<Sma, String> {
    let Some((period, column)) = settings.split_first_chunk::<4>() else {
        return Err("the settings start with a 4-byte period".into());
    };
    let column = str::from_utf8(column).map_err(|error| format!("the column name: {error}"))?;
    Sma::new(column, u32::from_le_bytes(*period)).ok_or_else(|| "the period is 0".into())
}

/// Applies `change` to the plugin's copy of an input, which a reset creates.
fn apply(input: &mut Option<Dataset>, change: &Change) -> Result<(), String> {
    match (input.as_mut(), change) {
        (Some(dataset), change) => change.apply(dataset).map_err(|error| error.to_string()),
        (None, Change::Reset(dataset)) => {
            *input = Some(dataset.clone());
            Ok(())
        }
        (None, Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. }) => {
            Err("an input's first change must be a reset".into())
        }
    }
}

#[cfg(test)]
mod tests;
