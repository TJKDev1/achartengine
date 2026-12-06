//! A compute plugin for `achart-host-wasmtime`'s tests, which fetches a URL through the host.
//!
//! When it's built, it sends a `GET` to `https://prices.example.com/last?symbol=BTC` with an
//! `accept` header. The host adds the user's token `prices-key` as an `x-api-key` header, and
//! an HMAC-SHA256 of the query under the signing key `prices-secret`, in hex, as the query
//! parameter `signature` (ADR 0026).
//!
//! The update that brings the response outputs one row at the update's time: the response's
//! status and the length of its body. Updates before then output nothing, and the update that
//! brings a failure fails with its message. It has no settings and no inputs, so it
//! updates only when it's woken.

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::host::{
    HttpMethod, HttpResponse, KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse,
    Signature, SignatureEncoding, Token, net,
};

/// The query the plugin sends and signs.
const QUERY: &str = "symbol=BTC";

/// The URL the plugin fetches, before the host adds the signature.
const URL: &str = "https://prices.example.com/last?symbol=BTC";

/// Fetches [`URL`] once.
#[derive(Debug)]
struct Fetcher {
    /// The request, until its response arrives.
    fetching: Option<Token<HttpResponse>>,
}

impl Node for Fetcher {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![
                ColumnSpec::new("status", ColumnType::I64),
                ColumnSpec::new("bytes", ColumnType::I64),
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
        let Some(result) = self.fetching.as_mut().and_then(Token::take) else {
            return Ok(vec![Vec::new()]);
        };
        self.fetching = None;
        let response = result.map_err(|error| NodeError {
            message: error.message,
        })?;
        let bytes = i64::try_from(response.body.len()).map_err(|_too_long| NodeError {
            message: "the body is longer than i64::MAX".into(),
        })?;
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("status", ColumnValues::I64(vec![response.status.into()])),
                Column::new("bytes", ColumnValues::I64(vec![bytes])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }
}

/// Starts the request.
fn fetcher(_settings: &Settings) -> Result<Fetcher, String> {
    let secrets = [
        SecretUse::Insert {
            secret: "prices-key",
            place: SecretPlace::Header("x-api-key"),
        },
        SecretUse::Sign(Signature {
            key: "prices-secret",
            key_form: KeyForm::Utf8,
            algorithm: MacAlgorithm::HmacSha256,
            message: vec![MessagePart::Bytes(QUERY.as_bytes())],
            encoding: SignatureEncoding::LowerHex,
            place: SecretPlace::Query("signature"),
        }),
    ];
    let headers = [("accept", "text/plain")];
    let fetching = net::request_with_secrets(HttpMethod::Get, URL, &headers, &[], &secrets)
        .map_err(|error| error.message)?;
    Ok(Fetcher {
        fetching: Some(fetching),
    })
}

achart_sdk::compute_plugin!(
    fetcher,
    id = "test.fetcher",
    permissions = [
        achart_sdk::Permission::Net(&["prices.example.com"]),
        achart_sdk::Permission::Secrets(&["prices-key", "prices-secret"]),
    ]
);

#[cfg(test)]
mod tests;
