use std::cell::Cell;
use std::rc::Rc;

use achart_abi::commands::CommandFlags;
use achart_abi::palette::{PanePlace, PlanStep, Scope};
use achart_chart::ChartView;
use achart_core::{AppEdit, Setting, Settings, Walked};
use achart_draw::input::{Key, KeyState, NamedKey};
use achart_host::{Command as AbiCommand, Commands};
use achart_palette::{CheckedPlan, PaletteEffect, StepRejection, check_plan};

use super::{PalettePlan, PlanError, PlanRan, PlanSources, StepError};
use crate::palette::preview::tests::{App, LINE, SMA, State};
use crate::{AddToChart, Host, PaletteAdd, PaneChoice, SavedDefaults, Windows};

/// The app edit the test's `mark` command makes, and the bytes that take it back.
const MARK: &[u8] = b"mark";
const UNMARK: &[u8] = b"unmark";

/// The app's commands: `mark` and `fail` may be steps, `window.close` may not.
fn plan_commands() -> Commands {
    let plannable = CommandFlags {
        undoable: true,
        plannable: true,
        ..CommandFlags::default()
    };
    Commands {
        commands: vec![
            AbiCommand::new("mark", "Mark").with_flags(plannable),
            AbiCommand::new("fail", "Fail").with_flags(plannable),
            AbiCommand::new("window.close", "Close window"),
        ],
        keybindings: Vec::new(),
        menu: Vec::new(),
    }
}

/// Runs the test app's commands: `mark` records an app edit, and `fail` fails. The press that
/// picked the plan never counts for either.
fn run_app_command(
    _: &mut Windows,
    host: &mut Host,
    command: &str,
    _: Option<&Settings>,
) -> Result<(), String> {
    assert!(!host.press_counts_at_once());
    match command {
        "mark" => {
            host.graph_mut().app_edit(AppEdit {
                apply: MARK.to_vec(),
                take_back: UNMARK.to_vec(),
            });
            Ok(())
        }
        _ => Err("it broke".to_owned()),
    }
}

fn add_sma(period: i64, place: PanePlace) -> PlanStep {
    PlanStep::Add {
        plugin: SMA.into(),
        inputs: Settings::new().with("period", Setting::Int(period)),
        place,
    }
}

fn command(id: &str) -> PlanStep {
    PlanStep::Command {
        command: id.into(),
        arguments: None,
    }
}

/// What the test compares before and after, with the label of the step to redo.
#[derive(Debug, PartialEq)]
struct Snapshot {
    state: State,
    redo: Option<String>,
}

impl App {
    /// Opens the palette on Ask over the app's window and closes it, as picking "Run N steps"
    /// does, so the layer knows which chart a plan goes to.
    fn opened_over_chart(test: &str) -> Self {
        let mut app = Self::new(test);
        let mut layer = core::mem::take(&mut app.layer);
        app.with_context(|context| {
            let opened = layer.open(app.key, Some(Scope::Ask), None, &context.rows);
            assert!(opened.is_empty());
        });
        let _closed = layer.close();
        app.layer = layer;
        app
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            state: self.state(),
            redo: self.host.graph().redo_label().map(str::to_owned),
        }
    }

    /// `steps` checked as the palette checks an Ask answer.
    fn check(&self, steps: &[PlanStep]) -> CheckedPlan {
        let sources = PlanSources::gather(&self.host, &plan_commands(), Some(self.chart));
        check_plan(steps, &sources.environment())
    }

    /// Runs `plan`'s steps as "Run N steps" does.
    fn run(&mut self, plan: &CheckedPlan) -> Result<PlanRan, PlanError> {
        let effect = PaletteEffect::RunPlan {
            steps: plan.steps.clone(),
            undo_title: plan.undo_title().unwrap_or_default(),
        };
        let app_commands = plan_commands();
        let mut run = run_app_command;
        let mut plan = PalettePlan {
            add: PaletteAdd { series: LINE },
            app: &app_commands,
            run_app_command: &mut run,
        };
        self.layer
            .apply_plan(&mut self.windows, &mut self.host, &effect, &mut plan)
            .unwrap()
    }

    /// Undoes the latest step and lays the windows out again, returning the app's own edits.
    fn undo_step(&mut self) -> Vec<Vec<u8>> {
        let Walked::Step { app_edits, .. } = self.host.undo().unwrap() else {
            panic!("nothing to undo");
        };
        self.windows
            .walked(&self.host, &app_edits, |_, _, _| ChartView::new())
    }

    /// Adds an SMA outside the plan and undoes it, so there is a step to redo.
    fn with_a_step_to_redo(&mut self) {
        let inputs = Settings::new().with("period", Setting::Int(3));
        let defaults = SavedDefaults::default();
        let add = AddToChart {
            plugin: SMA,
            inputs: &inputs,
            chart: self.chart,
            pane: PaneChoice::New,
            series: LINE,
            your_defaults: defaults.as_your_defaults(),
        };
        self.windows.add_to_chart(&mut self.host, &add).unwrap();
        drop(self.undo_step());
        assert!(self.host.graph().can_redo());
    }
}

#[test]
fn a_step_that_isnt_plannable_is_refused_with_its_reason() {
    let mut app = App::opened_over_chart("plan-refused");
    let fetcher = crate::host::tests::wasm("achart-test-plugin-fetcher");
    let manifest = achart_host::read_manifest(&fetcher).unwrap();
    app.host
        .load_plugin(&fetcher, &manifest.permissions)
        .unwrap();
    let network = PlanStep::Add {
        plugin: manifest.id.clone(),
        inputs: Settings::new(),
        place: PanePlace::Price,
    };
    let plan = app.check(&[command("window.close"), network]);
    let reasons: Vec<_> = plan
        .steps
        .iter()
        .map(achart_palette::CheckedStep::rejection_reason)
        .collect();
    assert_eq!(reasons, [Some("Not plannable"), Some("No secrets")]);
    let before = app.snapshot();
    let refused = app.run(&plan);
    assert!(
        matches!(refused, Err(PlanError::NothingToRun)),
        "{refused:?}"
    );
    assert_eq!(app.snapshot(), before, "nothing ran");
}

#[test]
fn a_step_refused_at_run_time_runs_nothing() {
    let mut app = App::opened_over_chart("plan-refused-later");
    app.run(&app.check(&[add_sma(5, PanePlace::Price)]))
        .unwrap();
    let (node, _) = app.smas()[0];
    let set = PlanStep::Set {
        node: u64::try_from(node.index()).unwrap(),
        field: "period".into(),
        value: Setting::Int(9),
    };
    let plan = app.check(&[add_sma(7, PanePlace::New), set]);
    assert_eq!(plan.runnable_count(), 2);
    // The node goes while the answer card is open.
    drop(app.undo_step());
    let before = app.snapshot();
    let refused = app.run(&plan);
    assert!(
        matches!(
            &refused,
            Err(PlanError::Refused {
                rejection: StepRejection::NodeNotOnChart,
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(app.snapshot(), before, "not even the Add ran");
}

#[test]
fn titles_come_from_the_host_and_label_the_undo_step() {
    let mut app = App::opened_over_chart("plan-titles");
    let plan = app.check(&[
        add_sma(5, PanePlace::New),
        command("mark"),
        command("say.click.here"),
    ]);
    let titles: Vec<_> = plan.steps.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Add SMA (Period 5, new pane)", "Mark", "Run a command"]
    );
    let ran = app.run(&plan).unwrap();
    assert_eq!(ran.label, "Add SMA (Period 5, new pane) + 1 more");
    assert_eq!(
        app.host.graph().undo_label(),
        Some("Add SMA (Period 5, new pane) + 1 more")
    );
}

#[test]
fn a_switched_off_step_doesnt_run() {
    let mut app = App::opened_over_chart("plan-switched-off");
    let mut plan = app.check(&[add_sma(5, PanePlace::Price), add_sma(7, PanePlace::Price)]);
    assert!(plan.toggle_step(1));
    let ran = app.run(&plan).unwrap();
    assert_eq!(ran.steps, ["Add SMA (Period 5, price pane)"]);
    let periods: Vec<_> = app.smas().into_iter().map(|(_, period)| period).collect();
    assert_eq!(periods, [5]);
}

#[test]
fn a_plan_is_one_undo_step() {
    let mut app = App::opened_over_chart("plan-one-step");
    let before = app.snapshot();
    let panes = app.panes();
    let plan = app.check(&[
        add_sma(5, PanePlace::New),
        command("mark"),
        add_sma(8, PanePlace::Price),
    ]);
    let ran = app.run(&plan).unwrap();
    assert_eq!(ran.steps.len(), 3);
    assert_eq!(app.smas().len(), 2);
    assert_eq!(app.panes(), panes + 1);
    let node = app.smas()[0].0;
    let set = PlanStep::Set {
        node: u64::try_from(node.index()).unwrap(),
        field: "period".into(),
        value: Setting::Int(9),
    };
    // A Set on a node the plan made is a second plan, and a second undo step.
    app.run(&app.check(&[set])).unwrap();
    assert_eq!(app.smas()[0].1, 9);
    drop(app.undo_step());
    assert_eq!(app.smas()[0].1, 5);
    let app_edits = app.undo_step();
    assert_eq!(
        app_edits,
        [UNMARK.to_vec()],
        "the app's own edit comes back"
    );
    assert_eq!(app.panes(), panes);
    let after = app.snapshot();
    assert_eq!(after.state.nodes, before.state.nodes);
    assert_eq!(after.state.layout, before.state.layout);
    assert_eq!(after.redo.as_deref(), Some(ran.label.as_str()));
}

#[test]
fn the_press_that_runs_a_plan_is_no_answer_to_its_steps() {
    let clock = Rc::new(Cell::new(0));
    let reads = Rc::clone(&clock);
    let mut app = App::opened_over_chart("plan-press");
    app.host = app.host.with_press_clock(Rc::new(move || reads.get()));
    let key = app.key;
    app.host.note_window_active(key, true);
    clock.set(1_000_000_000);
    let enter = achart_chart::testing::key(Key::Named(NamedKey::Enter), KeyState::Pressed);
    for (id, runs) in [("mark", true), ("fail", false)] {
        let plan = app.check(&[command(id)]);
        let effect = PaletteEffect::RunPlan {
            steps: plan.steps.clone(),
            undo_title: "A plan".into(),
        };
        let App {
            host,
            windows,
            layer,
            ..
        } = &mut app;
        host.with_input(key, &enter, |host| {
            assert!(host.press_counts_at_once());
            let app_commands = plan_commands();
            let mut plan = PalettePlan {
                add: PaletteAdd { series: LINE },
                app: &app_commands,
                // It asserts that the press doesn't count there.
                run_app_command: &mut run_app_command,
            };
            let ran = layer.apply_plan(windows, host, &effect, &mut plan);
            assert_eq!(ran.unwrap().is_ok(), runs, "{id}");
            assert!(host.press_counts_at_once(), "the input goes on");
        });
    }
}

#[test]
fn a_failing_middle_step_leaves_everything_as_before() {
    let mut app = App::opened_over_chart("plan-fails");
    app.with_a_step_to_redo();
    let before = app.snapshot();
    let plan = app.check(&[
        add_sma(5, PanePlace::New),
        command("mark"),
        command("fail"),
        add_sma(8, PanePlace::Price),
    ]);
    let failed = app.run(&plan);
    let Err(PlanError::Failed {
        step,
        cause: StepError::App(words),
        app_edits,
    }) = &failed
    else {
        panic!("{failed:?}");
    };
    assert_eq!(step, "Fail");
    assert_eq!(words, "it broke");
    assert_eq!(app_edits, &[UNMARK.to_vec()], "the app takes its edit back");
    assert_eq!(app.snapshot(), before, "graph, layout and redo as before");
    assert_eq!(
        failed.unwrap_err().to_string(),
        "\"Fail\" failed: it broke. Nothing changed."
    );
}

#[test]
fn a_plan_needs_a_chart_and_a_step_to_run() {
    let mut app = App::new("plan-no-chart");
    let plan = app.check(&[add_sma(5, PanePlace::Price)]);
    assert!(matches!(app.run(&plan), Err(PlanError::NoChart)));
    let mut app = App::opened_over_chart("plan-nothing");
    let mut plan = app.check(&[add_sma(5, PanePlace::Price)]);
    assert!(plan.toggle_step(0));
    assert!(matches!(app.run(&plan), Err(PlanError::NothingToRun)));
}

#[test]
fn each_error_says_what_failed() {
    let refused = PlanError::Refused {
        step: "Add Fetch".into(),
        rejection: StepRejection::NoNetwork,
    };
    let partway = PlanError::Partway {
        step: "Fail".into(),
        cause: StepError::App("it broke".into()),
        abandon: Box::new(achart_core::AbandonError::Untracked),
        made: vec!["Mark".into()],
    };
    let cases = [
        (PlanError::NothingToRun, "No steps to run"),
        (PlanError::NoChart, "No chart"),
        (refused, "\"Add Fetch\" can't run: No network"),
        (
            partway,
            "Plan stopped partway at \"Fail\": it broke. Still applied: Mark.",
        ),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn a_plan_shows_what_it_adds_with_and_the_apps_commands() {
    let app_commands = plan_commands();
    let mut run = run_app_command;
    let plan = PalettePlan {
        add: PaletteAdd { series: LINE },
        app: &app_commands,
        run_app_command: &mut run,
    };
    let shown = format!("{plan:?}");
    assert!(
        shown.starts_with("PalettePlan { add: PaletteAdd {"),
        "{shown}"
    );
    assert!(shown.contains("\"mark\""), "{shown}");
    assert!(shown.ends_with(", .. }"), "{shown}");
}

mod plugin_toggle;
