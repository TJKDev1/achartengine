use achart_abi::SettingsCodec as _;
use achart_abi::bus::{SymbolChange, TopicMessage as _};
use achart_abi::commands::{self, StaticCommand, StaticCommands};
use achart_abi::manifest::{self, Permission, Role, StaticManifest, StaticPermission};
use achart_abi::palette::{PanePlace, Scope};
use achart_abi::services::{self, StaticNeeded, StaticServices};
use achart_chart::ChartView;
use achart_chart::testing;
use achart_core::{
    ChartId, HostEdit, NodeError, NodeId, RunError, Series, SeriesId, Settings, SettingsLayer,
    Timestamp, Walked,
};
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent};
use achart_draw::theme::{Mode, Theme};
use achart_host::{Command as AbiCommand, Commands, Keybinding, with_section};
use achart_palette::{History, NoIntents, PaletteAction, PaletteEffect, QueryContext};
use achart_series::Line;
use achart_view::{Chart, ChartLayout, LinkGroup, PaneLayout};

use super::{PaletteAdd, PaletteAddError, PaletteAdded};
use crate::host::tests::{host, wasm};
use crate::keymap::{KeyOverrides, Keymap, PrimaryModifier, chord_from_text};
use crate::tests::{deliver_all, empty_folder};
use crate::trust::tests::Halves;
use crate::{
    DesktopError, Host, LogicalSize, NewChart, PaletteContext, PaletteLayer, PaletteSources,
    Platform, Preferences, UnloadError, WORKSPACE_FILE, WindowKey, Windows, WorkspaceError,
};

pub(in crate::palette) const SMA: &str = "achart.sma";
pub(in crate::palette) const LINE: &str = "line";
const SIZE: LogicalSize<u32> = LogicalSize::new(960, 700);

/// The app's commands: undo on `primary+z`, and the palette on its Add scope.
pub(in crate::palette) fn app_commands() -> Commands {
    let bound = [
        ("undo", "Undo", "primary+z"),
        ("palette.add", "Add", "primary+i"),
    ];
    Commands {
        commands: bound
            .iter()
            .map(|&(id, title, _)| AbiCommand::new(id, title))
            .collect(),
        keybindings: bound
            .iter()
            .map(|&(id, _, chord)| Keybinding {
                chord: chord_from_text(chord).unwrap(),
                command: id.into(),
            })
            .collect(),
        menu: Vec::new(),
    }
}

/// A host with the SMA loaded, a window with one chart showing a line of a source's `close`,
/// and the palette.
pub(in crate::palette) struct App {
    pub(in crate::palette) host: Host,
    pub(in crate::palette) windows: Windows,
    pub(in crate::palette) key: WindowKey,
    pub(in crate::palette) chart: ChartId,
    pub(in crate::palette) layer: PaletteLayer,
    pub(in crate::palette) keymap: Keymap,
    pub(in crate::palette) theme: Theme,
    pub(in crate::palette) history: History,
}

/// What the graph and the window hold, to compare before and after.
#[derive(Debug, PartialEq)]
pub(in crate::palette) struct State {
    pub(in crate::palette) nodes: Vec<(NodeId, String, Vec<u8>)>,
    pub(in crate::palette) series: Vec<(SeriesId, Series)>,
    pub(in crate::palette) layers: Vec<(Vec<u8>, SettingsLayer)>,
    pub(in crate::palette) layout: Option<ChartLayout>,
    pub(in crate::palette) undo: Option<String>,
    pub(in crate::palette) can_undo: bool,
    pub(in crate::palette) can_redo: bool,
}

/// What `host`'s graph and the window `key` hold.
fn state_of(host: &Host, windows: &Windows, key: WindowKey) -> State {
    let graph = host.graph();
    State {
        nodes: graph
            .descriptions()
            .map(|(id, description)| (id, description.kind.clone(), description.settings.clone()))
            .collect(),
        series: graph
            .series_in_order()
            .map(|(id, series)| (id, series.clone()))
            .collect(),
        layers: graph
            .layers()
            .map(|(key, layer)| (key.to_vec(), layer.clone()))
            .collect(),
        layout: windows.window(key).unwrap().layout().cloned(),
        undo: graph.undo_label().map(str::to_owned),
        can_undo: graph.can_undo(),
        can_redo: graph.can_redo(),
    }
}

impl App {
    pub(in crate::palette) fn new(test: &str) -> Self {
        let folder = empty_folder(test);
        let mut host = host(&folder);
        host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
        host.add_native_series(LINE, || Box::new(Line)).unwrap();
        let times = (0..10).map(|row| row * 10).collect();
        let source = testing::rows(host.graph_mut(), times).unwrap();
        host.graph_mut().step(Timestamp(0)).unwrap();
        let mut windows = Windows::new(host.bus());
        let new = NewChart {
            view: ChartView::new(),
            chart: Chart {
                viewport: None,
                panes: PaneLayout::default(),
                link: None,
            },
            symbol: String::new(),
            timeframe: String::new(),
        };
        let (key, chart) = windows.open(&mut host, new).unwrap();
        host.graph_mut().begin_group_with_label("Add line");
        host.graph_mut()
            .add_series(testing::line(source, "close", chart))
            .unwrap();
        host.graph_mut().end_group();
        let _none = host.set_preferences(Preferences::empty(folder.join("preferences.toml")));
        let keymap = Keymap::with_primary(
            &app_commands(),
            &[],
            &KeyOverrides::new(),
            PrimaryModifier::Control,
        );
        Self {
            host,
            windows,
            key,
            chart,
            layer: PaletteLayer::new(),
            keymap,
            theme: Theme::new(Mode::Dark),
            history: History::new(),
        }
    }

    pub(in crate::palette) fn state(&self) -> State {
        state_of(&self.host, &self.windows, self.key)
    }

    /// The graph's SMA nodes and their period.
    pub(in crate::palette) fn smas(&self) -> Vec<(NodeId, i64)> {
        self.host
            .graph()
            .descriptions()
            .filter(|(_, description)| description.kind == SMA)
            .map(|(id, description)| {
                let settings = Settings::decode(&description.settings).unwrap();
                (id, settings.int("period").unwrap())
            })
            .collect()
    }

    pub(in crate::palette) fn panes(&self) -> usize {
        let window = self.windows.window(self.key).unwrap();
        window
            .layout()
            .unwrap()
            .chart(self.chart)
            .unwrap()
            .panes
            .panes()
            .len()
    }

    /// Runs `body` with the layer's context, built from the host as an app builds it.
    pub(in crate::palette) fn with_context<R>(
        &self,
        body: impl FnOnce(&PaletteContext<'_>) -> R,
    ) -> R {
        self.with_context_at(100, body)
    }

    /// As [`with_context`](Self::with_context), at the time `now`.
    fn with_context_at<R>(&self, now: i64, body: impl FnOnce(&PaletteContext<'_>) -> R) -> R {
        let built =
            PaletteSources::commands(&self.host, &app_commands(), &self.keymap, Platform::Windows);
        let sources = built.sources();
        let context = PaletteContext {
            rows: QueryContext {
                sources: &sources,
                intents: &NoIntents,
                history: &self.history,
                now: Timestamp(now),
            },
            keymap: &self.keymap,
            theme: &self.theme,
            measure: &Halves,
        };
        body(&context)
    }

    /// Opens the palette on Add and types `text`.
    pub(in crate::palette) fn open_and_type(&mut self, text: &str) {
        let mut layer = core::mem::take(&mut self.layer);
        self.with_context(|context| {
            let opened = layer.open(self.key, Some(Scope::Add), None, &context.rows);
            assert!(opened.is_empty());
            assert!(layer.draw(self.key, SIZE, context).is_some());
            let typed = layer.text(self.key, &TextEvent::Commit(text.into()), context);
            assert!(typed.used);
        });
        self.layer = layer;
    }

    /// Gives `event` to the layer, and applies the add effects it leads to.
    fn input(&mut self, event: &Input) -> Vec<PaletteEffect> {
        let mut layer = core::mem::take(&mut self.layer);
        let response = self.with_context(|context| {
            let response = layer.input(self.key, event, context);
            let _drawn = layer.draw(self.key, SIZE, context);
            response
        });
        self.layer = layer;
        self.apply_all(&response.effects);
        response.effects
    }

    /// Applies each of `effects` that is an add.
    fn apply_all(&mut self, effects: &[PaletteEffect]) -> Vec<PaletteAdded> {
        effects
            .iter()
            .filter_map(|effect| self.apply(effect))
            .map(Result::unwrap)
            .collect()
    }

    fn apply(&mut self, effect: &PaletteEffect) -> Option<Result<PaletteAdded, PaletteAddError>> {
        let add = PaletteAdd {
            series: LINE,
            series_settings: &Settings::new(),
        };
        self.layer
            .apply_add(&mut self.windows, &mut self.host, effect, &add)
    }

    /// Opens the SMA's form from the Add scope, which previews it with its defaults.
    fn previewing(&mut self) -> NodeId {
        self.open_and_type("sma");
        let effects = self.input(&key(NamedKey::Enter, Modifiers::NONE));
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, PaletteEffect::UpdatePreview { .. })),
            "the form previews the contained SMA: {effects:?}"
        );
        assert!(self.layer.is_previewing());
        let [(node, _)] = self.smas()[..] else {
            panic!("one SMA previewed, got {:?}", self.smas());
        };
        node
    }

    /// Lets the selection rest, as an app's ticks do, and applies the add effects it leads to.
    fn rest(&mut self) -> Vec<PaletteAdded> {
        let mut layer = core::mem::take(&mut self.layer);
        let now = 100 + achart_palette::PREVIEW_REST_NANOS;
        let response = self.with_context_at(now, |context| layer.tick(&context.rows));
        self.layer = layer;
        self.apply_all(&response.effects)
    }

    /// Undoes the latest step, and lays the windows out as the walk says.
    fn undo(&mut self) -> Walked {
        let walked = self.host.undo().unwrap();
        if let Walked::Step { app_edits, .. } = &walked {
            let others = self
                .windows
                .walked(self.host.graph(), app_edits, |_, _, _| ChartView::new());
            assert!(others.is_empty());
        }
        walked
    }
}

fn key(named: NamedKey, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: Key::Named(named),
        unmodified: Key::Named(named),
        state: KeyState::Pressed,
        modifiers,
    })
}

fn control_z() -> Input {
    let z = Key::Character("z".into());
    Input::Key(KeyEvent {
        key: z.clone(),
        unmodified: z,
        state: KeyState::Pressed,
        modifiers: Modifiers {
            shift: false,
            control: true,
            alt: false,
            meta: false,
        },
    })
}

fn update(period: i64, place: PanePlace) -> PaletteEffect {
    PaletteEffect::UpdatePreview {
        plugin: SMA.into(),
        inputs: Settings::new().with("period", period),
        place,
    }
}

#[test]
fn the_add_scope_lists_the_loaded_compute_plugins() {
    let mut app = App::new("palette-add-sources");
    let id = app
        .host
        .load_series_plugin(&wasm("achart-plugin-candles"))
        .unwrap();
    let built =
        PaletteSources::commands(&app.host, &app_commands(), &app.keymap, Platform::Windows);
    let [sma] = &built.add_plugins[..] else {
        panic!("the SMA alone, got {:?}", built.add_plugins);
    };
    assert_eq!(sma.plugin_id, SMA);
    assert_eq!(sma.name, app.host.manifest(SMA).unwrap().display_name());
    assert_eq!(&sma.schema, app.host.schema_of(SMA).unwrap(), "its inputs");
    assert_eq!(sma.default_place, PanePlace::Price);
    assert_eq!(built.sources().add_plugins, &built.add_plugins[..]);
    let [candles] = built.sources().series_plugins else {
        panic!("expected the candles series plugin alone");
    };
    assert_eq!(candles.plugin_id, id);
    assert_eq!(candles.name, app.host.manifest(&id).unwrap().display_name());
    assert_eq!(candles.installed_at, Timestamp(0));
    assert!(!candles.bundled);
}

#[test]
fn the_form_previews_the_node_and_add_makes_it_one_step() {
    let mut app = App::new("palette-add-commit");
    let before = app.state();
    let previewed = app.previewing();
    let label = format!("Add {}", app.host.manifest(SMA).unwrap().display_name());
    assert_eq!(
        app.host.graph().undo_label(),
        Some(label.as_str()),
        "the open group is the add's"
    );

    let effects = app.input(&key(NamedKey::Enter, Modifiers::NONE));
    assert!(
        effects.contains(&PaletteEffect::Close),
        "Add closes the box: {effects:?}"
    );
    assert!(!app.layer.is_previewing());
    assert_eq!(app.smas().len(), 1, "the preview is the node Add keeps");
    assert_eq!(app.smas()[0].0, previewed);
    assert_eq!(app.host.graph().undo_label(), Some(label.as_str()));

    assert!(matches!(app.undo(), Walked::Step { .. }));
    assert_eq!(
        app.state().nodes,
        before.nodes,
        "one undo takes the add back"
    );
    assert_eq!(app.state().series, before.series);
    assert_eq!(app.host.graph().undo_label(), Some("Add line"));
}

#[test]
fn add_closes_the_group_of_a_preview_with_the_same_values() {
    let mut app = App::new("palette-add-same-values");
    app.open_and_type("");
    let Some(Ok(PaletteAdded::Previewed(previewed))) = app.apply(&update(5, PanePlace::Price))
    else {
        panic!("a preview");
    };
    let add = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs: Settings::new().with("period", 5),
        place: PanePlace::Price,
    });
    let Some(Ok(PaletteAdded::Added(added))) = app.apply(&add) else {
        panic!("an add");
    };
    assert_eq!(added, previewed, "the preview's node stays");
    assert_eq!(app.smas(), [(previewed.node, 5)]);

    // An Add with other inputs than the preview's abandons it and adds a new node.
    let Some(Ok(PaletteAdded::Previewed(previewed))) = app.apply(&update(5, PanePlace::Price))
    else {
        panic!("a preview");
    };
    let add = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs: Settings::new().with("period", 8),
        place: PanePlace::Price,
    });
    let Some(Ok(PaletteAdded::Added(added))) = app.apply(&add) else {
        panic!("an add");
    };
    assert_ne!(added.node, previewed.node);
    let periods: Vec<i64> = app.smas().iter().map(|&(_, period)| period).collect();
    assert_eq!(periods, [5, 8], "the first add and the second");
    assert!(!app.layer.is_previewing());
}

#[test]
fn the_preview_follows_the_values() {
    let mut app = App::new("palette-add-follows");
    app.open_and_type("");
    let before = app.state();
    let Some(Ok(PaletteAdded::Previewed(first))) = app.apply(&update(5, PanePlace::Price)) else {
        panic!("a preview");
    };
    assert_eq!(app.smas(), [(first.node, 5)]);

    let Some(Ok(PaletteAdded::Previewed(same))) = app.apply(&update(5, PanePlace::Price)) else {
        panic!("a preview");
    };
    assert_eq!(same, first, "the same values keep the node");

    let Some(Ok(PaletteAdded::Previewed(second))) = app.apply(&update(9, PanePlace::New)) else {
        panic!("a preview");
    };
    assert_eq!(
        app.smas(),
        [(second.node, 9)],
        "the new values replace the node"
    );
    assert_eq!(app.panes(), 2, "on a new pane");

    let Some(Ok(PaletteAdded::Previewed(third))) = app.apply(&update(9, PanePlace::Price)) else {
        panic!("a preview");
    };
    assert_eq!(app.smas(), [(third.node, 9)]);
    assert_eq!(app.panes(), 1, "the new pane goes with the node it showed");

    assert_eq!(
        app.apply(&PaletteEffect::AbandonPreview)
            .map(Result::unwrap),
        Some(PaletteAdded::Abandoned)
    );
    assert_eq!(app.state(), before);
    assert_eq!(app.apply(&PaletteEffect::Close).map(Result::unwrap), None);
}

/// Previews the SMA from its form, moves it to a new pane, and returns the state before.
fn previewing_on_a_new_pane(app: &mut App) -> State {
    let before = app.state();
    app.previewing();
    let _moved = app.apply(&update(20, PanePlace::New)).unwrap().unwrap();
    assert_eq!(app.panes(), 2);
    before
}

#[test]
fn leaving_the_form_abandons_the_preview() {
    let mut app = App::new("palette-add-leave-form");
    let before = previewing_on_a_new_pane(&mut app);
    let mut effects = app.input(&key(NamedKey::Escape, Modifiers::NONE));
    if !effects.contains(&PaletteEffect::AbandonPreview) {
        // The first Escape left the field.
        effects = app.input(&key(NamedKey::Escape, Modifiers::NONE));
    }
    assert!(
        effects.contains(&PaletteEffect::AbandonPreview),
        "{effects:?}"
    );
    assert!(app.layer.is_open(), "the box goes back to its rows");
    assert!(!app.layer.is_previewing());
    assert_eq!(app.state(), before);
}

#[test]
fn closing_the_palette_abandons_the_preview() {
    let mut app = App::new("palette-add-close");
    let before = previewing_on_a_new_pane(&mut app);
    let effects = app.layer.close();
    assert_eq!(
        app.apply_all(&effects),
        [PaletteAdded::Abandoned],
        "{effects:?}"
    );
    assert_eq!(app.state(), before);
}

#[test]
fn the_undo_chord_abandons_the_preview_and_nothing_else() {
    let mut app = App::new("palette-add-undo");
    let before = previewing_on_a_new_pane(&mut app);
    let effects = app.input(&control_z());
    assert_eq!(effects, [PaletteEffect::AbandonPreview]);
    assert_eq!(app.state(), before, "the step before the preview stays");
    assert!(app.layer.is_open());
}

#[test]
fn an_outside_edit_abandons_the_preview_first() {
    let mut app = App::new("palette-add-outside");
    let before = previewing_on_a_new_pane(&mut app);
    assert!(
        app.layer
            .before_outside_edit(&mut app.windows, &mut app.host)
            .unwrap()
    );
    assert_eq!(app.state(), before);
    let changed = app
        .windows
        .set_symbol(&mut app.host, app.key, app.chart, "ETHUSD")
        .unwrap();
    assert_eq!(changed.len(), 1);
    assert!(
        !app.layer
            .before_outside_edit(&mut app.windows, &mut app.host)
            .unwrap(),
        "nothing left to abandon"
    );

    // The form stays and adds the node on Add, as its own step after the symbol's.
    let effects = app.input(&key(NamedKey::Enter, Modifiers::NONE));
    assert!(effects.contains(&PaletteEffect::Close), "{effects:?}");
    assert_eq!(app.smas().len(), 1);
    assert!(matches!(app.undo(), Walked::Step { .. }));
    assert!(app.smas().is_empty(), "undo takes the add back alone");
    assert_eq!(app.host.graph().chart(app.chart).unwrap().symbol, "ETHUSD");
}

/// The hook `receive` runs sees the graph with the preview gone and the symbol not yet set.
#[test]
fn a_linked_symbol_abandons_the_preview_before_it_applies() {
    let mut app = App::new("palette-add-linked-symbol");
    let linked = app
        .windows
        .set_link_group(&mut app.host, app.key, app.chart, Some(LinkGroup(1)))
        .unwrap();
    assert!(linked);
    let before = previewing_on_a_new_pane(&mut app);
    let change = SymbolChange {
        source: "example.watchlist".into(),
        group: Some(1),
        symbol: "ETHUSD".into(),
    };
    app.host
        .bus()
        .publish(SymbolChange::TOPIC, change.encode().unwrap())
        .unwrap();
    deliver_all(app.host.bus());

    let key = app.key;
    let layer = &mut app.layer;
    let mut abandoned = None;
    let (_, changed) = app.windows.receive(&mut app.host, &mut |windows, host| {
        let had = layer.before_outside_edit(windows, host).unwrap();
        abandoned = Some((had, state_of(host, windows, key)));
    });
    assert_eq!(
        abandoned,
        Some((true, before)),
        "the preview is gone before the symbol"
    );
    assert_eq!(changed.len(), 1);
    assert_eq!(app.host.graph().chart(app.chart).unwrap().symbol, "ETHUSD");
    assert!(!app.layer.is_previewing());

    assert!(matches!(app.undo(), Walked::Step { .. }));
    assert_eq!(app.host.graph().chart(app.chart).unwrap().symbol, "");
    assert_eq!(app.panes(), 1, "undo takes the symbol back alone");
}

#[test]
fn a_parsed_add_row_adds_without_a_preview() {
    let mut app = App::new("palette-add-plain");
    // The row parses values in the order of the SMA's fields: its column, then its period.
    app.open_and_type("sma close 7");
    let effects = app.input(&key(NamedKey::Enter, Modifiers::NONE));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::UpdatePreview { .. })),
        "{effects:?}"
    );
    assert!(effects.contains(&PaletteEffect::Close));
    let [(_, 7)] = app.smas()[..] else {
        panic!("an SMA of period 7, got {:?}", app.smas());
    };
    assert!(app.host.graph().can_undo());
    assert!(matches!(app.undo(), Walked::Step { .. }));
    assert!(app.smas().is_empty(), "one step");
}

/// Saves your defaults for `id`: its schema's defaults as `change` leaves them.
fn set_your_defaults(app: &mut App, id: &str, change: impl FnOnce(Settings) -> Settings) {
    let schema = app.host.schema_of(id).unwrap().clone();
    let defaults = change(schema.defaults());
    app.host
        .preferences_mut()
        .unwrap()
        .set_plugin(id, &schema, defaults)
        .unwrap();
}

#[test]
fn an_add_takes_your_defaults() {
    let mut app = App::new("palette-add-defaults");
    app.open_and_type("");
    set_your_defaults(&mut app, SMA, |defaults| defaults.with("period", 30));
    let add = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs: Settings::new(),
        place: PanePlace::Price,
    });
    let kind = "indicator.line";
    app.host.add_native_series(kind, || Box::new(Line)).unwrap();
    set_your_defaults(&mut app, kind, |defaults| {
        defaults.with("color", "#112233").with("column", "half")
    });
    let before = app.state();
    let Some(Ok(PaletteAdded::Added(added))) = app.layer.apply_add(
        &mut app.windows,
        &mut app.host,
        &add,
        &PaletteAdd {
            series: kind,
            series_settings: &Settings::new(),
        },
    ) else {
        panic!("an add");
    };
    let [id] = added.series.as_slice() else {
        panic!("one SMA line")
    };
    let line = Settings::decode(&app.host.graph().series(*id).unwrap().settings).unwrap();
    assert_eq!(line.str("color"), Ok("#112233"));
    assert_eq!(line.str("column"), Ok("sma"));
    assert_eq!(
        app.smas(),
        [(added.node, 30)],
        "the period from your defaults"
    );
    let after = app.state();
    assert!(matches!(app.undo(), Walked::Step { .. }));
    assert_eq!(
        app.state(),
        State {
            can_redo: true,
            ..before
        }
    );
    assert!(matches!(app.host.redo().unwrap(), Walked::Step { .. }));
    assert_eq!(app.state(), after);
}

#[test]
fn a_plugin_that_isnt_contained_isnt_previewed() {
    let mut app = App::new("palette-add-not-contained");
    app.open_and_type("");
    let fetcher = wasm("achart-test-plugin-fetcher");
    let manifest = achart_host::read_manifest(&fetcher).unwrap();
    app.host
        .load_plugin(&fetcher, &manifest.permissions)
        .unwrap();
    let before = app.state();
    let preview = PaletteEffect::UpdatePreview {
        plugin: manifest.id.clone(),
        inputs: Settings::new(),
        place: PanePlace::Price,
    };
    let refused = app.apply(&preview).unwrap();
    assert!(
        matches!(&refused, Err(PaletteAddError::NotContained(id)) if *id == manifest.id),
        "{refused:?}"
    );
    assert!(!app.layer.is_previewing());
    assert_eq!(app.state(), before, "no group left open");
}

#[test]
fn an_add_needs_a_window_with_a_chart() {
    let mut app = App::new("palette-add-no-chart");
    let refused = app.apply(&update(5, PanePlace::Price)).unwrap();
    assert!(
        matches!(refused, Err(PaletteAddError::NoChart)),
        "{refused:?}"
    );
    let refused = app.apply(&PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs: Settings::new(),
        place: PanePlace::Price,
    }));
    assert!(
        matches!(refused, Some(Err(PaletteAddError::NoChart))),
        "{refused:?}"
    );
}

#[test]
fn each_error_says_what_failed() {
    let add = crate::AddToChartError::NothingToDraw;
    let add_text = add.to_string();
    let abandon = achart_core::AbandonError::Untracked;
    let abandon_text = abandon.to_string();
    let cases = [
        (
            PaletteAddError::NoChart,
            "the palette isn't over a chart".to_owned(),
        ),
        (
            PaletteAddError::NotContained("test.fetcher".into()),
            "`test.fetcher` can't be previewed".to_owned(),
        ),
        (PaletteAddError::Add(add), add_text),
        (
            PaletteAddError::NotTakenBack(abandon),
            format!("the preview stays added: {abandon_text}"),
        ),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

/// The preview of a selected row that adds `plugin` with `inputs` on a new pane.
fn preview_row(plugin: &str, inputs: Settings) -> PaletteEffect {
    PaletteEffect::PreviewRow {
        plugin: plugin.into(),
        inputs,
        place: PanePlace::New,
    }
}

#[test]
fn a_rested_row_is_previewed_and_leaves_no_trace_when_the_selection_moves() {
    let mut app = App::new("palette-row-preview");
    app.host.graph_mut().step(Timestamp(1)).unwrap();
    let (before, saved) = (app.state(), app.host.graph().save());
    let revision = app.layer.content_revision(&app.host);
    app.open_and_type("sma close 7");
    assert!(app.smas().is_empty(), "not before the selection rests");
    let [PaletteAdded::Previewed(added)] = &app.rest()[..] else {
        panic!("a preview");
    };
    assert_eq!(app.smas(), [(added.node, 7)]);
    app.host.graph_mut().step(Timestamp(2)).unwrap();
    assert_eq!(
        app.layer.content_revision(&app.host),
        revision,
        "an open preview is nothing to save"
    );

    let effects = app.input(&key(NamedKey::Escape, Modifiers::NONE));
    assert!(
        effects.contains(&PaletteEffect::AbandonPreview),
        "{effects:?}"
    );
    assert!(!app.layer.is_previewing());
    assert_eq!(app.state(), before);
    assert_eq!(app.host.graph().save(), saved);
    assert_ne!(
        app.host.graph().revision(),
        revision,
        "the graph did change"
    );
    assert_eq!(
        app.layer.content_revision(&app.host),
        revision,
        "but holds what it held, so there is nothing to save"
    );
}

#[test]
fn a_real_change_still_counts_as_unsaved_after_a_preview() {
    let mut app = App::new("palette-row-unsaved");
    app.open_and_type("");
    let saved_at = app.layer.content_revision(&app.host);
    let row = preview_row(SMA, Settings::new().with("period", 7));
    let mut seen = vec![saved_at];
    for symbol in ["ETHUSD", "BTCUSD"] {
        assert!(matches!(
            app.apply(&row),
            Some(Ok(PaletteAdded::Previewed(_)))
        ));
        // Another window or a plugin changes the chart while the preview is open.
        app.layer
            .before_outside_edit(&mut app.windows, &mut app.host)
            .unwrap();
        assert_eq!(
            app.layer.content_revision(&app.host),
            seen[seen.len() - 1],
            "the preview alone changed nothing"
        );
        let _changed = app
            .windows
            .set_symbol(&mut app.host, app.key, app.chart, symbol)
            .unwrap();
        let revision = app.layer.content_revision(&app.host);
        assert!(!seen.contains(&revision), "{symbol} is unsaved: {seen:?}");
        seen.push(revision);
    }

    // The change stays unsaved through a later preview, too.
    let _previewed = app.apply(&row).unwrap().unwrap();
    let _abandoned = app.apply(&PaletteEffect::AbandonPreview).unwrap().unwrap();
    assert_eq!(app.layer.content_revision(&app.host), seen[2]);
    assert_eq!(app.host.graph().chart(app.chart).unwrap().symbol, "BTCUSD");
}

#[test]
fn a_change_the_preview_does_not_take_back_counts_as_unsaved() {
    let mut app = App::new("palette-row-limit");
    app.open_and_type("");
    let _changed = app
        .windows
        .set_symbol(&mut app.host, app.key, app.chart, "ETHUSD")
        .unwrap();
    let before = app.layer.content_revision(&app.host);
    let saved = app.host.graph().save();
    let row = preview_row(SMA, Settings::new());
    let _previewed = app.apply(&row).unwrap().unwrap();
    // A lower limit drops undo steps, which are saved, and no group takes that back.
    app.host.graph_mut().set_undo_limit(1);
    let _abandoned = app.apply(&PaletteEffect::AbandonPreview).unwrap().unwrap();
    assert_ne!(app.host.graph().save(), saved, "the save changed");
    assert_ne!(app.layer.content_revision(&app.host), before);
}

#[test]
fn a_save_never_writes_a_preview() {
    let mut app = App::new("palette-row-save");
    app.open_and_type("");
    let folder = empty_folder("palette-row-save-workspace");
    let _changed = app
        .windows
        .set_symbol(&mut app.host, app.key, app.chart, "ETHUSD")
        .unwrap();
    let row = preview_row(SMA, Settings::new());
    let _previewed = app.apply(&row).unwrap().unwrap();
    let windows = app.windows.saved();
    assert!(matches!(
        app.host.save_workspace(&folder, &windows),
        Err(WorkspaceError::Previewing)
    ));
    assert!(!folder.join(WORKSPACE_FILE).exists(), "nothing is written");

    assert!(
        app.layer
            .before_outside_edit(&mut app.windows, &mut app.host)
            .unwrap()
    );
    let windows = app.windows.saved();
    app.host.save_workspace(&folder, &windows).unwrap();
    let text = std::fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    assert!(!text.contains(SMA), "without the preview: {text}");
    assert!(text.contains("ETHUSD"), "with the change: {text}");

    // A picked row is an add like any other, which a save writes.
    let inputs = Settings::new().with("period", 9);
    let _previewed = app.apply(&preview_row(SMA, inputs.clone())).unwrap();
    let picked = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs,
        place: PanePlace::New,
    });
    assert!(matches!(
        app.apply(&picked),
        Some(Ok(PaletteAdded::Added(_)))
    ));
    let windows = app.windows.saved();
    app.host.save_workspace(&folder, &windows).unwrap();
    let text = std::fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    assert!(text.contains(SMA), "{text}");
}

const PLAIN: StaticManifest = StaticManifest {
    id: "test.plain",
    version: "1.0.0",
    roles: &[Role::Compute],
    permissions: &[],
    name: None,
    icon: None,
};
const GRANTED: StaticManifest = StaticManifest {
    id: "test.granted",
    permissions: &[SUBSCRIBE],
    ..PLAIN
};
const NOT_GRANTED: StaticManifest = StaticManifest {
    id: "test.not-granted",
    ..GRANTED
};
const KEEPER: StaticManifest = StaticManifest {
    id: "test.keeper",
    permissions: &[StaticPermission::Storage],
    ..PLAIN
};
const CALLER: StaticManifest = StaticManifest {
    id: "test.caller",
    ..PLAIN
};
const COMMANDER: StaticManifest = StaticManifest {
    id: "test.commander",
    ..PLAIN
};
const MARK: StaticCommands = StaticCommands {
    commands: &[StaticCommand::new("mark", "Mark")],
    keybindings: &[],
    menu: &[],
};
const SUBSCRIBE: StaticPermission = StaticPermission::Bus {
    publish: &[],
    subscribe: &["symbol.1"],
};
const NEEDS: StaticServices = StaticServices {
    provides: &[],
    needs: &[StaticNeeded {
        name: "greeting",
        range: "^1",
    }],
};

/// The SMA's module under another manifest, `N` bytes long.
fn sma_as<const N: usize>(described: &StaticManifest) -> Vec<u8> {
    let bytes = described.encode::<N>().unwrap();
    with_section(&wasm("achart-plugin-sma"), manifest::SECTION, &bytes).unwrap()
}

#[test]
fn only_a_plugin_that_can_reach_nothing_outside_the_graph_is_previewed_unpicked() {
    let subscribed = [Permission::Bus {
        publish: vec![],
        subscribe: vec!["symbol.1".into()],
    }];
    let storage = [Permission::Storage];
    let mut app = App::new("palette-row-permissions");
    app.open_and_type("");
    let services = NEEDS.encode::<{ NEEDS.encoded_len() }>().unwrap();
    let caller = sma_as::<{ CALLER.encoded_len() }>(&CALLER);
    let caller = with_section(&caller, services::SECTION, &services).unwrap();
    let commander = sma_as::<{ COMMANDER.encoded_len() }>(&COMMANDER);
    let offered = MARK.encode::<{ MARK.encoded_len() }>().unwrap();
    let commander = with_section(&commander, commands::SECTION, &offered).unwrap();
    let cases: [(&str, Vec<u8>, &[Permission], bool); 5] = [
        (
            "a granted subscription",
            sma_as::<{ GRANTED.encoded_len() }>(&GRANTED),
            subscribed.as_slice(),
            true,
        ),
        (
            "one not granted",
            sma_as::<{ NOT_GRANTED.encoded_len() }>(&NOT_GRANTED),
            &[],
            false,
        ),
        (
            "storage",
            sma_as::<{ KEEPER.encoded_len() }>(&KEEPER),
            storage.as_slice(),
            false,
        ),
        ("a service it calls", caller, &[], false),
        ("a command", commander, &[], false),
    ];
    for (case, module, approved, previewed) in cases {
        let id = app.host.load_plugin(&module, approved).unwrap();
        let before = app.state();
        let outcome = app
            .apply(&preview_row(&id, Settings::new()))
            .unwrap()
            .unwrap();
        assert_eq!(
            matches!(outcome, PaletteAdded::Previewed(_)),
            previewed,
            "{case}: {outcome:?}"
        );
        if !previewed {
            assert_eq!(outcome, PaletteAdded::NotPreviewed, "{case}");
            assert!(!app.layer.is_previewing(), "{case}");
        }
        let _abandoned = app.apply(&PaletteEffect::AbandonPreview).unwrap().unwrap();
        assert_eq!(app.state(), before, "{case}");
    }
}

#[test]
fn a_row_the_chart_cannot_take_is_not_an_error() {
    let mut app = App::new("palette-row-refused");
    app.open_and_type("");
    let before = app.state();
    let revision = app.layer.content_revision(&app.host);
    let wrong = preview_row(SMA, Settings::new().with("period", "long"));
    assert_eq!(
        app.apply(&wrong).unwrap().unwrap(),
        PaletteAdded::NotPreviewed
    );
    assert!(!app.layer.is_previewing());
    assert_eq!(app.state(), before);
    assert_eq!(app.layer.content_revision(&app.host), revision);
}

#[test]
fn a_preview_whose_node_fails_goes_away() {
    let mut app = App::new("palette-row-fails");
    app.open_and_type("");
    let before = app.state();
    let row = preview_row(SMA, Settings::new());
    let Some(Ok(PaletteAdded::Previewed(added))) = app.apply(&row) else {
        panic!("a preview");
    };
    let failed = |node| {
        Err(DesktopError::Step(vec![RunError::Node {
            node,
            error: NodeError {
                message: "out of fuel".into(),
            },
        }]))
    };
    let source = app.host.graph().descriptions().map(|(id, _)| id).next();
    let source = source.expect("the chart's source");
    let after = |app: &mut App, stepped: Result<(), DesktopError>| {
        app.layer
            .after_step(&mut app.windows, &mut app.host, &stepped)
            .unwrap()
    };
    assert!(!after(&mut app, Ok(())), "all went well");
    assert!(!after(&mut app, failed(source)), "another node failed");
    assert!(app.layer.is_previewing());
    assert!(after(&mut app, failed(added.node)));
    assert!(!app.layer.is_previewing());
    assert_eq!(app.state(), before);
    assert!(!after(&mut app, failed(added.node)), "it is gone already");
}

#[test]
fn an_abandoned_preview_adds_one_small_group_to_the_journal() {
    let mut app = App::new("palette-row-journal");
    app.open_and_type("");
    app.host.graph_mut().step(Timestamp(1)).unwrap();
    drop(app.host.take_journal());
    let previewed = app.apply(&preview_row(SMA, Settings::new())).unwrap();
    assert!(
        matches!(previewed, Ok(PaletteAdded::Previewed(_))),
        "{previewed:?}"
    );
    let _abandoned = app.apply(&PaletteEffect::AbandonPreview).unwrap();
    app.host.graph_mut().step(Timestamp(2)).unwrap();
    let journal = app.host.take_journal();
    let [step] = journal.steps.as_slice() else {
        panic!("one step: {journal:?}");
    };
    let taken_back = step.edits.iter().find_map(|edit| {
        if let HostEdit::AbandonGroup { edits } = edit {
            Some(edits.len())
        } else {
            None
        }
    });
    // The groups, the node with its owner and wire, its line and the new pane, and one abandon
    // with the edits that take those back.
    assert_eq!(
        (step.edits.len(), taken_back),
        (11, Some(5)),
        "the journal keeps the abandoned group: {:#?}",
        step.edits
    );
}

#[test]
fn a_plugin_is_not_unloaded_from_under_a_preview() {
    let mut app = App::new("palette-row-unload");
    app.open_and_type("");
    let before = app.state();
    let row = preview_row(SMA, Settings::new());
    let _previewed = app.apply(&row).unwrap().unwrap();
    let previewed = app.state();
    assert!(matches!(
        app.host.unload_plugin(SMA),
        Err(UnloadError::Previewing)
    ));
    assert!(matches!(
        app.host.unload_plugin_keeping(SMA),
        Err(UnloadError::Previewing)
    ));
    assert_eq!(app.state(), previewed, "nothing changed");
    app.layer
        .before_outside_edit(&mut app.windows, &mut app.host)
        .unwrap();
    let _unloaded = app.host.unload_plugin(SMA).unwrap();
    assert_eq!(app.state(), before);
}

#[test]
fn a_new_graph_forgets_the_old_ones_preview() {
    let mut app = App::new("palette-row-new-graph");
    app.open_and_type("");
    let saved = app.host.graph().save();
    let row = preview_row(SMA, Settings::new());
    let _previewed = app.apply(&row).unwrap().unwrap();
    let previewed_at = app.host.graph().revision();
    let _loaded = app.host.run_loaded(&saved).unwrap();
    // The new graph counts from 0 and reaches the number the old one had with its preview.
    for edit in 0..1000 {
        if app.host.graph().revision() == previewed_at {
            break;
        }
        let symbol = format!("S{edit}");
        app.host
            .graph_mut()
            .set_chart_symbol(app.chart, symbol)
            .unwrap();
    }
    assert_eq!(app.host.graph().revision(), previewed_at);
    assert_eq!(
        app.layer.content_revision(&app.host),
        previewed_at,
        "these edits are the new graph's own"
    );
    let before = app.host.graph().save();
    let _abandoned = app.apply(&PaletteEffect::AbandonPreview).unwrap().unwrap();
    assert_eq!(
        app.host.graph().save(),
        before,
        "there is none to take back"
    );
    assert!(!app.layer.is_previewing());
}

#[test]
fn the_preview_shows_the_colour_the_add_uses() {
    let mut app = App::new("palette-row-colour");
    app.open_and_type("");
    let colour = |app: &App| {
        let line = app.host.graph().series_in_order().last().unwrap().1;
        let settings = Settings::decode(&line.settings).unwrap();
        settings.str("color").unwrap().to_owned()
    };
    let inputs = Settings::new().with("period", 7);
    let picked = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs: inputs.clone(),
        place: PanePlace::New,
    });
    for (expected, preview_ends_first) in [
        ("{color.line}", false),
        ("{color.series-2}", false),
        ("{color.series-3}", true),
    ] {
        let _previewed = app
            .apply(&preview_row(SMA, inputs.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(colour(&app), expected, "the preview");
        if preview_ends_first {
            app.layer
                .before_outside_edit(&mut app.windows, &mut app.host)
                .unwrap();
        }
        let _added = app.apply(&picked).unwrap().unwrap();
        assert_eq!(colour(&app), expected, "the add");
    }
}

#[test]
fn a_preview_with_other_series_settings_is_not_the_add() {
    let mut app = App::new("palette-row-series-settings");
    app.open_and_type("");
    let inputs = Settings::new().with("period", 7);
    let _previewed = app
        .apply(&preview_row(SMA, inputs.clone()))
        .unwrap()
        .unwrap();
    let picked = PaletteEffect::Activate(PaletteAction::AddPlugin {
        plugin: SMA.into(),
        inputs,
        place: PanePlace::New,
    });
    let dotted = PaletteAdd {
        series: LINE,
        series_settings: &Settings::new().with("line_style", "dotted"),
    };
    let Some(Ok(PaletteAdded::Added(added))) =
        app.layer
            .apply_add(&mut app.windows, &mut app.host, &picked, &dotted)
    else {
        panic!("an add");
    };
    let line = app.host.graph().series(added.series[0]).unwrap();
    let settings = Settings::decode(&line.settings).unwrap();
    assert_eq!(settings.str("line_style"), Ok("dotted"));
    assert_eq!(app.smas().len(), 1, "in place of the preview");
}
