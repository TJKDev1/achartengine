use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::commands::CommandFlags;
use achart_abi::manifest::{Orders, Permission};
use achart_abi::palette::{MAX_PLAN_STEPS, PanePlace, PlanStep};
use achart_core::{Setting, Settings};

use super::*;
use crate::test_support::{
    all_kinds_schema, command_with, indicator_schema, manifest_with, note_schema,
};

fn sample_commands() -> Vec<Command> {
    let plannable = CommandFlags {
        undoable: true,
        plannable: true,
        sensitive: false,
        toggle: false,
    };
    let undo_only = CommandFlags {
        undoable: true,
        plannable: false,
        sensitive: false,
        toggle: false,
    };
    let sens = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    vec![
        command_with("view.reset", "Reset View", plannable),
        command_with("chart.set_tf", "Set Timeframe", plannable)
            .with_parameters(all_kinds_schema()),
        command_with("window.close", "Close Window", undo_only),
        command_with("broker.flatten", "Flatten All", sens),
    ]
}

fn sample_plugins() -> Vec<PlanPlugin> {
    let cases = [
        ("achart.rsi", "RSI", vec![Permission::Storage]),
        (
            "broker.exec",
            "Broker",
            vec![Permission::Orders(Orders::Live)],
        ),
        (
            "secret.sync",
            "Sync",
            vec![Permission::Secrets(vec![String::from("key")])],
        ),
        (
            "net.feed",
            "Feed",
            vec![Permission::Net(vec![String::from("api.example")])],
        ),
        ("clip.helper", "Clip", vec![Permission::Clipboard]),
    ];
    cases
        .into_iter()
        .map(|(id, name, perms)| PlanPlugin {
            id: String::from(id),
            name: String::from(name),
            manifest: manifest_with(id, perms),
            schema: indicator_schema(),
            commands: plugin_commands(),
        })
        .collect()
}

/// Every sample plugin's commands: `labels` may be a step, `bands` is a toggle the plugin doesn't
/// mark plannable, `alert` is sensitive, `width` takes parameters, and `reset`, `grid` and `fill`
/// each lack one of the flags a step needs.
fn plugin_commands() -> Vec<Command> {
    let sensitive_toggle = CommandFlags {
        sensitive: true,
        toggle: true,
        ..CommandFlags::NONE
    };
    vec![
        command_with("labels", "Labels", CommandFlags::PLANNABLE_TOGGLE),
        command_with("bands", "Bands", CommandFlags::TOGGLE),
        command_with("alert", "Alert", sensitive_toggle),
        command_with("width", "Band width", CommandFlags::PLANNABLE_TOGGLE)
            .with_parameters(all_kinds_schema()),
        // Each lacks one of the three flags a plugin's step needs.
        command_with("reset", "Reset", CommandFlags::PLANNABLE),
        command_with(
            "grid",
            "Grid",
            CommandFlags {
                undoable: true,
                toggle: true,
                ..CommandFlags::NONE
            },
        ),
        command_with(
            "fill",
            "Fill",
            CommandFlags {
                plannable: true,
                toggle: true,
                ..CommandFlags::NONE
            },
        ),
    ]
}

fn plugin_step(plugin: &str, command: &str, arguments: Option<Settings>) -> PlanStep {
    PlanStep::PluginCommand {
        plugin: String::from(plugin),
        command: String::from(command),
        arguments,
    }
}

fn sample_nodes() -> Vec<PlanNode> {
    vec![
        PlanNode {
            node: 7,
            plugin_id: String::from("achart.rsi"),
            name: String::from("RSI (14)"),
        },
        PlanNode {
            node: 8,
            plugin_id: String::from("net.feed"),
            name: String::from("Feed"),
        },
        PlanNode {
            node: 9,
            plugin_id: String::from("missing.plug"),
            name: String::from("Ghost"),
        },
    ]
}

fn cmd_step(id: &str, arguments: Option<Settings>) -> PlanStep {
    PlanStep::Command {
        command: String::from(id),
        arguments,
    }
}

fn add_step(plugin: &str, inputs: Settings, place: PanePlace) -> PlanStep {
    PlanStep::Add {
        plugin: String::from(plugin),
        inputs,
        place,
    }
}

fn set_step(node: u64, field: &str, value: Setting) -> PlanStep {
    PlanStep::Set {
        node,
        field: String::from(field),
        value,
    }
}

fn assert_rejected(env: &PlanEnvironment<'_>, cases: Vec<(PlanStep, StepRejection, &str)>) {
    for (step, expected_rejection, expected_reason) in cases {
        let mut plan = check_plan(&[step], env);
        assert_eq!(
            plan.steps[0].status,
            StepStatus::Rejected(expected_rejection),
            "rejection kind"
        );
        assert_eq!(
            plan.steps[0].rejection_reason(),
            Some(expected_reason),
            "short reason"
        );
        assert!(
            !plan.steps[0].enabled && !plan.steps[0].will_run(),
            "rejected stays off"
        );
        assert!(!plan.toggle_step(0), "rejected step cannot toggle on");
    }
}

#[test]
fn check_plan_validates_allowed_steps_and_generates_host_titles() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let steps = vec![
        cmd_step("view.reset", None),
        add_step(
            "achart.rsi",
            Settings::new().with("period", Setting::Int(21)),
            PanePlace::New,
        ),
        set_step(7, "period", Setting::Int(9)),
    ];
    let plan = check_plan(&steps, &env);
    assert_eq!(plan.runnable_count(), 3, "all three steps allowed");
    assert_eq!(
        plan.run_label(),
        Some(String::from("Run 3 steps")),
        "run label"
    );
    assert_eq!(plan.steps[0].title, "Reset View", "host command title");
    assert_eq!(
        plan.steps[1].title, "Add RSI (Period 21, new pane)",
        "host Add title"
    );
    assert_eq!(
        plan.steps[2].title, "RSI (14): Period → 9",
        "host Set title"
    );
    assert_eq!(
        plan.undo_title(),
        Some(String::from("Reset View + 2 more")),
        "multi undo title"
    );
    let PlanStep::Add { inputs, .. } = &plan.steps[1].step else {
        panic!("expected Add step");
    };
    assert_eq!(
        inputs.get("smooth"),
        Some(&Setting::Bool(false)),
        "defaults filled"
    );
}

#[test]
fn checked_plan_toggling_updates_run_label_and_undo_title() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let mut plan = check_plan(
        &[
            cmd_step("view.reset", None),
            add_step(
                "achart.rsi",
                Settings::new().with("period", Setting::Int(21)),
                PanePlace::New,
            ),
        ],
        &env,
    );
    assert!(plan.toggle_step(0), "allowed step toggles off");
    assert_eq!(plan.runnable_count(), 1, "one step remains enabled");
    assert_eq!(
        plan.run_label(),
        Some(String::from("Run 1 step")),
        "singular run label"
    );
    assert_eq!(
        plan.undo_title(),
        Some(String::from("Add RSI (Period 21, new pane)")),
        "single title"
    );
    assert!(plan.toggle_step(1), "second step toggles off");
    assert_eq!(plan.run_label(), None, "zero runnable hides Run button");
    assert_eq!(plan.undo_title(), None, "zero runnable gives no undo title");
    assert!(!plan.toggle_step(999), "missing step id returns false");
}

#[test]
fn checked_plan_update_add_step_preserves_or_enables_and_rejects_bad_edits() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let mut plan = check_plan(
        &[
            cmd_step("view.reset", None),
            add_step(
                "achart.rsi",
                Settings::new().with("period", Setting::Int(21)),
                PanePlace::New,
            ),
        ],
        &env,
    );
    assert!(plan.toggle_step(1), "user turns off step 1");
    let fifty = Settings::new().with("period", Setting::Int(50));
    plan.update_add_step(1, fifty, PanePlace::Price, &env)
        .expect("valid edit");
    assert_eq!(
        plan.steps[1].title, "Add RSI (Period 50, price pane)",
        "title regenerated"
    );
    assert!(
        !plan.steps[1].enabled,
        "user-disabled allowed step stays off"
    );

    let bad = Settings::new().with("period", Setting::Int(9999));
    assert!(
        plan.update_add_step(1, bad.clone(), PanePlace::Price, &env)
            .is_err(),
        "bad inputs"
    );
    assert_eq!(
        plan.update_add_step(0, Settings::new(), PanePlace::Price, &env),
        Err(StepRejection::InvalidInputs),
        "non-Add fails"
    );
    assert_eq!(
        plan.update_add_step(99, Settings::new(), PanePlace::Price, &env),
        Err(StepRejection::PluginNotInstalled),
        "missing id fails"
    );

    let mut rejected = check_plan(&[add_step("achart.rsi", bad, PanePlace::New)], &env);
    assert!(!rejected.steps[0].enabled, "rejected starts off");
    let ok = Settings::new().with("period", Setting::Int(20));
    rejected
        .update_add_step(0, ok, PanePlace::New, &env)
        .expect("fixed");
    assert!(
        rejected.steps[0].enabled,
        "fixing rejected Add step enables it"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one short case per kind of rejection"
)]
fn check_plan_rejects_disallowed_commands_and_adds() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let bad_arg = Some(Settings::new().with("a", Setting::Int(1)));
    let bad_p = Some(Settings::new().with("period", Setting::Int(9999)));
    let style_in = Settings::new().with("colour", Setting::Str(String::from("#ffffff")));
    assert_rejected(
        &env,
        vec![
            (
                cmd_step("plugin.x", None),
                StepRejection::UnknownCommand,
                "Unknown command",
            ),
            (
                cmd_step("broker.flatten", None),
                StepRejection::SensitiveCommand,
                "Sensitive command",
            ),
            (
                cmd_step("window.close", None),
                StepRejection::NotPlannable,
                "Not plannable",
            ),
            (
                cmd_step("view.reset", bad_arg),
                StepRejection::InvalidArguments,
                "Invalid arguments",
            ),
            (
                cmd_step("chart.set_tf", bad_p),
                StepRejection::InvalidArguments,
                "Invalid arguments",
            ),
            (
                add_step("missing", Settings::new(), PanePlace::New),
                StepRejection::PluginNotInstalled,
                "Not installed",
            ),
            (
                add_step("broker.exec", Settings::new(), PanePlace::New),
                StepRejection::NoOrders,
                "No orders",
            ),
            (
                add_step("secret.sync", Settings::new(), PanePlace::New),
                StepRejection::NoSecrets,
                "No secrets",
            ),
            (
                add_step("net.feed", Settings::new(), PanePlace::New),
                StepRejection::NoNetwork,
                "No network",
            ),
            (
                add_step("clip.helper", Settings::new(), PanePlace::New),
                StepRejection::NotContained,
                "Not contained",
            ),
            (
                add_step("achart.rsi", style_in, PanePlace::New),
                StepRejection::InvalidInputs,
                "Invalid inputs",
            ),
        ],
    );
}

#[test]
fn check_plan_rejects_disallowed_sets_and_caps_steps_at_16() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let white = Setting::Str(String::from("#ffffff"));
    assert_rejected(
        &env,
        vec![
            (
                set_step(404, "period", Setting::Int(10)),
                StepRejection::NodeNotOnChart,
                "Node missing",
            ),
            (
                set_step(9, "period", Setting::Int(10)),
                StepRejection::PluginNotInstalled,
                "Not installed",
            ),
            (
                set_step(8, "period", Setting::Int(10)),
                StepRejection::NoNetwork,
                "No network",
            ),
            (
                set_step(7, "nope", Setting::Int(10)),
                StepRejection::UnknownField,
                "Unknown field",
            ),
            (
                set_step(7, "colour", white),
                StepRejection::NotAnInputField,
                "Not an input",
            ),
            (
                set_step(7, "period", Setting::Int(9999)),
                StepRejection::InvalidValue,
                "Invalid value",
            ),
        ],
    );
    let many: Vec<PlanStep> = (0..(MAX_PLAN_STEPS + 4))
        .map(|_| cmd_step("view.reset", None))
        .collect();
    assert_eq!(
        check_plan(&many, &env).steps.len(),
        MAX_PLAN_STEPS,
        "capped at 16"
    );
}

#[test]
fn check_plan_enforces_empty_args_64b_set_and_1024b_arg_caps() {
    let plannable = CommandFlags {
        undoable: true,
        plannable: true,
        sensitive: false,
        toggle: false,
    };
    let schema = note_schema();
    let cmds = vec![
        command_with("view.reset", "Reset View", plannable),
        command_with("note.set", "Set Note", plannable).with_parameters(schema.clone()),
    ];
    let plugins = vec![PlanPlugin {
        id: String::from("achart.note"),
        name: String::from("Note"),
        manifest: manifest_with("achart.note", vec![]),
        schema,
        commands: Vec::new(),
    }];
    let nodes = vec![PlanNode {
        node: 1,
        plugin_id: String::from("achart.note"),
        name: String::from("Note"),
    }];
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };

    let empty = check_plan(&[cmd_step("view.reset", Some(Settings::new()))], &env);
    assert_eq!(empty.steps[0].status, StepStatus::Allowed, "empty ok");

    let exact_1024 = Settings::new().with("note", Setting::Str("x".repeat(1015)));
    let over_1025 = Settings::new().with("note", Setting::Str("x".repeat(1016)));
    let exact_len = exact_1024.encode().expect("enc").len();
    assert_eq!(exact_len, MAX_ARGUMENTS_BYTES, "exact 1024B");
    let ok = check_plan(
        &[
            cmd_step("note.set", Some(exact_1024.clone())),
            add_step("achart.note", exact_1024, PanePlace::New),
        ],
        &env,
    );
    assert_eq!(ok.runnable_count(), 2, "exact 1024B allowed");
    let big_set = set_step(1, "note", Setting::Str("a".repeat(80)));
    let big_cmd = cmd_step("note.set", Some(over_1025.clone()));
    let big_add = add_step("achart.note", over_1025, PanePlace::New);
    assert_rejected(
        &env,
        vec![
            (big_set, StepRejection::ValueTooLarge, "Too large"),
            (big_cmd, StepRejection::ArgumentsTooLarge, "Too large"),
            (big_add, StepRejection::InputsTooLarge, "Too large"),
        ],
    );
}

#[test]
fn format_partial_stop_lists_failed_and_still_applied_steps() {
    let empty = format_partial_stop(&[], "Add RSI", "graph busy");
    assert!(
        empty.contains("Add RSI")
            && empty.contains("graph busy")
            && !empty.contains("Still applied"),
        "partial stop with no prior steps omits Still applied"
    );
    let with_prior = format_partial_stop(
        &[String::from("Reset View"), String::from("Add SMA")],
        "Add RSI",
        "no pane",
    );
    assert!(
        with_prior.contains("Still applied: Reset View, Add SMA."),
        "partial stop lists completed titles in order"
    );
}

#[test]
fn check_plan_rejects_shell_role_in_add_and_any_encode_error_in_set() {
    let shell_plugin = PlanPlugin {
        id: String::from("shell.default"),
        name: String::from("Default Shell"),
        manifest: Manifest {
            id: String::from("shell.default"),
            version: String::from("0.1.0"),
            roles: vec![Role::Shell],
            permissions: Vec::new(),
            name: None,
            icon: None,
        },
        schema: indicator_schema(),
        commands: Vec::new(),
    };
    let plugins = vec![shell_plugin];
    let env = PlanEnvironment {
        app_commands: &[],
        plugins: &plugins,
        chart_nodes: &[],
    };
    assert_rejected(
        &env,
        vec![(
            add_step("shell.default", Settings::new(), PanePlace::New),
            StepRejection::NotContained,
            "Not contained",
        )],
    );

    let invalid_field_set = set_step(1, "INVALID FIELD!", Setting::Int(1));
    assert!(
        !set_value_fits_cap(&invalid_field_set),
        "set_value_fits_cap rejects non-ValueTooLarge encode errors such as invalid field names"
    );
}

fn token_plan_fixtures() -> (Vec<PlanPlugin>, Vec<PlanNode>) {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let plugins = vec![
        PlanPlugin {
            id: String::from("acme.plug"),
            name: String::from("Acme"),
            manifest: manifest_with("acme.plug", vec![]),
            schema: schema.clone(),
            commands: Vec::new(),
        },
        PlanPlugin {
            id: String::from("other.plug"),
            name: String::from("Other"),
            manifest: manifest_with("other.plug", vec![]),
            schema,
            commands: Vec::new(),
        },
    ];
    let nodes = vec![PlanNode {
        node: 42,
        plugin_id: String::from("acme.plug"),
        name: String::from("Acme (1)"),
    }];
    (plugins, nodes)
}

#[test]
fn check_plan_accepts_own_plugin_tokens_in_add_and_set_steps() {
    let (plugins, nodes) = token_plan_fixtures();
    let env = PlanEnvironment {
        app_commands: &[],
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let allowed = check_plan(
        &[
            add_step("acme.plug", Settings::new(), PanePlace::Price),
            add_step(
                "acme.plug",
                Settings::new()
                    .with("colour", "{plugin/acme.plug/alt}")
                    .with("dash", "{plugin/acme.plug/dash2}"),
                PanePlace::New,
            ),
            set_step(42, "colour", Setting::from("{plugin/acme.plug/alt}")),
            set_step(42, "dash", Setting::from("{plugin/acme.plug/dash2}")),
        ],
        &env,
    );
    assert_eq!(
        allowed.runnable_count(),
        4,
        "own-plugin defaults, Add edits and Set edits are allowed"
    );
}

#[test]
fn check_plan_rejects_foreign_plugin_tokens_in_add_and_set_steps() {
    let (plugins, nodes) = token_plan_fixtures();
    let env = PlanEnvironment {
        app_commands: &[],
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    assert_rejected(
        &env,
        vec![
            (
                add_step(
                    "acme.plug",
                    Settings::new().with("colour", "{plugin/other.plug/bad}"),
                    PanePlace::Price,
                ),
                StepRejection::InvalidInputs,
                "Invalid inputs",
            ),
            (
                add_step("other.plug", Settings::new(), PanePlace::Price),
                StepRejection::InvalidInputs,
                "Invalid inputs",
            ),
            (
                set_step(42, "colour", Setting::from("{plugin/other.plug/bad}")),
                StepRejection::InvalidValue,
                "Invalid value",
            ),
            (
                set_step(42, "dash", Setting::from("{plugin/other.plug/dash}")),
                StepRejection::InvalidValue,
                "Invalid value",
            ),
        ],
    );
}

#[test]
fn a_rejected_steps_title_holds_no_text_from_the_provider() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let cases = [
        (cmd_step("click.here.now", None), "Run a command"),
        (
            add_step("click.here.now", Settings::new(), PanePlace::New),
            "Add a plugin",
        ),
        (
            set_step(404, "click.here.now", Setting::Int(1)),
            "Set an input",
        ),
        (
            set_step(7, "click.here.now", Setting::Int(1)),
            "RSI (14): an input",
        ),
        (
            set_step(9, "click.here.now", Setting::Int(1)),
            "Ghost: an input",
        ),
    ];
    for (step, title) in cases {
        let plan = check_plan(&[step], &env);
        assert_eq!(plan.steps[0].title, title, "host text only");
    }
}

#[test]
fn a_plugins_plannable_toggle_is_a_step_titled_from_its_sections() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let plan = check_plan(
        &[
            plugin_step("achart.rsi", "labels", None),
            plugin_step(
                "achart.rsi",
                "width",
                Some(Settings::new().with("period", Setting::Int(3))),
            ),
        ],
        &env,
    );
    assert_eq!(plan.runnable_count(), 2, "both steps allowed");
    assert_eq!(
        plan.steps[0].title, "RSI: Labels",
        "plugin name and command title"
    );
    assert_eq!(
        plan.steps[1].title,
        "RSI: Band width (Period 3, Factor 2, Active on, Mode ema, Colour #112233, Line solid, \
         Source close, Label main)",
        "the arguments with their defaults, labelled from the parameters, as an app command's"
    );
    let PlanStep::PluginCommand { arguments, .. } = &plan.steps[1].step else {
        panic!("expected a plugin command step");
    };
    assert_eq!(
        arguments.as_ref().and_then(|args| args.get("active")),
        Some(&Setting::Bool(true)),
        "defaults filled"
    );
}

#[test]
fn a_plugins_command_is_refused_unless_it_is_a_plannable_toggle() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    assert_rejected(
        &env,
        vec![
            (
                plugin_step("achart.rsi", "bands", None),
                StepRejection::NotPlannable,
                "Not plannable",
            ),
            (
                plugin_step("achart.rsi", "alert", None),
                StepRejection::SensitiveCommand,
                "Sensitive command",
            ),
            (
                plugin_step("achart.rsi", "missing", None),
                StepRejection::UnknownCommand,
                "Unknown command",
            ),
            (
                plugin_step("not.installed", "labels", None),
                StepRejection::PluginNotInstalled,
                "Not installed",
            ),
            (
                plugin_step(
                    "achart.rsi",
                    "labels",
                    Some(Settings::new().with("period", Setting::Int(3))),
                ),
                StepRejection::InvalidArguments,
                "Invalid arguments",
            ),
            (
                plugin_step(
                    "achart.rsi",
                    "width",
                    Some(Settings::new().with("period", Setting::Int(0))),
                ),
                StepRejection::InvalidArguments,
                "Invalid arguments",
            ),
        ],
    );
}

#[test]
fn a_plugins_command_is_refused_unless_its_plugin_is_contained() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    assert_rejected(
        &env,
        vec![
            (
                plugin_step("net.feed", "labels", None),
                StepRejection::NoNetwork,
                "No network",
            ),
            (
                plugin_step("broker.exec", "labels", None),
                StepRejection::NoOrders,
                "No orders",
            ),
            (
                plugin_step("secret.sync", "labels", None),
                StepRejection::NoSecrets,
                "No secrets",
            ),
            (
                plugin_step("clip.helper", "labels", None),
                StepRejection::NotContained,
                "Not contained",
            ),
        ],
    );
}

/// The sample plugins with a contained `achart.ema`, which has no node on the chart, in place of
/// the clipboard helper.
fn plugins_with_ema() -> Vec<PlanPlugin> {
    let mut plugins = sample_plugins();
    if let Some(ema) = plugins.iter_mut().find(|p| p.id == "clip.helper") {
        ema.id = String::from("achart.ema");
        ema.name = String::from("EMA");
        ema.manifest = manifest_with("achart.ema", vec![]);
    }
    plugins
}

#[test]
fn a_plugins_command_needs_its_node_on_the_chart_or_an_earlier_add() {
    let (cmds, plugins, nodes) = (sample_commands(), plugins_with_ema(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let alone = check_plan(&[plugin_step("achart.ema", "labels", None)], &env);
    assert_eq!(
        alone.steps[0].status,
        StepStatus::Rejected(StepRejection::PluginNotOnChart),
        "no node of the plugin on the chart"
    );
    assert_eq!(
        alone.steps[0].rejection_reason(),
        Some("Not on chart"),
        "reason"
    );
    let added = check_plan(
        &[
            add_step("achart.ema", Settings::new(), PanePlace::Price),
            plugin_step("achart.ema", "labels", None),
        ],
        &env,
    );
    assert_eq!(
        added.runnable_count(),
        2,
        "an earlier Add puts the node there"
    );
    let refused_add = check_plan(
        &[
            add_step(
                "achart.ema",
                Settings::new().with("period", Setting::Int(0)),
                PanePlace::Price,
            ),
            plugin_step("achart.ema", "labels", None),
        ],
        &env,
    );
    assert_eq!(
        refused_add.steps[1].status,
        StepStatus::Rejected(StepRejection::PluginNotOnChart),
        "a refused Add adds no node"
    );
    let later = check_plan(
        &[
            plugin_step("achart.ema", "labels", None),
            add_step("achart.ema", Settings::new(), PanePlace::Price),
        ],
        &env,
    );
    assert_eq!(
        later.steps[0].status,
        StepStatus::Rejected(StepRejection::PluginNotOnChart),
        "an Add after the step comes too late"
    );
}

#[test]
fn a_plugin_command_steps_title_holds_no_text_from_the_provider() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let cases = [
        (
            plugin_step("click.here.now", "labels", None),
            "Run a plugin's command",
        ),
        (
            plugin_step("achart.rsi", "click.here.now", None),
            "Run a plugin's command",
        ),
        (plugin_step("net.feed", "labels", None), "Feed: Labels"),
    ];
    for (step, title) in cases {
        let plan = check_plan(&[step], &env);
        assert_eq!(plan.steps[0].title, title, "host text only");
    }
}

#[test]
fn a_plugin_command_step_switches_with_the_add_it_needs() {
    let (cmds, plugins, nodes) = (sample_commands(), plugins_with_ema(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    let mut plan = check_plan(
        &[
            add_step("achart.ema", Settings::new(), PanePlace::Price),
            add_step("achart.rsi", Settings::new(), PanePlace::New),
            plugin_step("achart.ema", "labels", None),
            plugin_step("achart.rsi", "labels", None),
        ],
        &env,
    );
    let needs: Vec<_> = plan.steps.iter().map(|step| step.needs).collect();
    assert_eq!(
        needs,
        [None, None, Some(0), None],
        "only the EMA's toggle needs its Add; the RSI is on the chart"
    );
    let enabled =
        |plan: &CheckedPlan| -> Vec<bool> { plan.steps.iter().map(|step| step.enabled).collect() };
    assert!(plan.toggle_step(0), "the EMA's Add switches off");
    assert_eq!(
        enabled(&plan),
        [false, true, false, true],
        "and its toggle with it"
    );
    assert!(plan.toggle_step(2), "the EMA's toggle switches on");
    assert_eq!(
        enabled(&plan),
        [true, true, true, true],
        "and its Add with it"
    );
    assert!(plan.toggle_step(1), "the RSI's Add switches off");
    assert_eq!(
        enabled(&plan),
        [true, false, true, true],
        "the RSI's toggle needs no Add"
    );
}

#[test]
fn a_plugins_command_needs_all_three_step_flags() {
    let (cmds, plugins, nodes) = (sample_commands(), sample_plugins(), sample_nodes());
    let env = PlanEnvironment {
        app_commands: &cmds,
        plugins: &plugins,
        chart_nodes: &nodes,
    };
    // `reset` isn't a toggle, `grid` isn't plannable and `fill` isn't undoable.
    for command in ["reset", "grid", "fill"] {
        let plan = check_plan(&[plugin_step("achart.rsi", command, None)], &env);
        assert_eq!(
            plan.steps[0].status,
            StepStatus::Rejected(StepRejection::NotPlannable),
            "{command}"
        );
    }
}
