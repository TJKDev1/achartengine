//! A plan step that runs a plugin's toggle (#512).

use achart_abi::commands::Availability;
use achart_abi::palette::{PanePlace, PlanStep};
use achart_core::{Settings, Timestamp};
use achart_host::{Commands, InvokedBy, read_manifest};

use super::{App, PlanError, StepError, command};
use crate::PaletteSources;
use crate::host::tests::wasm;
use crate::keymap::{KeyOverrides, Keymap, Platform};

const SWITCH: &str = "test.switch";

fn toggle(command: &str) -> PlanStep {
    PlanStep::PluginCommand {
        plugin: SWITCH.into(),
        command: command.into(),
        arguments: None,
    }
}

fn add_switch() -> PlanStep {
    PlanStep::Add {
        plugin: SWITCH.into(),
        inputs: Settings::new(),
        place: PanePlace::Price,
    }
}

impl App {
    /// The test app over its chart, with the switch plugin loaded.
    fn with_switch(test: &str) -> Self {
        let mut app = Self::opened_over_chart(test);
        let switch = wasm("achart-test-plugin-switch");
        let manifest = read_manifest(&switch).unwrap();
        app.host
            .load_plugin(&switch, &manifest.permissions)
            .unwrap();
        app
    }

    /// The test app with a switch on its chart, added by a plan of its own.
    fn with_switch_on_chart(test: &str) -> Self {
        let mut app = Self::with_switch(test);
        app.run(&app.check(&[add_switch()])).unwrap();
        app.settle();
        app
    }

    /// Delivers the bus and steps twice, so an invocation queued now reaches its node and the
    /// node reports the toggle's state.
    fn settle(&mut self) {
        self.host.deliver();
        // The graph allows a step at the time of the one before, so no clock is needed.
        for _ in 0..2 {
            self.host.step(Timestamp(1)).unwrap();
        }
    }

    /// Whether the switch's `labels` toggle is on, as the plugin last reported.
    fn labels(&self) -> Option<bool> {
        self.host.bus().command_state(SWITCH, "labels")
    }
}

#[test]
fn a_plugins_toggle_runs_as_a_step_and_undo_runs_it_again() {
    let mut app = App::with_switch_on_chart("plan-toggle");
    assert_eq!(app.labels(), Some(false), "the switch starts off");
    let plan = app.check(&[toggle("labels")]);
    assert_eq!(
        plan.steps[0].title, "test.switch: Labels",
        "from its sections"
    );
    let ran = app.run(&plan).unwrap();
    assert_eq!(ran.steps, ["test.switch: Labels"]);
    app.settle();
    assert_eq!(app.labels(), Some(true), "the step ran the toggle");

    let walked = app.host.undo().unwrap();
    assert!(
        matches!(&walked, achart_core::Walked::Step { app_edits, .. } if app_edits.is_empty()),
        "the toggle's app edit doesn't reach the app: {walked:?}"
    );
    app.settle();
    assert_eq!(app.labels(), Some(false), "undo ran the toggle again");
    drop(app.host.redo().unwrap());
    app.settle();
    assert_eq!(app.labels(), Some(true), "redo ran it once more");
}

#[test]
fn a_toggle_follows_the_add_that_puts_its_node_on_the_chart() {
    let mut app = App::with_switch("plan-toggle-after-add");
    let plan = app.check(&[add_switch(), toggle("labels")]);
    assert_eq!(plan.runnable_count(), 2, "{plan:?}");
    app.run(&plan).unwrap();
    app.settle();
    assert_eq!(app.labels(), Some(true), "the new node took the toggle");
}

#[test]
fn a_toggle_the_plugin_doesnt_mark_plannable_is_refused() {
    let mut app = App::with_switch_on_chart("plan-toggle-refused");
    let plan = app.check(&[toggle("flip")]);
    assert_eq!(plan.steps[0].rejection_reason(), Some("Not plannable"));
    let no_node = App::with_switch("plan-toggle-no-node").check(&[toggle("labels")]);
    assert_eq!(no_node.steps[0].rejection_reason(), Some("Not on chart"));
    assert!(matches!(app.run(&plan), Err(PlanError::NothingToRun)));
}

#[test]
fn a_failing_step_after_a_toggle_takes_the_toggle_back() {
    let mut app = App::with_switch_on_chart("plan-toggle-fails");
    let before = app.snapshot();
    let failed = app.run(&app.check(&[toggle("labels"), command("fail")]));
    let Err(PlanError::Failed {
        cause: StepError::App(_),
        app_edits,
        ..
    }) = &failed
    else {
        panic!("{failed:?}");
    };
    assert!(app_edits.is_empty(), "the toggle's edit stays the host's");
    assert_eq!(app.snapshot(), before, "graph and redo as before");
    app.settle();
    assert_eq!(app.labels(), Some(false), "ran twice, so off as before");
}

#[test]
fn a_step_runs_the_toggle_as_the_user_and_a_take_back_as_the_app() {
    let mut app = App::with_switch("plan-toggle-by");
    app.run(&app.check(&[add_switch(), toggle("labels")]))
        .unwrap();
    // Undo removes the node before the plan's invocation is delivered, so it reaches no node,
    // and the take-back skips the node that's gone.
    drop(app.host.undo().unwrap());
    app.host.deliver();
    let by: Vec<InvokedBy> = app.host.take_unreached().iter().map(|u| u.by).collect();
    assert_eq!(by, [InvokedBy::User], "the plan's invocation is the user's");

    let mut app = App::with_switch_on_chart("plan-toggle-by-undo");
    app.run(&app.check(&[toggle("labels")])).unwrap();
    app.settle();
    drop(app.host.take_unreached());
    drop(app.host.undo().unwrap());
    // Undoing the Add too removes the node before the take-back is delivered.
    drop(app.host.undo().unwrap());
    app.host.deliver();
    let by: Vec<InvokedBy> = app.host.take_unreached().iter().map(|u| u.by).collect();
    assert_eq!(by, [InvokedBy::App], "the take-back is the app's");
}

#[test]
fn switching_off_the_add_a_toggle_needs_switches_off_the_toggle() {
    let mut app = App::with_switch("plan-toggle-switched-off");
    let mut plan = app.check(&[
        add_switch(),
        toggle("labels"),
        super::add_sma(5, PanePlace::Price),
    ]);
    assert!(plan.toggle_step(0));
    let ran = app.run(&plan).unwrap();
    assert_eq!(
        ran.steps,
        ["Add achart.sma (Period 5, price pane)"],
        "the rest of the plan runs"
    );
}

/// What the shell and the palette show of the switch's `clear`: its availability in Installed,
/// and whether the palette lists it.
fn clear_shown(app: &App) -> (Option<Availability>, bool) {
    let app_commands = Commands::default();
    let keymap = Keymap::new(
        &app_commands,
        &app.host.bus().commands(),
        &KeyOverrides::default(),
    );
    let installed = app.host.installed(&app_commands, &keymap, &[]);
    let availability = installed
        .commands
        .iter()
        .find(|command| command.plugin.as_deref() == Some(SWITCH) && command.id == "clear")
        .map(|command| command.availability);
    let sources = PaletteSources::commands(&app.host, &app_commands, &keymap, Platform::Windows);
    let listed = sources
        .plugin_commands
        .iter()
        .any(|command| command.plugin_id == SWITCH && command.command.id == "clear");
    (availability, listed)
}

#[test]
fn installed_and_the_palette_follow_what_the_plugin_reports_of_a_command() {
    let mut app = App::with_switch_on_chart("plan-availability");
    assert_eq!(
        clear_shown(&app),
        (Some(Availability::Disabled), false),
        "Installed greys it and the palette leaves it out"
    );
    app.run(&app.check(&[toggle("labels")])).unwrap();
    app.settle();
    assert_eq!(
        clear_shown(&app),
        (Some(Availability::Enabled), true),
        "once there's something to clear, both offer it"
    );
}
