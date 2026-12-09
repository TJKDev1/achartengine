//! An alert sink (DESIGN §10, T9, ADR 0029): each row appended to its input fires one alert.
//!
//! An alert logs its text, publishes it on the bus as an
//! [`achart_sdk::host::bus::Alert`], and posts it to a webhook as JSON:
//! `{"time": 1700000000000000000, "text": "..."}`, with the row's time in nanoseconds since
//! the Unix epoch.
//!
//! The input is any dataset keyed by time, such as a strategy's orders. Resets and revisions
//! fire nothing, so connecting the sink to a chart's history, or seeking a bar replay back,
//! doesn't fire old alerts.
//!
//! Settings:
//!
//! - `text`, a str: what to say. `{column}` is replaced with the row's value in that column,
//!   such as `"bought {quantity}"`, and `{{` and `}}` write `{` and `}`. A row without a value
//!   there shows `-`.
//! - `webhook`, a str: the URL to post to, empty for none. Its host
//!   must be one the user named when they approved the plugin.
//!
//! The plugin keeps going when a call fails: a refused publish, a refused request or a
//! response other than 2xx is logged as a warning. A row whose text can't be written, because
//! the input lacks a column it names, fails the update before any alert of its batch fires.

mod json;
mod template;

use achart_sdk::Setting;
use achart_sdk::Settings;
use achart_sdk::core::{
    Change, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError, Schema, Timestamp,
};
use achart_sdk::host::bus::{self, Alert};
use achart_sdk::host::{HttpMethod, HttpResponse, LogLevel, Token, log, net};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};

use template::Template;

/// Fires an alert for each row appended to its input.
#[derive(Debug)]
struct AlertSink {
    text: Template,
    webhook: Option<String>,
    /// The webhook's responses that haven't arrived.
    posts: Vec<Token<HttpResponse>>,
}

impl Node for AlertSink {
    fn inputs(&self) -> Vec<Schema> {
        // It reads the columns its text names, whatever their types, so the port asks only for
        // a time key.
        vec![Schema {
            columns: Vec::new(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.check_posts();
        let appended = inputs
            .iter()
            .flat_map(|input| input.changes)
            .filter_map(|change| match change {
                Change::Append(rows) => Some(rows),
                Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
            });
        // Every alert is written before any fires, so a row that fails can't leave its batch
        // half sent.
        let mut alerts = Vec::new();
        for rows in appended {
            for row in 0..rows.row_count() {
                let time = row_time(rows, row)?;
                let text = self
                    .text
                    .render(rows, row)
                    .map_err(|message| NodeError { message })?;
                alerts.push(Alert { time, text });
            }
        }
        for alert in &alerts {
            self.fire(alert);
        }
        Ok(Vec::new())
    }
}

impl AlertSink {
    /// Logs `alert`, publishes it and posts it to the webhook.
    fn fire(&mut self, alert: &Alert) {
        log(LogLevel::Info, &alert.text);
        if let Err(error) = bus::publish_alert(alert) {
            log(
                LogLevel::Warn,
                &format!("couldn't publish the alert: {error}"),
            );
        }
        let Some(url) = &self.webhook else {
            return;
        };
        let body = json::alert(alert);
        let headers = [("content-type", "application/json")];
        match net::request(HttpMethod::Post, url, &headers, body.as_bytes()) {
            Ok(token) => self.posts.push(token),
            Err(error) => log(LogLevel::Warn, &format!("couldn't post the alert: {error}")),
        }
    }

    /// Logs the webhook's failures that have arrived, and forgets their tokens.
    fn check_posts(&mut self) {
        self.posts.retain_mut(|token| {
            let Some(result) = token.take() else {
                return true;
            };
            match result {
                Ok(response) if (200..300).contains(&response.status) => {}
                Ok(response) => log(
                    LogLevel::Warn,
                    &format!("the webhook answered the alert with {}", response.status),
                ),
                Err(error) => log(LogLevel::Warn, &format!("couldn't post the alert: {error}")),
            }
            false
        });
    }
}

/// The time of `row`, from the dataset's key.
fn row_time(rows: &Dataset, row: usize) -> Result<Timestamp, NodeError> {
    let time = rows.key().and_then(|key| match &key.values {
        ColumnValues::Timestamp(times) => times.get(row).copied(),
        ColumnValues::F64(_)
        | ColumnValues::I64(_)
        | ColumnValues::Str(_)
        | ColumnValues::Bool(_) => None,
    });
    time.ok_or_else(|| NodeError {
        message: "the input isn't keyed by time".into(),
    })
}

/// Builds the sink from `settings`, or says which setting is wrong.
fn alert_sink(settings: &Settings) -> Result<AlertSink, String> {
    let text = Template::parse(settings.str("text")?)?;
    let webhook = match settings.get("webhook") {
        None => None,
        Some(Setting::Str(url)) if url.is_empty() => None,
        Some(Setting::Str(url)) => Some(url.clone()),
        Some(Setting::Bool(_) | Setting::Int(_) | Setting::F64(_)) => {
            return Err("the setting `webhook` must be a str".into());
        }
    };
    Ok(AlertSink {
        text,
        webhook,
        posts: Vec::new(),
    })
}

/// The alert's settings, which the host checks and an app shows as a form (ADR 0040).
const SETTINGS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Alert",
        fields: &[
            Field::text("text", "Text", "Alert"),
            Field::text("webhook", "Webhook URL", ""),
        ],
    }],
};

achart_sdk::sink_plugin!(
    alert_sink,
    id = "achart.alert",
    settings = SETTINGS,
    permissions = [
        achart_sdk::Permission::UserHosts,
        achart_sdk::Permission::Bus {
            publish: &[bus::ALERT],
            subscribe: &[],
        },
    ]
);

#[cfg(test)]
mod tests;
