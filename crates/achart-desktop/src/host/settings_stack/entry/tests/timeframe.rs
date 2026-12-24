use achart_abi::Setting;
use achart_core::{LayerScope, SettingsLayer};
use achart_host::LayerValues;
use achart_host::settings_schema::{Choice, Field, FieldKind, Importance, TIMEFRAME_ALIAS, When};

use super::shared::{add, assert_as_before, draw, fed_by, owner, read_by, sma};
use super::*;
use crate::TimeframeOutcome;

/// Gives the plugin `plugin` a setting `interval` that picks its timeframe: `1m`, `1h` or `4h`.
fn mark(host: &mut Host, plugin: &str) {
    let option = |value: &str| Choice {
        value: value.into(),
        label: value.into(),
    };
    let interval = Field {
        name: "interval".into(),
        label: "Interval".into(),
        kind: FieldKind::Choice {
            default: "1h".into(),
            options: ["1m", "1h", "4h"].map(option).into(),
        },
        importance: Importance::Primary,
        help: String::new(),
        when: None,
        local: false,
        aliases: vec![TIMEFRAME_ALIAS.into()],
        keywords: Vec::new(),
    };
    let loaded = host.plugins.get_mut(plugin).unwrap();
    let schema = loaded.schema.as_mut().unwrap();
    schema.groups[0].fields.push(interval);
}

/// Two charts of `BTCUSDT` at `1h`, and a walk that the first draws and owns, which loads `1h`.
fn timed(name: &str) -> (Host, [ChartId; 2], NodeId) {
    let (mut host, first, second) = charted(name);
    mark(&mut host, WALK);
    let walk = add(&mut host, WALK, first);
    draw(&mut host, walk, &[first]);
    (host, [first, second], walk)
}

fn interval(host: &Host, node: NodeId) -> String {
    settings_of(host, node).str("interval").unwrap().to_owned()
}

fn named(host: &Host, id: ChartId) -> String {
    chart(host, id).1
}

fn walks_own(walk: NodeId, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: WALK.into(),
        scope: TargetScope::Node(walk),
        variant,
    }
}

fn loaded(node: NodeId) -> TimeframeOutcome {
    TimeframeOutcome::Loaded {
        old: "1h".into(),
        opened: OpenedEntry {
            node,
            dropped: Vec::new(),
        },
    }
}

#[test]
fn a_source_loads_the_timeframe_and_names_its_chart_in_one_step() {
    let (mut host, [first, second], walk) = timed("timeframe-load");
    let average = sma(&mut host, first, walk, "close", 3);
    let own = Settings::new().with("start", 250.0);
    host.set_settings_layer(&walks_own(walk, Variant::All), &own)
        .unwrap();
    let before = host.graph().save();

    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Ok(loaded(walk)));
    assert_eq!(
        (interval(&host, walk), named(&host, first)),
        ("4h".into(), "4h".into())
    );
    let start = settings_of(&host, walk).f64("start");
    assert_eq!(start, Ok(250.0), "its other settings stay");
    assert_eq!(
        fed_by(&host, average),
        [walk],
        "an indicator reads it still"
    );
    assert_eq!(named(&host, second), "1h");

    undo(&mut host);
    assert_as_before(&host, &before);
    assert!(host.redo().unwrap().is_step());
    assert_eq!(
        (interval(&host, walk), named(&host, first)),
        ("4h".into(), "4h".into())
    );
}

#[test]
fn a_source_without_an_owner_stays_without_one() {
    let (mut host, [first, _], walk) = timed("timeframe-unowned");
    host.set_owner(Subject::Node(walk), None).unwrap();
    // A value for the timeframe holds for the nodes a chart owns, so not for this one.
    let on_4h = walks_own(walk, Variant::Timeframe("4h".into()));
    let fixed = Settings::new().with("interval", "1m");
    host.set_settings_layer(&on_4h, &fixed).unwrap();
    let before = host.graph().save();
    let state = |host: &Host| (owner(host, walk), interval(host, walk), named(host, first));
    let on = |timeframe: &str| (None, timeframe.to_owned(), timeframe.to_owned());

    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Ok(loaded(walk)));
    assert_eq!(state(&host), on("4h"));
    undo(&mut host);
    assert_as_before(&host, &before);
    assert_eq!(state(&host), on("1h"));
    assert!(host.redo().unwrap().is_step());
    assert_eq!(state(&host), on("4h"));
}

#[test]
fn a_chart_that_shares_a_source_without_an_owner_owns_its_copy() {
    let (mut host, [first, second], walk) = timed("timeframe-unowned-shared");
    host.set_owner(Subject::Node(walk), None).unwrap();
    let theirs = draw(&mut host, walk, &[second]);
    let set = host.load_timeframe(second, Some(walk), "4h").unwrap();
    let TimeframeOutcome::Loaded { opened, .. } = set else {
        panic!("{set:?}");
    };
    assert_ne!(opened.node, walk);
    assert_eq!(read_by(&host, theirs), opened.node);
    assert_eq!(owner(&host, opened.node), Some(Owner::Chart(second)));
    assert_eq!(
        (owner(&host, walk), interval(&host, walk)),
        (None, "1h".into())
    );
    assert_eq!(named(&host, first), "1h");
}

#[test]
fn a_source_without_an_owner_still_follows_the_defaults_of_its_other_settings() {
    let (mut host, [first, _], walk) = timed("timeframe-unowned-defaults");
    host.set_owner(Subject::Node(walk), None).unwrap();
    let own = walks_own(walk, Variant::All);
    let on_1h = Settings::new().with("interval", "1h");
    host.set_settings_layer(&own, &on_1h).unwrap();
    let of_all = |variant| LayerTarget {
        scope: TargetScope::Workspace,
        ..walks_own(walk, variant)
    };
    let on_btc = Settings::new().with("start", 300.0);
    host.set_settings_layer(&of_all(Variant::Symbol("BTCUSDT".into())), &on_btc)
        .unwrap();

    host.load_timeframe(first, Some(walk), "4h").unwrap();
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(LayerValues::Applied(Settings::new().with("interval", "4h"))),
        "nothing else"
    );
    let default = Settings::new().with("start", 250.0);
    host.set_settings_layer(&of_all(Variant::All), &default)
        .unwrap();
    assert_eq!(settings_of(&host, walk).f64("start"), Ok(250.0));
}

#[test]
fn the_step_of_a_timeframe_has_a_label_unless_it_joins_a_group() {
    let (mut host, [first, _], walk) = timed("timeframe-label");
    host.load_timeframe(first, Some(walk), "4h").unwrap();
    let label = Some("Timeframe changed");
    assert_eq!(host.undo().unwrap().label(), label);
    assert_eq!(host.redo().unwrap().label(), label);

    host.graph_mut().begin_group_with_label("Layout loaded");
    host.load_timeframe(first, Some(walk), "1m").unwrap();
    host.graph_mut().end_group();
    assert_eq!(host.undo().unwrap().label(), Some("Layout loaded"));
}

#[test]
fn a_source_added_with_its_settings_keeps_them() {
    let (mut host, first, _) = charted("timeframe-description");
    mark(&mut host, WALK);
    let schema = host.schema_of(WALK).unwrap();
    let settings = schema.defaults().with("start", 250.0).encode().unwrap();
    let walk = host.add_node(WALK, settings, YourDefaults::none()).unwrap();
    let owner = Some(Owner::Chart(first));
    host.set_owner(Subject::Node(walk), owner).unwrap();
    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Ok(loaded(walk)));
    let settings = settings_of(&host, walk);
    assert_eq!(
        (settings.str("interval"), settings.f64("start")),
        (Ok("4h"), Ok(250.0))
    );
}

#[test]
fn a_chart_that_shares_its_source_gets_its_own_for_another_timeframe() {
    let (mut host, [first, second], walk) = timed("timeframe-shared");
    let theirs = draw(&mut host, walk, &[second]);
    let before = host.graph().save();
    let set = host.load_timeframe(second, Some(walk), "1m").unwrap();
    let TimeframeOutcome::Loaded { opened, .. } = set else {
        panic!("{set:?}");
    };
    assert_ne!(opened.node, walk);
    assert_eq!(read_by(&host, theirs), opened.node);
    assert_eq!(owner(&host, opened.node), Some(Owner::Chart(second)));
    assert_eq!(
        (interval(&host, opened.node), named(&host, second)),
        ("1m".into(), "1m".into())
    );
    assert_eq!(
        (interval(&host, walk), named(&host, first)),
        ("1h".into(), "1h".into())
    );
    undo(&mut host);
    assert_as_before(&host, &before);
}

#[test]
fn a_timeframe_the_source_lacks_changes_nothing() {
    let (mut host, [first, _], walk) = timed("timeframe-lacks");
    let before = host.graph().save();
    let set = host.load_timeframe(first, Some(walk), "5m");
    assert_eq!(set, Ok(TimeframeOutcome::NotOffered));
    assert_eq!(host.graph().save(), before);
}

#[test]
fn only_a_chart_and_source_that_agree_have_nothing_to_load() {
    let (mut host, [first, _], walk) = timed("timeframe-same");
    let revision = host.graph().revision();
    let set = host.load_timeframe(first, Some(walk), "1h");
    assert_eq!(set, Ok(TimeframeOutcome::Unchanged));
    assert_eq!(host.graph().revision(), revision);

    // Named by a timeframe that its source never loaded, as before #1050.
    host.set_chart_timeframe(first, "4h".into()).unwrap();
    let set = host.load_timeframe(first, Some(walk), "4h").unwrap();
    assert!(
        matches!(set, TimeframeOutcome::Loaded { ref old, .. } if old == "4h"),
        "{set:?}"
    );
    assert_eq!(interval(&host, walk), "4h");
}

#[test]
fn a_value_for_the_symbol_that_overrides_the_timeframe_refuses_it() {
    let (mut host, [first, _], walk) = timed("timeframe-overridden");
    let on_btc = walks_own(walk, Variant::Symbol("BTCUSDT".into()));
    let fixed = Settings::new().with("interval", "1m");
    host.set_settings_layer(&on_btc, &fixed).unwrap();
    let before = host.graph().save();
    let set = host.load_timeframe(first, Some(walk), "4h");
    let Err(EntryError::Stack(StackError::Overridden { .. })) = set else {
        panic!("{set:?}");
    };
    assert_eq!(host.graph().save(), before);
}

#[test]
fn a_value_for_the_new_timeframe_that_overrides_it_refuses_it() {
    let (mut host, [first, _], walk) = timed("timeframe-overridden-there");
    let on_4h = walks_own(walk, Variant::Timeframe("4h".into()));
    let fixed = Settings::new().with("interval", "1m");
    host.set_settings_layer(&on_4h, &fixed).unwrap();
    let before = host.graph().save();
    let set = host.load_timeframe(first, Some(walk), "4h");
    let Err(EntryError::Stack(StackError::Overridden { .. })) = set else {
        panic!("{set:?}");
    };
    assert_eq!(host.graph().save(), before, "refused before any edit");
}

#[test]
fn a_value_for_the_old_timeframe_doesnt_hold_the_chart_there() {
    let (mut host, [first, _], walk) = timed("timeframe-held");
    let on_1h = walks_own(walk, Variant::Timeframe("1h".into()));
    let fixed = Settings::new().with("interval", "1h");
    host.set_settings_layer(&on_1h, &fixed).unwrap();
    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Ok(loaded(walk)));
    assert_eq!(
        (interval(&host, walk), named(&host, first)),
        ("4h".into(), "4h".into())
    );
}

#[test]
fn values_for_a_symbol_or_a_timeframe_of_other_settings_refuse_nothing() {
    let (mut host, [first, _], walk) = timed("timeframe-other-variants");
    let own = Settings::new()
        .with("start", 250.0)
        .with("volatility", 0.02);
    let on_btc = Settings::new().with("start", 300.0);
    let on_4h = Settings::new().with("volatility", 0.05);
    let layers = [
        (Variant::All, own.clone()),
        (Variant::Symbol("BTCUSDT".into()), on_btc.clone()),
        (Variant::Timeframe("4h".into()), on_4h.clone()),
    ];
    for (variant, values) in &layers {
        host.set_settings_layer(&walks_own(walk, variant.clone()), values)
            .unwrap();
    }
    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Ok(loaded(walk)));
    let settings = settings_of(&host, walk);
    assert_eq!(
        (
            settings.str("interval"),
            settings.f64("start"),
            settings.f64("volatility")
        ),
        (Ok("4h"), Ok(300.0), Ok(0.05)),
        "the values for this symbol and timeframe apply"
    );
    let kept = |variant| host.settings_layer(&walks_own(walk, variant)).unwrap();
    assert_eq!(
        kept(Variant::All),
        Some(LayerValues::Applied(own.with("interval", "4h"))),
        "its own layer gains only the timeframe"
    );
    assert_eq!(
        kept(Variant::Timeframe("4h".into())),
        Some(LayerValues::Applied(on_4h))
    );
}

#[test]
fn a_copy_keeps_what_the_other_charts_layers_give_the_source() {
    let (mut host, [first, second], walk) = timed("timeframe-shared-layers");
    let theirs = draw(&mut host, walk, &[second]);
    let of_first = LayerTarget {
        scope: TargetScope::Chart(first),
        ..walks_own(walk, Variant::All)
    };
    let given = Settings::new().with("start", 250.0);
    host.set_settings_layer(&of_first, &given).unwrap();
    // An own layer, so that the source doesn't take its values from its description alone.
    let own = Settings::new().with("volatility", 0.02);
    host.set_settings_layer(&walks_own(walk, Variant::All), &own)
        .unwrap();
    assert_eq!(settings_of(&host, walk).f64("start"), Ok(250.0));

    host.load_timeframe(second, Some(walk), "4h").unwrap();
    let copy = read_by(&host, theirs);
    assert_ne!(copy, walk);
    let settings = settings_of(&host, copy);
    assert_eq!(
        (
            settings.str("interval"),
            settings.f64("start"),
            settings.f64("volatility")
        ),
        (Ok("4h"), Ok(250.0), Ok(0.02))
    );
    assert_eq!(interval(&host, walk), "1h");
}

#[test]
fn a_source_that_nothing_owns_keeps_its_other_settings() {
    let (mut host, [_, second], _) = timed("timeframe-unowned-settings");
    let schema = host.schema_of(WALK).unwrap();
    let settings = schema.defaults().with("start", 250.0).encode().unwrap();
    let alone = host.add_node(WALK, settings, YourDefaults::none()).unwrap();
    draw(&mut host, alone, &[second]);
    let set = host.load_timeframe(second, Some(alone), "4h");
    assert_eq!(set, Ok(loaded(alone)));
    assert_eq!(owner(&host, alone), None);
    let settings = settings_of(&host, alone);
    assert_eq!(
        (settings.str("interval"), settings.f64("start")),
        (Ok("4h"), Ok(250.0))
    );
}

#[test]
fn a_timeframe_that_applies_in_one_mode_is_left_to_the_app_in_the_others() {
    let (mut host, [first, _], walk) = timed("timeframe-when");
    let loaded = host.plugins.get_mut(WALK).unwrap();
    let schema = loaded.schema.as_mut().unwrap();
    let interval = schema.groups[0].fields.last_mut().unwrap();
    interval.when = Some(When {
        field: "start".into(),
        values: vec![Setting::from(250.0)],
    });
    let before = host.graph().save();
    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Ok(TimeframeOutcome::LeftToApp));
    assert_eq!(host.graph().save(), before);

    let own = walks_own(walk, Variant::All);
    let meets = Settings::new().with("start", 250.0);
    host.set_settings_layer(&own, &meets).unwrap();
    let set = host.load_timeframe(first, Some(walk), "4h");
    assert!(
        matches!(set, Ok(TimeframeOutcome::Loaded { .. })),
        "{set:?}"
    );
}

#[test]
fn settings_of_a_newer_version_arent_overwritten() {
    let (mut host, [first, _], walk) = timed("timeframe-newer");
    let own = walks_own(walk, Variant::All);
    let newer = SettingsLayer {
        scope: LayerScope::Node(walk),
        version: 9,
        values: Settings::new().with("start", 5.0).encode().unwrap(),
    };
    host.graph_mut().set_layer(own.key(), newer).unwrap();
    let set = host.load_timeframe(first, Some(walk), "4h");
    assert_eq!(set, Err(StackError::Unwritable(own).into()));
    assert_eq!(named(&host, first), "1h");
}

#[test]
fn a_chart_whose_source_marks_no_timeframe_is_left_to_the_app() {
    let (mut host, first, _) = charted("timeframe-unmarked");
    let walk = add(&mut host, WALK, first);
    mark(&mut host, SMA);
    let average = add(&mut host, SMA, first);
    let before = host.graph().save();
    for (source, what) in [
        (None, "no source"),
        (Some(walk), "no mark"),
        (Some(average), "a node with inputs"),
    ] {
        let set = host.load_timeframe(first, source, "4h");
        assert_eq!(set, Ok(TimeframeOutcome::LeftToApp), "{what}");
        let set = host.load_timeframe(first, source, "1h");
        assert_eq!(set, Ok(TimeframeOutcome::Unchanged), "{what}");
    }
    assert_eq!(host.graph().save(), before);
}
