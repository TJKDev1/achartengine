//! A panel plugin for the hosts' tests, which lists the rows the app hands it as App data
//! (ADR 0102).
//!
//! It reads the data named `test.rows.1` as text and draws each line. Data by that name that
//! isn't UTF-8 is an error, and it ignores every other name. Its title counts the data it took.
//!
//! A press fetches `https://news.example.com/`, and the title then says what the host answered,
//! so a test can see which licences let the panel reach the network. It tries a storage call while
//! it takes the data `test.probe.1`, and the title says what the host answered to that too. The
//! data `test.trap.1` makes it trap.

use achart_sdk::core::{Change, Context, Input, Node, NodeError, Schema};
use achart_sdk::draw::input::{Input as Event, PointerAction};
use achart_sdk::draw::text::Measure;
use achart_sdk::draw::theme::{ColorToken, FontToken, LengthToken, Lengths, WeightToken};
use achart_sdk::draw::{Command, Font, Point, Weight};
use achart_sdk::host::{HostError, net, storage};
use achart_sdk::panel::{self, AppData, Handled, View, Viewed};
use achart_sdk::{Panel, Permission, Settings};

#[derive(Debug, Default)]
struct QuoteList {
    rows: Vec<String>,
    /// How many times the panel took rows.
    taken: u32,
    /// What the host answered the latest call the panel tried.
    answer: Option<String>,
}

impl Node for QuoteList {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

impl Panel for QuoteList {
    fn view(
        &mut self,
        _view: &View,
        lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        let line_height = 1.5 * lengths.length(LengthToken::TextMd);
        let mut y = 0.0;
        let commands = self
            .rows
            .iter()
            .map(|row| {
                y += line_height;
                Command::Text {
                    origin: Point::new(0.0, y),
                    content: row.clone(),
                    size: LengthToken::TextMd.into(),
                    color: ColorToken::Text.into(),
                    font: Font::Token(FontToken::Ui),
                    weight: Weight::Token(WeightToken::Text),
                }
            })
            .collect();
        let title = match &self.answer {
            Some(answer) => format!("{}: {answer}", self.taken),
            None => self.taken.to_string(),
        };
        Ok(Viewed {
            commands,
            title,
            ..Viewed::default()
        })
    }

    fn input(
        &mut self,
        event: &panel::Event,
        _lengths: &Lengths,
        _measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let pressed = matches!(
            event,
            panel::Event::Input(Event::Pointer(pointer))
                if matches!(pointer.action, PointerAction::Pressed(_))
        );
        if pressed {
            self.note(net::get("https://news.example.com/"));
        }
        Ok(Handled {
            used: pressed,
            redraw: pressed,
            ..Handled::default()
        })
    }

    fn app_data(&mut self, data: &AppData) -> Result<(), String> {
        match data.name.as_str() {
            "test.rows.1" => {
                let text = std::str::from_utf8(&data.data).map_err(|error| error.to_string())?;
                self.rows = text.lines().map(str::to_owned).collect();
                self.taken += 1;
            }
            "test.probe.1" => self.note(storage::get("key")),
            "test.trap.1" => trap(),
            _ => {}
        }
        Ok(())
    }
}

#[expect(clippy::panic, reason = "the tests need a panel that traps")]
fn trap() {
    panic!("the data asks for a trap");
}

impl QuoteList {
    /// Keeps what the host answered a call. Dropping the token forgets the call.
    fn note<T>(&mut self, answer: Result<T, HostError>) {
        self.answer = Some(match answer {
            Ok(_token) => "took the call".into(),
            Err(error) => error.message,
        });
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "`panel_plugin!` takes a function that can refuse the settings"
)]
fn quote_list(_settings: &Settings) -> Result<QuoteList, String> {
    Ok(QuoteList::default())
}

achart_sdk::panel_plugin!(
    quote_list,
    id = "test.quote-list",
    permissions = [Permission::Storage, Permission::Net(&["news.example.com"])]
);
