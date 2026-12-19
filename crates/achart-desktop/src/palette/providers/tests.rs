use std::path::Path;

use achart_abi::palette::Scope;
use achart_abi::settings_schema::ToSchema as _;
use achart_core::Timestamp;
use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, TextEvent};
use achart_draw::theme::{Mode, Theme};
use achart_palette::{
    ASK_BUDGET_NANOS, AskSharing, ChartSnapshot, DrawContext, History, NoIntents, Palette,
    PaletteAction, PaletteEffect, PaletteLevel, ProviderStatus, QueryContext, RowKind,
    SEARCH_BUDGET_NANOS, Sources, build_rows,
};

use achart_abi::palette::Problem;

use super::{
    MAX_CACHED_ANSWERS, PALETTE_PROVIDERS, PaletteProviders, ProvidersContext,
    SEARCH_AS_YOU_TYPE_SETTING, SEARCH_DEBOUNCE_NANOS, licence_of, search_status,
};
use crate::host::tests::{cached_host, wasm};
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::trust::tests::Halves;
use crate::{Host, PlanSources, Preferences};

const PALETTE: &str = "test.palette";

/// What a test drives: a host with the palette test plugin loaded with no grants, and the
/// preferences beside its stores.
struct Fixture {
    host: Host,
    preferences: Preferences,
    providers: PaletteProviders,
}

impl Fixture {
    fn new(folder: &Path) -> Self {
        let mut host = cached_host(
            1,
            FileStorage::new(folder, 10_000),
            FileStorage::new(folder.with_extension("catalogs"), 10_000),
        );
        host.load_plugin(&wasm("achart-test-plugin-palette"), &[])
            .unwrap();
        Self {
            host,
            preferences: Preferences::empty(folder.join("preferences.toml")),
            providers: PaletteProviders::new(),
        }
    }

    /// Opens the providers, with the test plugin's defaults in `mode`.
    fn open(&mut self, mode: &str) {
        let schema = self
            .host
            .settings_schemas()
            .find(|(id, _)| *id == PALETTE)
            .map(|(_, schema)| schema.clone())
            .unwrap();
        self.preferences
            .set_plugin(PALETTE, &schema, schema.defaults().with("mode", mode))
            .unwrap();
        assert!(
            self.providers
                .open(&mut self.host, &self.preferences)
                .is_empty()
        );
    }

    fn apply(&mut self, effect: &PaletteEffect, chart: Option<&ChartSnapshot>, now: i64) -> bool {
        let context = ProvidersContext {
            host: &mut self.host,
            preferences: &mut self.preferences,
            chart,
            now: Timestamp(now),
        };
        self.providers.apply(effect, context).unwrap()
    }

    /// Types `query` outside a scope at `now`.
    fn type_query(&mut self, query: &str, now: i64) {
        let changed = PaletteEffect::QueryChanged {
            scope: None,
            query: query.into(),
        };
        assert!(self.apply(&changed, None, now));
    }

    fn tick(&mut self, palette: &mut Palette, now: i64) {
        let _tick = self
            .providers
            .tick(&mut self.host, palette, &no_plans(), Timestamp(now));
    }

    fn status(&mut self) -> ProviderStatus {
        self.providers.search_providers_mut()[0].status.clone()
    }

    fn search_as_you_type_saved(&self) -> String {
        self.preferences
            .app(&PALETTE_PROVIDERS.to_schema())
            .str(SEARCH_AS_YOU_TYPE_SETTING)
            .unwrap()
            .to_owned()
    }

    /// The rows the palette builds for `query` outside a scope, with `sent_to`.
    fn rows(&self, query: &str) -> achart_palette::BuiltRows {
        let history = History::new();
        let sources = self.providers.sources(Sources::default());
        build_rows(None, query, &query_context(&sources, &history))
    }
}

/// No commands, plugins or nodes for an Ask answer's plan to use.
fn no_plans() -> PlanSources {
    PlanSources::default()
}

fn query_context<'a>(sources: &'a Sources<'a>, history: &'a History) -> QueryContext<'a> {
    QueryContext {
        sources,
        intents: &NoIntents,
        history,
        now: Timestamp(0),
    }
}

/// A palette in the Ask scope, which asked `question` of the test plugin.
fn asked(fixture: &Fixture, question: &str) -> (Palette, PaletteEffect) {
    let theme = Theme::new(Mode::Dark);
    let draw = DrawContext {
        theme: &theme,
        measure: &Halves,
    };
    let history = History::new();
    let sources = fixture.providers.sources(Sources::default());
    let context = query_context(&sources, &history);
    let mut palette = Palette::new();
    palette.open(Some(Scope::Ask), &context);
    let _typed = palette.text(&TextEvent::Commit(question.into()), &context, &draw);
    let enter = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Enter),
        unmodified: Key::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    });
    let response = palette.input(&enter, &context, &draw);
    let submit = response
        .effects
        .into_iter()
        .find(|effect| matches!(effect, PaletteEffect::SubmitAsk { .. }))
        .expect("Enter in the Ask scope asks");
    (palette, submit)
}

fn ask_card(palette: &Palette) -> (bool, Option<String>, Option<String>) {
    let PaletteLevel::Ask(session) = palette.level() else {
        panic!("the Ask card");
    };
    (
        session.loading,
        session.answer_text.clone(),
        session.problem.clone(),
    )
}

#[test]
fn instances_start_when_the_palette_opens_and_stop_when_it_closes() {
    let folder = empty_folder("providers-open");
    let mut fixture = Fixture::new(&folder);
    assert_eq!(fixture.host.running_palette_providers().count(), 0);
    fixture.open("local");
    assert_eq!(
        fixture.host.running_palette_providers().collect::<Vec<_>>(),
        [PALETTE]
    );
    assert_eq!(fixture.providers.search_providers_mut().len(), 1);
    let ask = fixture.providers.ask_providers_mut();
    assert_eq!(ask.len(), 1);
    assert_eq!(
        ask[0].sharing,
        AskSharing::Chart,
        "Ask shares the chart by default"
    );
    assert!(fixture.apply(&PaletteEffect::Close, None, 0));
    assert_eq!(fixture.host.running_palette_providers().count(), 0);
    assert!(fixture.providers.search_providers_mut().is_empty());
    assert!(
        !fixture.apply(&PaletteEffect::AbandonPreview, None, 0),
        "other effects are the app's"
    );
}

#[test]
fn a_provider_with_network_gets_no_text_until_the_user_says() {
    let folder = empty_folder("providers-consent");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let mut palette = Palette::new();
    fixture.type_query("jump", 0);
    for now in [SEARCH_DEBOUNCE_NANOS, SEARCH_DEBOUNCE_NANOS * 2] {
        fixture.tick(&mut palette, now);
    }
    assert_eq!(fixture.status(), ProviderStatus::Idle, "nothing was sent");
    let search_row = fixture
        .rows("jump")
        .rows
        .into_iter()
        .find(|row| row.kind == RowKind::ProviderSearch)
        .expect("a Search <name> row");
    assert!(fixture.rows("jump").sent_to.is_empty(), "no Sent to marker");
    assert!(fixture.apply(&PaletteEffect::Activate(search_row.action), None, 1_000));
    assert_eq!(
        fixture.status(),
        ProviderStatus::Loading,
        "picking the row sends it once"
    );
    fixture.tick(&mut palette, 1_001);
    assert!(matches!(fixture.status(), ProviderStatus::Ready(rows) if !rows.is_empty()));

    fixture.type_query("jum", 2_000);
    fixture.tick(&mut palette, 2_000 + SEARCH_DEBOUNCE_NANOS);
    assert_eq!(fixture.status(), ProviderStatus::Idle, "once is once");
    fixture.type_query("jump", 3_000);
    assert!(
        matches!(fixture.status(), ProviderStatus::Ready(_)),
        "an answered query shows its rows again until the palette closes"
    );
}

#[test]
fn search_as_you_type_sends_once_the_query_settles_and_its_marker_turns_it_off() {
    let folder = empty_folder("providers-as-you-type");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    fixture
        .providers
        .set_search_as_you_type(&mut fixture.preferences, PALETTE, true)
        .unwrap();
    assert_eq!(fixture.search_as_you_type_saved(), PALETTE, "saved");
    let mut palette = Palette::new();
    fixture.type_query("jump", 0);
    let marker = fixture.rows("jump").sent_to;
    assert_eq!(marker.len(), 1, "the Sent to marker shows");
    assert_eq!(marker[0].0, PALETTE);
    fixture.tick(&mut palette, SEARCH_DEBOUNCE_NANOS - 1);
    assert_eq!(
        fixture.status(),
        ProviderStatus::Idle,
        "not before it settles"
    );
    fixture.tick(&mut palette, SEARCH_DEBOUNCE_NANOS);
    assert!(matches!(fixture.status(), ProviderStatus::Ready(_)));
    fixture
        .providers
        .set_search_as_you_type(&mut fixture.preferences, PALETTE, true)
        .unwrap();
    assert!(
        matches!(fixture.status(), ProviderStatus::Ready(_)),
        "turning it on again keeps the rows"
    );

    let off = PaletteEffect::DisableSearchAsYouType {
        plugin: PALETTE.into(),
    };
    assert!(fixture.apply(&off, None, 1_000));
    assert_eq!(
        fixture.search_as_you_type_saved(),
        "",
        "turned off and saved"
    );
    assert!(fixture.rows("jump").sent_to.is_empty(), "the marker goes");
    assert_eq!(
        fixture.status(),
        ProviderStatus::Idle,
        "and the rows it sent for go"
    );
    fixture.type_query("reset", 2_000);
    fixture.tick(&mut palette, 2_000 + SEARCH_DEBOUNCE_NANOS);
    assert_eq!(
        fixture.status(),
        ProviderStatus::Idle,
        "nothing more was sent"
    );

    fixture.providers.close(&mut fixture.host);
    fixture.open("local");
    assert!(
        !fixture.providers.search_providers_mut()[0].search_as_you_type,
        "the next open reads the saved choice"
    );
}

#[test]
fn a_search_past_its_budget_shows_no_rows_and_its_late_answer_is_dropped() {
    let folder = empty_folder("providers-search-budget");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let once = PaletteEffect::Activate(PaletteAction::SearchProviderOnce {
        plugin: PALETTE.into(),
        query: "jump".into(),
        scope: None,
    });
    assert!(fixture.apply(&once, None, 0));
    // The instance isn't stepped, so no answer comes before the budget runs out.
    assert!(
        !fixture
            .providers
            .take_search_answers(&fixture.host, Timestamp(SEARCH_BUDGET_NANOS))
    );
    assert_eq!(
        fixture.status(),
        ProviderStatus::Loading,
        "within the budget"
    );
    assert!(
        fixture
            .providers
            .take_search_answers(&fixture.host, Timestamp(SEARCH_BUDGET_NANOS + 1))
    );
    assert_eq!(fixture.status(), ProviderStatus::Idle, "past it, no rows");
    let mut palette = Palette::new();
    fixture.tick(&mut palette, SEARCH_BUDGET_NANOS + 2);
    assert_eq!(
        fixture.status(),
        ProviderStatus::Idle,
        "the late answer is dropped"
    );

    assert!(fixture.apply(&once, None, 10 * SEARCH_BUDGET_NANOS));
    fixture.tick(&mut palette, 11 * SEARCH_BUDGET_NANOS + 1);
    assert_eq!(
        fixture.status(),
        ProviderStatus::Idle,
        "an answer that only a late tick takes is dropped too"
    );
}

#[test]
fn an_ask_past_its_budget_says_there_is_no_answer() {
    let folder = empty_folder("providers-ask-budget");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let (mut palette, submit) = asked(&fixture, "why");
    assert!(fixture.apply(&submit, None, 0));
    assert_eq!(fixture.providers.asking(), Some(PALETTE));
    assert!(!fixture.providers.take_ask_answer(
        &mut palette,
        &no_plans(),
        Timestamp(ASK_BUDGET_NANOS)
    ));
    assert!(ask_card(&palette).0, "within the budget, still waiting");
    assert!(fixture.providers.take_ask_answer(
        &mut palette,
        &no_plans(),
        Timestamp(ASK_BUDGET_NANOS + 1)
    ));
    let (loading, answer, problem) = ask_card(&palette);
    assert!(!loading && answer.is_none());
    assert!(problem.is_some(), "the card says there's no answer");
    assert_eq!(fixture.providers.asking(), None);
}

#[test]
fn the_ask_row_says_what_goes_where() {
    let folder = empty_folder("providers-ask-line");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let ask_row = fixture
        .rows("why")
        .rows
        .into_iter()
        .find(|row| row.kind == RowKind::Ask)
        .expect("an Ask row");
    let name = fixture.providers.ask_providers_mut()[0].name.clone();
    assert_eq!(
        ask_row.hint,
        format!("Question → {name} · online"),
        "the Ask row says what goes where, here with no chart open"
    );
}

#[test]
fn ask_sends_what_the_user_shares() {
    let folder = empty_folder("providers-ask-sharing");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let chart = ChartSnapshot {
        symbol: "BTCUSD".into(),
        timeframe: "1h".into(),
        visible: None,
        nodes: Vec::new(),
        rows: None,
    };
    let answer = |fixture: &mut Fixture| {
        let (mut palette, submit) = asked(fixture, "why");
        assert!(fixture.apply(&submit, Some(&chart), 0));
        fixture.tick(&mut palette, 1);
        ask_card(&palette).1.expect("an answer")
    };
    assert!(
        answer(&mut fixture).contains("symbol=BTCUSD"),
        "the chart by default"
    );
    fixture
        .providers
        .set_ask_sharing(&mut fixture.preferences, PALETTE, AskSharing::QuestionOnly)
        .unwrap();
    assert!(
        answer(&mut fixture).contains("context=none"),
        "the question only"
    );
    fixture.providers.close(&mut fixture.host);
    fixture.open("local");
    assert_eq!(
        fixture.providers.ask_providers_mut()[0].sharing,
        AskSharing::QuestionOnly,
        "saved"
    );
    fixture
        .providers
        .set_ask_sharing(
            &mut fixture.preferences,
            PALETTE,
            AskSharing::ChartAndPrices,
        )
        .unwrap();
    fixture.providers.close(&mut fixture.host);
    fixture.open("local");
    assert_eq!(
        fixture.providers.ask_providers_mut()[0].sharing,
        AskSharing::ChartAndPrices,
        "and the other way"
    );
}

#[test]
fn a_denied_search_offers_review_only_after_the_host_refused_a_call() {
    let folder = empty_folder("providers-denied");
    let mut fixture = Fixture::new(&folder);
    let mut palette = Palette::new();
    let trust_row = |fixture: &mut Fixture, palette: &mut Palette, query: &str| {
        let once = PaletteEffect::Activate(PaletteAction::SearchProviderOnce {
            plugin: PALETTE.into(),
            query: query.into(),
            scope: None,
        });
        assert!(fixture.apply(&once, None, 0));
        fixture.tick(palette, 1);
        fixture
            .rows(query)
            .rows
            .into_iter()
            .find(|row| row.kind == RowKind::Trust)
            .expect("a trust row")
            .action
    };
    fixture.open("local");
    assert_eq!(
        trust_row(&mut fixture, &mut palette, "denied"),
        PaletteAction::NoOp,
        "a Denied the plugin claimed offers no review"
    );
    fixture.providers.close(&mut fixture.host);
    fixture.open("online");
    assert_eq!(
        trust_row(&mut fixture, &mut palette, "btc"),
        PaletteAction::ReviewPlugin {
            plugin: PALETTE.into()
        },
        "a call the host refused does"
    );
    assert!(
        fixture.providers.search_providers_mut()[0]
            .refused
            .as_deref()
            .is_some_and(|refused| refused.contains("server")),
        "and names what it refused"
    );
}

#[test]
fn retry_starts_a_trapped_instance_again() {
    let folder = empty_folder("providers-retry");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let mut palette = Palette::new();
    let once = PaletteEffect::Activate(PaletteAction::SearchProviderOnce {
        plugin: PALETTE.into(),
        query: "trap".into(),
        scope: None,
    });
    assert!(fixture.apply(&once, None, 0));
    fixture.tick(&mut palette, 1);
    assert!(matches!(fixture.status(), ProviderStatus::Problem { .. }));
    assert_eq!(fixture.host.running_palette_providers().count(), 0);
    fixture.type_query("jump", 2);
    let retry = PaletteEffect::Activate(PaletteAction::RetryProvider {
        plugin: PALETTE.into(),
    });
    assert!(fixture.apply(&retry, None, 3));
    assert_eq!(fixture.host.running_palette_providers().count(), 1);
    fixture.tick(&mut palette, 4);
    assert!(matches!(fixture.status(), ProviderStatus::Ready(_)));
}

#[test]
fn retry_says_so_when_the_instance_does_not_start_again() {
    let folder = empty_folder("providers-retry-fails");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    fixture.host.unload_plugin(PALETTE).unwrap();
    fixture.type_query("jump", 0);
    let retry = PaletteEffect::Activate(PaletteAction::RetryProvider {
        plugin: PALETTE.into(),
    });
    assert!(fixture.apply(&retry, None, 1));
    assert!(
        matches!(
            fixture.status(),
            ProviderStatus::Problem {
                problem: Problem::Failed,
                ..
            }
        ),
        "the row shows the failure rather than staying as it was"
    );
}

#[test]
fn the_kept_answers_are_forgotten_once_they_reach_the_cap() {
    let folder = empty_folder("providers-cache");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let ready = || ProviderStatus::Ready(Vec::new());
    for query in 0..MAX_CACHED_ANSWERS {
        let key = (PALETTE.to_owned(), None, query.to_string());
        fixture
            .providers
            .answered(&fixture.host, PALETTE, key, ready());
    }
    assert_eq!(fixture.providers.cache.len(), MAX_CACHED_ANSWERS);
    let key = (PALETTE.to_owned(), None, "one more".to_owned());
    fixture
        .providers
        .answered(&fixture.host, PALETTE, key, ready());
    assert_eq!(fixture.providers.cache.len(), 1, "the cap holds");
}

#[test]
fn an_ask_answer_that_only_a_late_tick_takes_is_dropped() {
    let folder = empty_folder("providers-ask-late");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    let (mut palette, submit) = asked(&fixture, "why");
    assert!(fixture.apply(&submit, None, 0));
    fixture.tick(&mut palette, ASK_BUDGET_NANOS + 1);
    let (loading, answer, problem) = ask_card(&palette);
    assert!(!loading && answer.is_none() && problem.is_some());
}

#[test]
fn each_tick_reports_what_changed() {
    let folder = empty_folder("providers-tick");
    let mut fixture = Fixture::new(&folder);
    fixture.open("local");
    fixture
        .providers
        .set_search_as_you_type(&mut fixture.preferences, PALETTE, true)
        .unwrap();
    let mut palette = Palette::new();
    let tick = |fixture: &mut Fixture, palette: &mut Palette, now: i64| {
        fixture
            .providers
            .tick(&mut fixture.host, palette, &no_plans(), Timestamp(now))
    };

    // Only the debounced send changes a status: the bus is full, so the provider shows it
    // as busy and nothing waits for an answer.
    fixture.type_query("jump", 0);
    let mut held = Vec::new();
    while let Ok(reply) = fixture.host.bus().call_palette(
        PALETTE,
        achart_host::palette::SEARCH_SERVICE,
        Vec::new(),
        achart_core::Licence::default(),
    ) {
        held.push(reply);
    }
    let sent = tick(&mut fixture, &mut palette, SEARCH_DEBOUNCE_NANOS);
    assert!(sent.refresh && !sent.redraw, "the send alone, got {sent:?}");
    assert!(matches!(fixture.status(), ProviderStatus::Problem { .. }));
    drop(held);
    let _drained = fixture
        .host
        .step_palette_providers(Timestamp(SEARCH_DEBOUNCE_NANOS + 1));

    // Only an answer arriving changes a status.
    let once = PaletteEffect::Activate(PaletteAction::SearchProviderOnce {
        plugin: PALETTE.into(),
        query: "jump".into(),
        scope: None,
    });
    assert!(fixture.apply(&once, None, SEARCH_DEBOUNCE_NANOS + 2));
    let answered = tick(&mut fixture, &mut palette, SEARCH_DEBOUNCE_NANOS + 3);
    assert!(
        answered.refresh && !answered.redraw,
        "the answer alone, got {answered:?}"
    );

    // Only an Ask answer changes the card.
    let (mut asking, submit) = asked(&fixture, "why");
    assert!(fixture.apply(&submit, None, SEARCH_DEBOUNCE_NANOS + 4));
    let card = tick(&mut fixture, &mut asking, SEARCH_DEBOUNCE_NANOS + 5);
    assert!(
        card.redraw && !card.refresh,
        "the Ask answer alone, got {card:?}"
    );
}

#[test]
fn a_question_carries_the_licence_of_the_rows_it_holds() {
    use achart_abi::palette::{AskRequest, ChartContext};
    use achart_core::{Column, ColumnMeta, ColumnValues, Dataset, Licence, LicenceRule};

    let licence = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    let column = Column::new("close", ColumnValues::F64(vec![1.0])).with_meta(ColumnMeta {
        licence,
        ..ColumnMeta::default()
    });
    let rows = Dataset::new(vec![column], None).unwrap();
    let request = |rows: Option<Dataset>| AskRequest {
        question: "why".into(),
        context: Some(ChartContext {
            symbol: "BTCUSD".into(),
            timeframe: "1h".into(),
            visible: None,
            nodes: Vec::new(),
            rows,
        }),
        thread: 1,
    };
    assert_eq!(licence_of(&request(Some(rows))), licence);
    assert_eq!(
        licence_of(&request(None)),
        Licence::default(),
        "no rows, no restriction"
    );
}

#[test]
fn an_answer_with_more_rows_than_asked_for_is_a_failure() {
    use achart_abi::palette::{Row, RowAction, SearchAnswer, SearchRequest};

    let row = |id: &str| Row {
        id: id.into(),
        title: "BTC".into(),
        hint: String::new(),
        action: RowAction::Symbol("BTCUSD".into()),
    };
    let answer = SearchAnswer::Rows(vec![row("a"), row("b")])
        .encode()
        .unwrap();
    let request = |limit| SearchRequest {
        query: "btc".into(),
        scope: None,
        limit,
    };
    assert!(matches!(
        search_status(&answer, &request(2)),
        ProviderStatus::Ready(rows) if rows.len() == 2
    ));
    assert!(matches!(
        search_status(&answer, &request(1)),
        ProviderStatus::Problem {
            problem: Problem::Failed,
            ..
        }
    ));
}
