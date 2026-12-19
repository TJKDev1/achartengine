use std::collections::VecDeque;
use std::rc::Rc;

use achart_host_wasmtime::testing::topics::{SYMBOL, SymbolChange, TopicMessage};
use achart_host_wasmtime::testing::{
    Measure, Metrics, PanelCallError, Run, TestHost, TestPanel, exact_text, plugin_panel_in,
};
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, Rng, Schema, StrValues, Timestamp,
};
use achart_sdk::draw::input::{
    Button, Input as Event, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction,
    PointerEvent, TextEvent,
};
use achart_sdk::draw::text::Boundary;
use achart_sdk::draw::theme::{LengthToken, Lengths};
use achart_sdk::draw::{Command, Point};
use achart_sdk::panel::{Cursor, Event as PanelEvent, Handled, ThemeValues, View};
use achart_sdk::{Panel, Settings, SettingsCodec};
use achart_ui::{Key, TableRows};

use super::{
    ID, MAX_SYMBOLS, Quote, Rows, SETTINGS, SYMBOLS_KEY, Watchlist, decode_symbols, encode_symbols,
    quote_of, watchlist,
};

/// Fuel for each request and message, far more than any of them takes.
const FUEL: u64 = 1_000_000_000;

/// Measures every character as half the size wide, as a fixed-width font would.
struct HalfEm;

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let width = run.size / 2.0;
        let mut boundaries = Vec::new();
        let mut x = 0.0;
        for (offset, _) in run.content.char_indices() {
            boundaries.push(Boundary { offset, x });
            x += width;
        }
        boundaries.push(Boundary {
            offset: run.content.len(),
            x,
        });
        Metrics {
            advance: x,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries,
        }
    }
}

/// A point on the second row. With the base lengths in a panel of [`view`]'s size, the table's
/// header is from y 30 to 50, and its rows are 20 pixels high below that.
const SECOND_ROW: (f32, f32) = (20.0, 80.0);
/// A point on the field, which is from y 2 to 22 and x 2 to 276.
const FIELD: (f32, f32) = (100.0, 12.0);

fn view(focused: bool) -> View {
    View {
        width: 320.0,
        height: 240.0,
        step: 1,
        focused,
    }
}

/// A theme with a wider gap and less padding than the base.
fn theme() -> ThemeValues {
    ThemeValues {
        lengths: vec![
            (LengthToken::MediumSpace.name().into(), 10.0),
            (LengthToken::SmallSpace.name().into(), 3.5),
        ],
        ..ThemeValues::default()
    }
}

fn settings(ports: i64) -> Settings {
    Settings::new().with("ports", ports).with("group", 3_i64)
}

fn start(host: &TestHost, ports: i64) -> TestPanel {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let encoded = settings(ports).encode().unwrap();
    plugin_panel_in(host, &wasm, &encoded, FUEL, Rc::new(HalfEm)).unwrap()
}

fn pointer(action: PointerAction, (x, y): (f32, f32)) -> PanelEvent {
    PanelEvent::Input(Event::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::NONE,
    }))
}

fn press(at: (f32, f32)) -> PanelEvent {
    pointer(PointerAction::Pressed(Button::Primary), at)
}

fn release(at: (f32, f32)) -> PanelEvent {
    pointer(PointerAction::Released(Button::Primary), at)
}

fn key(key: KeyName) -> PanelEvent {
    PanelEvent::Input(Event::Key(KeyEvent {
        key: key.clone(),
        unmodified: key,
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    }))
}

fn commit(text: &str) -> PanelEvent {
    PanelEvent::Text(TextEvent::Commit(text.into()))
}

/// Bars with `closes`, one a time unit apart from `first`.
fn bars(first: i64, closes: &[f64]) -> Dataset {
    let times = (first..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

/// What each port holds after an update and what changed in it.
#[derive(Clone)]
struct Feed(Vec<(Dataset, Vec<Change>)>);

fn update(node: &mut dyn Node, now: i64, feed: &Feed) -> Vec<Vec<Change>> {
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(now), &mut rng, now == 0);
    let inputs: Vec<Input<'_>> = feed
        .0
        .iter()
        .map(|(dataset, changes)| Input { dataset, changes })
        .collect();
    node.update(&mut context, &inputs).unwrap()
}

/// The text of every command in `commands`, inside clips too, in order.
fn texts(commands: &[Command]) -> Vec<String> {
    commands
        .iter()
        .flat_map(|command| match command {
            Command::Text { content, .. } => vec![content.clone()],
            Command::Clip { commands, .. } => texts(commands),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. } => Vec::new(),
        })
        .collect()
}

/// Types `symbol` in the field and presses Enter, as the user adds one.
fn type_symbol(panel: &mut TestPanel, symbol: &str) {
    for event in [
        press(FIELD),
        release(FIELD),
        commit(symbol),
        key(KeyName::Named(NamedKey::Enter)),
    ] {
        panel.panel.input(event).unwrap();
    }
}

/// Stores `symbols` in `host` through a watchlist's field, as a user adds them, and closes it.
fn store(host: &TestHost, symbols: &[&str]) {
    let mut panel = start(host, 0);
    update(&mut panel.node, 0, &Feed(Vec::new()));
    panel.panel.view(view(true)).unwrap();
    for symbol in symbols {
        type_symbol(&mut panel, symbol);
    }
}

/// A message to both panels, in order.
enum Step {
    Theme(ThemeValues),
    View(View),
    Input(PanelEvent),
    Update(Feed),
}

/// Two ports' first bars, then one more bar on the first.
fn feeds() -> (Feed, Feed) {
    let (btc, eth) = (bars(0, &[100.0, 101.0]), bars(0, &[50.0, 49.0]));
    let first = Feed(vec![
        (btc.clone(), vec![Change::Reset(btc)]),
        (eth.clone(), vec![Change::Reset(eth.clone())]),
    ]);
    let next = Feed(vec![
        (
            bars(0, &[100.0, 101.0, 99.5]),
            vec![Change::Append(bars(2, &[99.5]))],
        ),
        (eth, Vec::new()),
    ]);
    (first, next)
}

/// The wasm panel and its native twin, and the lengths of the last Theme.
struct Twins {
    plugin: TestPanel,
    native: Watchlist,
    lengths: Lengths,
}

impl Twins {
    /// Both panels with two ports and the symbols BTC and ETH, the wasm one's from the store.
    fn new() -> Self {
        let host = TestHost::default();
        store(&host, &["BTC", "ETH"]);
        let mut native = watchlist(&settings(2)).unwrap();
        native.rows.symbols = vec!["BTC".into(), "ETH".into()];
        Self {
            plugin: start(&host, 2),
            native,
            lengths: Lengths::base(),
        }
    }

    /// What each panel answers to `step`, the `n`th, as text.
    fn answer(&mut self, n: usize, step: Step) -> (String, String) {
        let Self {
            plugin,
            native,
            lengths,
        } = self;
        match step {
            Step::Theme(values) => {
                *lengths = values.lengths();
                (
                    exact_text(&plugin.panel.theme(values)),
                    exact_text(&Ok::<(), PanelCallError>(())),
                )
            }
            Step::View(view) => (
                exact_text(&plugin.panel.view(view)),
                exact_text(
                    &native
                        .view(&view, lengths, &HalfEm)
                        .map_err(PanelCallError::Plugin),
                ),
            ),
            Step::Input(event) => (
                exact_text(&plugin.panel.input(event.clone())),
                exact_text(
                    &native
                        .input(&event, lengths, &HalfEm)
                        .map_err(PanelCallError::Plugin),
                ),
            ),
            Step::Update(feed) => {
                let now = i64::try_from(n).unwrap();
                (
                    exact_text(&update(&mut plugin.node, now, &feed)),
                    exact_text(&update(native, now, &feed)),
                )
            }
        }
    }
}

/// Bars, a click on a row, a symbol typed into the field, a theme change and more bars.
fn steps() -> Vec<Step> {
    let (first, next) = feeds();
    let again = Feed(first.0.iter().cloned().map(unchanged).collect());
    vec![
        Step::Update(first),
        Step::View(view(true)),
        Step::Input(press(SECOND_ROW)),
        Step::Input(release(SECOND_ROW)),
        Step::Update(again),
        Step::View(view(true)),
        Step::Input(press(FIELD)),
        Step::Input(release(FIELD)),
        Step::Input(PanelEvent::Text(TextEvent::FocusGained)),
        Step::Input(commit("SOL")),
        Step::View(view(true)),
        Step::Input(key(KeyName::Named(NamedKey::Enter))),
        Step::View(view(true)),
        Step::Theme(theme()),
        Step::View(view(true)),
        Step::Input(pointer(PointerAction::Moved, (20.0, 60.0))),
        Step::View(view(false)),
        Step::Update(next),
        Step::View(view(true)),
    ]
}

#[test]
fn the_plugin_answers_as_the_native_panel_to_the_bit() {
    let mut twins = Twins::new();
    for (n, step) in steps().into_iter().enumerate() {
        let (from_wasm, from_native) = twins.answer(n, step);
        assert_eq!(from_wasm, from_native, "step {n}");
    }
    let Twins {
        native, lengths, ..
    } = &mut twins;
    let shown = texts(&native.view(&view(true), lengths, &HalfEm).unwrap().commands);
    for text in ["BTC", "99.50", "-1.49%", "ETH", "49.00", "-2.00%", "SOL"] {
        assert!(
            shown.iter().any(|shown| shown == text),
            "{text} in {shown:?}"
        );
    }
}

/// A port's dataset with nothing changed.
fn unchanged((dataset, _changes): (Dataset, Vec<Change>)) -> (Dataset, Vec<Change>) {
    (dataset, Vec::new())
}

#[test]
fn a_click_publishes_the_symbol_with_the_group_and_wakes_the_node_to_write_it() {
    let host = TestHost::default();
    store(&host, &["BTC", "ETH"]);
    let listener = host.bus.listen(SYMBOL);
    let mut plugin = start(&host, 2);
    let (first, _next) = feeds();
    assert_eq!(
        update(&mut plugin.node, 0, &first),
        [Vec::new()],
        "nothing picked"
    );
    plugin.panel.view(view(true)).unwrap();
    let pressed = plugin.panel.input(press(SECOND_ROW)).unwrap();
    assert_eq!(
        pressed,
        Handled {
            used: true,
            redraw: true,
            wake: true,
            cursor: Cursor::Hand,
        }
    );
    let _unreached = host.bus.deliver();
    let published: Vec<SymbolChange> = listener
        .take()
        .iter()
        .map(|delivered| SymbolChange::decode(&delivered.message).unwrap())
        .collect();
    assert_eq!(
        published,
        [SymbolChange {
            source: ID.into(),
            group: Some(3),
            symbol: "ETH".into(),
        }]
    );
    let written = update(&mut plugin.node, 1, &first);
    assert_eq!(picked(&written), Some("ETH".into()));
    assert_eq!(update(&mut plugin.node, 2, &first), [Vec::new()], "once");
    plugin.panel.input(release(SECOND_ROW)).unwrap();
    let again = plugin.panel.input(press(SECOND_ROW)).unwrap();
    assert!(!again.wake, "the same symbol again: {again:?}");
}

/// The symbol an update wrote, if it wrote one.
fn picked(written: &[Vec<Change>]) -> Option<String> {
    let [changes] = written else {
        panic!("one output: {written:?}");
    };
    let Some(Change::Reset(picked)) = changes.first() else {
        return None;
    };
    let Some(ColumnValues::Str(symbols)) = picked.column("symbol").map(|column| &column.values)
    else {
        panic!("{picked:?}");
    };
    symbols.get(0).map(String::from)
}

#[test]
fn the_symbols_live_in_the_store_and_outlast_the_panel() {
    let host = TestHost::default();
    store(&host, &["BTC", " ETH ", "BTC", "", "A B"]);
    let stored = host
        .storage
        .borrow()
        .get(ID, SYMBOLS_KEY)
        .map(<[u8]>::to_vec);
    assert_eq!(
        stored.as_deref(),
        Some(&b"BTC\nETH"[..]),
        "trimmed, without the repeat, the blank or the space"
    );
    let mut reopened = start(&host, 0);
    update(&mut reopened.node, 0, &Feed(Vec::new()));
    let shown = texts(&reopened.panel.view(view(true)).unwrap().commands);
    assert_eq!(
        shown,
        [
            "", "Add", "Symbol", "Last", "Change", "BTC", "", "", "ETH", "", ""
        ]
    );
}

#[test]
fn a_symbol_waits_in_the_field_until_the_store_answers() {
    let host = TestHost::default();
    store(&host, &["BTC", "ETH"]);
    let mut plugin = start(&host, 0);
    plugin.panel.view(view(true)).unwrap();
    type_symbol(&mut plugin, "SOL");
    let stored = || {
        host.storage
            .borrow()
            .get(ID, SYMBOLS_KEY)
            .map(<[u8]>::to_vec)
    };
    assert_eq!(
        stored().as_deref(),
        Some(&b"BTC\nETH"[..]),
        "the store kept its list"
    );
    update(&mut plugin.node, 0, &Feed(Vec::new()));
    let shown = texts(&plugin.panel.view(view(true)).unwrap().commands);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("SOL"),
        "still in the field"
    );
    plugin
        .panel
        .input(key(KeyName::Named(NamedKey::Enter)))
        .unwrap();
    assert_eq!(stored().as_deref(), Some(&b"BTC\nETH\nSOL"[..]));
}

#[test]
fn a_key_typed_in_the_focused_field_is_the_panels_and_others_go_on() {
    let host = TestHost::default();
    let mut plugin = start(&host, 0);
    update(&mut plugin.node, 0, &Feed(Vec::new()));
    plugin.panel.view(view(true)).unwrap();
    let k = || key(KeyName::Character("k".into()));
    assert!(
        !plugin.panel.input(k()).unwrap().used,
        "no field has focus, so the keymap gets it"
    );
    plugin.panel.input(press(FIELD)).unwrap();
    plugin.panel.input(release(FIELD)).unwrap();
    assert!(plugin.panel.input(k()).unwrap().used, "the field types it");
    let escape = key(KeyName::Named(NamedKey::Escape));
    assert!(
        !plugin.panel.input(escape).unwrap().used,
        "a key that doesn't type goes on"
    );
}

#[test]
fn a_theme_lays_the_table_out_again_from_the_quotes_it_has() {
    let mut native = watchlist(&settings(2)).unwrap();
    native.rows.symbols = vec!["BTC".into(), "ETH".into()];
    update(&mut native, 0, &feeds().0);
    let quotes = native.rows.quotes.clone();
    let base = native.view(&view(true), &Lengths::base(), &HalfEm).unwrap();
    let themed = native
        .view(&view(true), &theme().lengths(), &HalfEm)
        .unwrap();
    assert_eq!(texts(&base.commands), texts(&themed.commands));
    assert_ne!(base.commands, themed.commands, "laid out again");
    assert_eq!(native.rows.quotes, quotes);
}

#[test]
fn a_port_without_changes_keeps_its_quote() {
    let mut native = watchlist(&settings(1)).unwrap();
    let first = bars(0, &[10.0, 11.0]);
    update(
        &mut native,
        0,
        &Feed(vec![(first.clone(), vec![Change::Reset(first)])]),
    );
    // A dataset that would give another quote, with no changes, isn't read.
    update(
        &mut native,
        1,
        &Feed(vec![(bars(0, &[1.0, 2.0]), Vec::new())]),
    );
    assert_eq!(
        native.rows.quotes,
        [Some(Quote {
            last: "11.00".into(),
            change: "+10.00%".into(),
        })]
    );
}

#[test]
fn a_quote_is_the_last_close_and_its_change_from_the_one_before() {
    let cases = [
        (vec![], None),
        (vec![5.0], Some(("5.00", ""))),
        (vec![0.0, 2.0], Some(("2.00", ""))),
        (vec![4.0, 3.0], Some(("3.00", "-25.00%"))),
        (vec![1.0, 2.0, 3.0], Some(("3.00", "+50.00%"))),
    ];
    for (closes, expected) in cases {
        let expected = expected.map(|(last, change)| Quote {
            last: last.into(),
            change: change.into(),
        });
        assert_eq!(quote_of(&bars(0, &closes)), expected, "{closes:?}");
    }
    let no_close = Dataset::new(
        vec![Column::new("open", ColumnValues::F64(vec![1.0]))],
        None,
    )
    .unwrap();
    assert_eq!(quote_of(&no_close), None, "no close column");
    let wrong_type =
        Dataset::new(vec![Column::new("close", ColumnValues::I64(vec![1]))], None).unwrap();
    assert_eq!(quote_of(&wrong_type), None, "closes that aren't f64");
}

#[test]
fn the_store_keeps_one_symbol_per_line() {
    let symbols = vec!["BTC".to_owned(), "ETH".to_owned()];
    assert_eq!(encode_symbols(&symbols), "BTC\nETH");
    assert_eq!(decode_symbols(b"BTC\nETH"), symbols);
    assert_eq!(decode_symbols(b"\nBTC\n\nETH\n"), symbols, "blank lines");
    let many: Vec<String> = (0..=MAX_SYMBOLS).map(|n| format!("S{n}")).collect();
    let decoded = decode_symbols(encode_symbols(&many).as_bytes());
    assert_eq!(decoded.len(), MAX_SYMBOLS, "as many as the list holds");
    assert_eq!(
        decode_symbols(b" BTC \nA B\nBTC\n\tETH\nX\x07Y"),
        symbols,
        "trimmed, without the space, the repeat or the control character"
    );
    assert_eq!(decode_symbols(b"B\xffC"), ["B\u{fffd}C"], "not UTF-8");
}

#[test]
fn the_list_holds_at_most_64_symbols() {
    let mut native = watchlist(&SETTINGS.defaults()).unwrap();
    native.rows.symbols = (0..MAX_SYMBOLS - 1).map(|n| format!("S{n}")).collect();
    for symbol in ["LAST", "PAST"] {
        native.draft = symbol.into();
        native.add();
    }
    assert_eq!(native.rows.symbols.len(), MAX_SYMBOLS);
    assert_eq!(native.rows.symbols.last().map(String::as_str), Some("LAST"));
    assert_eq!(native.draft, "PAST", "kept, since it didn't fit");
}

#[test]
fn the_settings_give_the_ports_and_the_group() {
    let built = |settings: &Settings| watchlist(settings).map(|list| (list.ports, list.group));
    assert_eq!(
        built(&SETTINGS.defaults()),
        Ok((1, Some(1))),
        "the defaults"
    );
    assert!(built(&Settings::new()).is_err(), "no settings");
    assert_eq!(
        built(
            &SETTINGS
                .defaults()
                .with("ports", 64_i64)
                .with("group", 0_i64)
        ),
        Ok((64, None)),
        "group 0 is none"
    );
    assert_eq!(
        built(&SETTINGS.defaults().with("group", 99_i64)),
        Ok((1, Some(99)))
    );
    for (field, value, refusal) in [
        ("ports", 65, "ports must be from 0 to 64"),
        ("ports", -1, "ports must be from 0 to 64"),
        ("group", 100, "group must be from 0 to 99"),
        ("group", -1, "group must be from 0 to 99"),
    ] {
        let settings = SETTINGS.defaults().with(field, i64::from(value));
        assert_eq!(built(&settings), Err(refusal.into()), "{field} {value}");
    }
    let list = watchlist(&settings(3)).unwrap();
    assert_eq!(list.inputs(), vec![closes_by_time(); 3]);
    assert_eq!(
        list.outputs(),
        [Schema {
            columns: vec![ColumnSpec::new("symbol", ColumnType::Str)],
            key: None,
            tags: Vec::new(),
        }]
    );
}

/// What a watchlist's port takes and a source of bars gives: closes keyed by time.
fn closes_by_time() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

#[test]
fn a_row_is_keyed_by_its_symbol() {
    let rows = Rows {
        symbols: vec!["BTC".into(), "ETH".into()],
        quotes: Vec::new(),
    };
    assert_eq!(rows.key(0), Some(Key::named("BTC")));
    assert_eq!(rows.key(1), Some(Key::named("ETH")));
    assert_eq!(rows.key(2), None, "past the last row");
    let moved = Rows {
        symbols: vec!["SOL".into(), "BTC".into()],
        quotes: Vec::new(),
    };
    assert_eq!(moved.key(1), rows.key(0), "the key follows the symbol");
}

/// A source that sends its batches of bars, one a step it's woken.
#[derive(Debug)]
struct ScriptSource(VecDeque<Vec<Change>>);

impl Node for ScriptSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![closes_by_time()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.0.pop_front().unwrap_or_default()])
    }
}

fn source() -> ScriptSource {
    ScriptSource(VecDeque::from([
        vec![Change::Reset(bars(0, &[100.0, 101.0]))],
        vec![Change::Append(bars(2, &[102.0]))],
    ]))
}

fn description(kind: &str) -> NodeDescription {
    let settings = if kind == ID {
        settings(1)
    } else {
        Settings::new()
    };
    NodeDescription {
        kind: kind.into(),
        settings: settings.encode().unwrap(),
        settings_version: 1,
    }
}

#[test]
fn a_replay_gives_the_same_outputs_from_the_journal_without_the_panels_input() {
    let host = TestHost::default();
    let mut graph = Graph::with_seed(1);
    let bars_node = graph.add_node(Box::new(source()), description("source"));
    let TestPanel {
        node,
        mut panel,
        link,
    } = start(&host, 1);
    assert!(node.journaled(), "a panel is journaled");
    let list = graph.add_node(Box::new(node), description(ID));
    graph.connect(bars_node.output(0), list.input(0)).unwrap();
    graph.step(Timestamp(0)).unwrap();
    panel.view(view(true)).unwrap();
    for event in [
        press(FIELD),
        release(FIELD),
        commit("BTC"),
        key(KeyName::Named(NamedKey::Enter)),
        // The new row is the first, from y 50 to 70.
        press((20.0, 60.0)),
    ] {
        if panel.input(event).unwrap().wake {
            graph.wake(list);
        }
    }
    assert!(!link.has_results(), "the store's set needs no update");
    graph.step(Timestamp(1)).unwrap();
    graph.wake(bars_node);
    graph.step(Timestamp(2)).unwrap();
    let picked = graph.output(list.output(0)).cloned();
    assert_eq!(
        picked.as_ref().and_then(|picked| picked.column("symbol")),
        Some(&Column::new(
            "symbol",
            ColumnValues::Str(StrValues::from_strs(["BTC"]).unwrap())
        ))
    );

    // A host whose panel nobody touches: what it picked comes from the journal.
    let replay_host = TestHost::default();
    let mut factory = |description: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        if description.kind == ID {
            Ok(Box::new(start(&replay_host, 1).node))
        } else {
            Ok(Box::new(source()))
        }
    };
    let mut replayed = Graph::with_seed(1);
    for step in &graph.journal().steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(replayed.outputs_hash(), graph.outputs_hash());
    assert_eq!(replayed.output(list.output(0)).cloned(), picked);
    assert_eq!(
        replayed.output(bars_node.output(0)),
        graph.output(bars_node.output(0))
    );
}

#[test]
fn the_view_is_titled_and_lays_out_with_no_symbols() {
    let mut native = watchlist(&SETTINGS.defaults()).unwrap();
    let viewed = native
        .view(&view(false), &Lengths::base(), &HalfEm)
        .unwrap();
    assert_eq!(viewed.title, "Watchlist");
    assert_eq!(viewed.text_area, None);
    assert_eq!(viewed.popover, None);
    assert_eq!(
        texts(&viewed.commands),
        ["", "Add", "Symbol", "Last", "Change"]
    );
}
