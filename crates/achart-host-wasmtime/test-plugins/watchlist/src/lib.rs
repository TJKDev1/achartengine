//! A panel plugin for `achart-host-wasmtime`'s tests: a watchlist built with `achart-ui`,
//! exported with `panel_plugin!` (ADR 0063, DESIGN §10 T7).
//!
//! The watchlist shows a table of symbols with the last close and the change from the close
//! before it. Row `i` shows the bars that arrive on input port `i`, so the app wires a source
//! for each symbol to its row's port; the setting `ports` says how many ports there are. The
//! symbols themselves live in the plugin's store, under the key `symbols`, so they outlast a
//! settings edit, which replaces the node, and a restart. A text field above the table adds a
//! symbol to the end of the list and stores the list again.
//!
//! A click on a row selects it with the table's selected-row tokens, publishes its symbol on
//! `symbol.1` with the link group of the setting `group` (ADR 0052), and wakes the node, whose
//! next update writes the symbol on its one output. The prices are formatted in updates, so a
//! Theme or a View lays the table out again without reading the bars.

use std::borrow::Cow;

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, StrValues,
};
use achart_sdk::draw::text::Measure;
use achart_sdk::draw::theme::Lengths;
use achart_sdk::host::bus::{self, SymbolChange};
use achart_sdk::host::{Token, storage};
use achart_sdk::panel::{self, Cursor, Handled, Popover, TextArea, View, Viewed};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
use achart_sdk::{Panel, Permission, Settings};
use achart_ui::{Area, FieldLook, Handler, Key, Response, Table, TableRows, TextField, Ui, Widget};

/// The plugin's id, which is also the source it names on `symbol.1`.
const ID: &str = "test.watchlist";

/// The key of the store that holds the symbols, one per line, in row order.
const SYMBOLS_KEY: &str = "symbols";

/// The most symbols the list holds, and so the most ports: a port past the last row has no
/// symbol to show.
const MAX_SYMBOLS: usize = 64;

/// The highest link group the setting `group` takes.
const MAX_GROUP: u64 = 99;

/// The symbols and what their bars last said.
#[derive(Debug, Default)]
struct Rows {
    symbols: Vec<String>,
    /// The quote of each port's bars, by port, `None` before a port's first bars.
    quotes: Vec<Option<Quote>>,
}

/// A row's last close and change, formatted when its bars arrive.
#[derive(Clone, Debug, PartialEq)]
struct Quote {
    last: String,
    change: String,
}

/// What the watchlist's widgets send.
#[derive(Clone, Debug, PartialEq)]
enum Message {
    Select(usize),
    Draft(String),
    Add,
}

/// The watchlist panel.
#[derive(Debug)]
struct Watchlist {
    rows: Rows,
    selected: Option<usize>,
    /// What the user has typed in the field and not added yet.
    draft: String,
    ui: Ui,
    /// The number of input ports.
    ports: usize,
    /// The link group the watchlist publishes with, or `None` for none.
    group: Option<u64>,
    /// The store's answer to the read of the symbols, until it comes.
    loading: Option<Token<Option<Vec<u8>>>>,
    /// The symbol the user picked last, which the next update writes.
    picked: Option<String>,
    /// The symbol the node last wrote.
    written: Option<String>,
}

impl TableRows for Rows {
    fn len(&self) -> usize {
        self.symbols.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cow<'_, str> {
        let quote = self.quotes.get(row).and_then(Option::as_ref);
        let cell = match (column, quote) {
            (0, _) => self.symbols.get(row).map(String::as_str),
            (1, Some(quote)) => Some(quote.last.as_str()),
            (2, Some(quote)) => Some(quote.change.as_str()),
            _ => None,
        };
        Cow::Borrowed(cell.unwrap_or(""))
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.symbols.get(index).map(|symbol| Key::named(symbol))
    }
}

/// The watchlist's widgets: the field and button that add a symbol, and the table below them.
fn tree<'a>(rows: &'a Rows, selected: Option<usize>, draft: &'a str) -> Widget<'a, Message> {
    let columns = vec![
        achart_ui::Column::new("Symbol", 96.0),
        achart_ui::Column::new("Last", 80.0),
        achart_ui::Column::new("Change", 72.0),
    ];
    let table = Widget::Table(Table {
        key: Key(1),
        columns,
        rows,
        selected,
        shown: 8,
        label: "Watchlist".into(),
        on_select: Some(Handler::new(Message::Select)),
        on_sort: None,
        on_resize: None,
    });
    let field = Widget::TextField(TextField {
        key: Key(2),
        text: Cow::Borrowed(draft),
        label: "Symbol to add".into(),
        placeholder: Cow::Borrowed(""),
        look: FieldLook::Box,
        on_change: Some(Handler::new(Message::Draft)),
        on_submit: Some(Message::Add),
    });
    let add = Widget::button(Key(3), "Add", Message::Add);
    Widget::column(vec![Widget::row(vec![field, add]), table])
}

impl Watchlist {
    /// Applies what the widgets sent, and says what the event did.
    fn handled(&mut self, response: Response<Message>) -> Handled {
        let mut wake = false;
        for message in response.messages {
            match message {
                Message::Select(row) => wake |= self.select(row),
                Message::Draft(draft) => self.draft = draft,
                Message::Add => self.add(),
            }
        }
        Handled {
            used: response.used,
            redraw: response.redraw,
            wake,
            cursor: abi_cursor(response.cursor),
        }
    }

    /// Selects `row` and publishes its symbol, and says whether the node has a new symbol to
    /// write.
    fn select(&mut self, row: usize) -> bool {
        let Some(symbol) = self.rows.symbols.get(row) else {
            return false;
        };
        self.selected = Some(row);
        let change = SymbolChange {
            source: ID.into(),
            group: self.group,
            symbol: symbol.clone(),
        };
        // Natively, or without the permission, the symbol goes nowhere, and the output still
        // says what the user picked.
        let _published = bus::publish_message(&change);
        let new = self.picked.as_ref() != Some(symbol);
        self.picked = Some(symbol.clone());
        new
    }

    /// Adds the draft to the end of the list and stores the list, if the list [`accepts`] it.
    ///
    /// Until the store's answer comes the draft stays in the field: storing the list then would
    /// replace the symbols the store holds with the one the user typed.
    fn add(&mut self) {
        let symbol = self.draft.trim();
        if self.loading.is_some() || !accepts(&self.rows.symbols, symbol) {
            return;
        }
        self.rows.symbols.push(symbol.into());
        self.draft.clear();
        // The store finishes the set without the node: the token's result tells it nothing it
        // needs. Natively there's no store, and the list lasts as long as the panel.
        let _stored = storage::set(SYMBOLS_KEY, encode_symbols(&self.rows.symbols).as_bytes());
    }

    /// Takes the symbols from the store once its answer comes.
    fn take_stored_symbols(&mut self) {
        let Some(token) = &mut self.loading else {
            return;
        };
        if let Some(answer) = token.take() {
            self.loading = None;
            if let Ok(Some(bytes)) = answer {
                self.rows.symbols = decode_symbols(&bytes);
            }
        }
    }

    /// Formats the quote of each port whose bars changed.
    fn update_quotes(&mut self, inputs: &[Input<'_>]) {
        self.rows.quotes.resize(inputs.len(), None);
        for (input, quote) in inputs.iter().zip(&mut self.rows.quotes) {
            if !input.changes.is_empty() {
                *quote = quote_of(input.dataset);
            }
        }
    }
}

/// The symbols as the store keeps them: one per line.
fn encode_symbols(symbols: &[String]) -> String {
    symbols.join("\n")
}

/// The symbols the store kept, with the lines the list doesn't [`accept`](accepts) left out,
/// since another node of the plugin or a hand edit may have written them. Bytes that aren't
/// UTF-8 read as U+FFFD.
fn decode_symbols(bytes: &[u8]) -> Vec<String> {
    let mut symbols = Vec::new();
    for line in String::from_utf8_lossy(bytes).lines() {
        let symbol = line.trim();
        if accepts(&symbols, symbol) {
            symbols.push(symbol.into());
        }
    }
    symbols
}

/// Whether `symbols` takes `symbol`: it has some text and no whitespace or control characters,
/// the list has room, and the list hasn't got it. A row's key is its symbol, so a repeat would
/// share its hover and focus.
fn accepts(symbols: &[String], symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control())
        && symbols.len() < MAX_SYMBOLS
        && !symbols.iter().any(|known| known == symbol)
}

/// The last close of `bars` and its change from the close before, in percent, or `None` if
/// there are no closes.
fn quote_of(bars: &Dataset) -> Option<Quote> {
    let ColumnValues::F64(closes) = &bars.column("close")?.values else {
        return None;
    };
    let (&last, before) = closes.split_last()?;
    let change = match before.last() {
        Some(&previous) if previous != 0.0 => {
            format!("{:+.2}%", (last - previous) / previous * 100.0)
        }
        Some(_) | None => String::new(),
    };
    Some(Quote {
        last: format!("{last:.2}"),
        change,
    })
}

fn abi_cursor(cursor: achart_ui::Cursor) -> Cursor {
    match cursor {
        achart_ui::Cursor::Arrow => Cursor::Arrow,
        achart_ui::Cursor::Hand => Cursor::Hand,
        achart_ui::Cursor::Text => Cursor::Text,
        achart_ui::Cursor::ResizeLeftRight => Cursor::ResizeLeftRight,
    }
}

/// What each input port takes: bars with a close, keyed by time.
fn bars_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// The one output: the symbol the user picked.
fn picked_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("symbol", ColumnType::Str)],
        key: None,
        tags: Vec::new(),
    }
}

impl Node for Watchlist {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema(); self.ports]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![picked_schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.take_stored_symbols();
        self.update_quotes(inputs);
        if self.picked == self.written {
            return Ok(vec![Vec::new()]);
        }
        self.written.clone_from(&self.picked);
        let symbols = StrValues::from_strs(self.picked.as_deref()).ok_or_else(|| NodeError {
            message: "the symbol is too long".into(),
        })?;
        let picked = Dataset::new(
            vec![Column::new("symbol", ColumnValues::Str(symbols))],
            None,
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(picked)]])
    }
}

impl Panel for Watchlist {
    fn view(
        &mut self,
        view: &View,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Viewed, String> {
        let area = Area {
            width: view.width,
            height: view.height,
            focused: view.focused,
        };
        let tree = tree(&self.rows, self.selected, &self.draft);
        let frame = self.ui.view(&tree, area, lengths, measure);
        Ok(Viewed {
            commands: frame.commands,
            title: "Watchlist".into(),
            text_area: frame.text_area.map(|area| TextArea {
                field: area.field,
                caret: area.caret,
            }),
            popover: frame.popover.map(|popover| Popover {
                rect: popover.rect,
                commands: popover.commands,
            }),
        })
    }

    fn input(
        &mut self,
        event: &panel::Event,
        lengths: &Lengths,
        measure: &dyn Measure,
    ) -> Result<Handled, String> {
        let tree = tree(&self.rows, self.selected, &self.draft);
        let response = match event {
            panel::Event::Input(input) => self.ui.input(&tree, input, lengths, measure),
            panel::Event::Text(text) => self.ui.text(&tree, text, lengths, measure),
        };
        // The tree borrows the rows and the draft, which `handled` changes.
        drop(tree);
        Ok(self.handled(response))
    }
}

/// The settings: how many ports, and the link group the watchlist drives, 0 for none. The
/// symbols aren't settings, since a settings edit replaces the node.
const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Watchlist",
    &[
        // Keep these ranges equal to MAX_SYMBOLS and MAX_GROUP.
        Field::int("ports", "Ports", 1, 0..=64, 1),
        Field::int("group", "Link group", 1, 0..=99, 1),
    ],
)]);

/// Builds the watchlist from the settings, with no symbols until the store's answer comes.
/// A `ports` or `group` that isn't an integer in its range refuses the settings.
fn watchlist(settings: &Settings) -> Result<Watchlist, String> {
    let ports = usize::try_from(settings.int("ports")?)
        .ok()
        .filter(|&ports| ports <= MAX_SYMBOLS)
        .ok_or_else(|| format!("ports must be from 0 to {MAX_SYMBOLS}"))?;
    let group = match u64::try_from(settings.int("group")?) {
        Ok(0) => None,
        Ok(group) if group <= MAX_GROUP => Some(group),
        Ok(_) | Err(_) => return Err(format!("group must be from 0 to {MAX_GROUP}")),
    };
    Ok(Watchlist {
        rows: Rows::default(),
        selected: None,
        draft: String::new(),
        ui: Ui::new(),
        ports,
        group,
        // Without the permission, or natively, the list starts empty and isn't kept.
        loading: storage::get(SYMBOLS_KEY).ok(),
        picked: None,
        written: None,
    })
}

achart_sdk::panel_plugin!(
    watchlist,
    id = "test.watchlist",
    settings = SETTINGS,
    permissions = [
        Permission::Storage,
        Permission::Bus {
            publish: &[bus::SYMBOL],
            subscribe: &[],
        }
    ]
);

#[cfg(test)]
mod tests;
