use achart_core::{AxisId, Graph, LayerScope, PaneId, Placement, SavedGraph, SettingsLayer};

use super::*;

/// Adds a series that reads `node` on `charts`, owned by the first.
pub(super) fn draw(host: &mut Host, node: NodeId, charts: &[ChartId]) -> SeriesId {
    let placements = charts.iter().map(|&chart| on(chart)).collect();
    let series = Series {
        kind: "chart.line".into(),
        settings_version: None,
        settings: Vec::new(),
        inputs: vec![node.output(0)],
        owner: charts.first().copied().map(Owner::Chart),
        placements,
    };
    host.graph_mut().add_series(series).unwrap()
}

fn on(chart: ChartId) -> Placement {
    Placement {
        chart,
        pane: PaneId(0),
        axis: AxisId(0),
    }
}

pub(super) fn add(host: &mut Host, plugin: &str, chart: ChartId) -> NodeId {
    host.add_resolved(plugin, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap()
}

/// An SMA of `column` of `from`, owned by `chart`.
pub(super) fn sma(
    host: &mut Host,
    chart: ChartId,
    from: NodeId,
    column: &str,
    period: i64,
) -> NodeId {
    let node = add(host, SMA, chart);
    let own = LayerTarget {
        plugin: SMA.into(),
        ..own(node)
    };
    let values = Settings::new()
        .with("column", column)
        .with("period", period);
    host.set_settings_layer(&own, &values).unwrap();
    host.graph_mut()
        .connect(from.output(0), node.input(0))
        .unwrap();
    node
}

/// The node that series `id` reads.
pub(super) fn read_by(host: &Host, id: SeriesId) -> NodeId {
    host.graph().series(id).unwrap().inputs[0].node
}

pub(super) fn owner(host: &Host, node: NodeId) -> Option<Owner> {
    host.graph().owner(node)
}

pub(super) fn fed_by(host: &Host, node: NodeId) -> Vec<NodeId> {
    let wires = host.graph().connections(node).into_iter();
    wires
        .filter(|wire| wire.to.node == node)
        .map(|wire| wire.from.node)
        .collect()
}

/// Asserts that the host's graph holds what `before` did, apart from the history.
pub(super) fn assert_as_before(host: &Host, before: &SavedGraph) {
    let now = SavedGraph {
        history: before.history.clone(),
        ..host.graph().save()
    };
    assert_eq!(&now, before);
}

#[test]
fn an_entry_on_a_shared_source_leaves_the_other_chart_as_it_was() {
    let (mut host, first, second) = charted("entry-shared");
    let source = add(&mut host, CATALOG, first);
    let ours = draw(&mut host, source, &[first]);
    let theirs = draw(&mut host, source, &[second]);
    let before = host.graph().save();
    let eth = entry("SYM042");
    let opened = host.open_entry(&open(&eth, first, Some(source))).unwrap();
    assert_ne!(opened.node, source, "a source of its own");
    assert_eq!(opened.dropped, []);
    assert_eq!(read_by(&host, ours), opened.node);
    assert_eq!(read_by(&host, theirs), source);
    assert_eq!(owner(&host, opened.node), Some(Owner::Chart(first)));
    assert_eq!(owner(&host, source), Some(Owner::Chart(second)));
    let symbol = |node| settings_of(&host, node).get("symbol").cloned();
    assert_eq!(symbol(opened.node), Some("SYM042".into()));
    assert_eq!(symbol(source), Some("SYM000".into()));
    assert_eq!(chart(&host, first), ("SYM042".into(), "5m".into()));
    assert_eq!(chart(&host, second), ("BTCUSDT".into(), "1h".into()));

    let after = host.graph().save();
    let build = |host: &mut Host, saved: &SavedGraph| {
        host.with_factory(|_, factory| Graph::load(saved, factory).unwrap().graph.save())
    };
    assert_eq!(build(&mut host, &after), after, "it saves and loads");
    undo(&mut host);
    assert_as_before(&host, &before);
    assert!(host.redo().unwrap().is_step());
    assert_as_before(&host, &after);
}

#[test]
fn linked_charts_move_to_the_entry_together() {
    let (mut host, first, second) = charted("entry-shared-linked");
    let source = add(&mut host, CATALOG, first);
    let theirs = draw(&mut host, source, &[second]);
    let eth = entry("SYM042");
    let linked = OpenEntry {
        linked: &[second],
        ..open(&eth, first, Some(source))
    };
    let opened = host.open_entry(&linked).unwrap();
    assert_eq!(opened.node, source, "no third chart draws it");
    assert_eq!(read_by(&host, theirs), source);

    // With a third chart that isn't linked, both linked charts read the new source.
    let window = WindowId(1);
    let state = ChartState {
        symbol: "SYM042".into(),
        timeframe: "5m".into(),
        window,
    };
    let third = host.graph_mut().add_chart(state).unwrap();
    let stays = draw(&mut host, source, &[third]);
    let next = entry("SYM007");
    let opened = host
        .open_entry(&OpenEntry {
            entry: &next,
            ..linked
        })
        .unwrap();
    assert_ne!(opened.node, source);
    assert_eq!(read_by(&host, theirs), opened.node);
    assert_eq!(read_by(&host, stays), source);
    assert_eq!(owner(&host, source), Some(Owner::Chart(third)));
}

#[test]
fn an_entry_with_no_source_to_replace_leaves_another_charts_source_alone() {
    let (mut host, first, second) = charted("entry-shared-other");
    let source = add(&mut host, CATALOG, first);
    draw(&mut host, source, &[first]);
    let theirs = draw(&mut host, source, &[second]);
    let before = host.graph().description(source).cloned();
    let eth = entry("SYM042");
    let opened = host.open_entry(&open(&eth, second, None)).unwrap();
    assert_ne!(opened.node, source);
    assert_eq!(owner(&host, source), Some(Owner::Chart(first)));
    assert_eq!(host.graph().description(source).cloned(), before);
    assert_eq!(read_by(&host, theirs), source, "until the app moves it");
    assert_eq!(chart(&host, first), ("BTCUSDT".into(), "1h".into()));
}

#[test]
fn indicators_split_with_the_source_they_read() {
    let (mut host, first, second) = charted("entry-shared-indicators");
    let walk = add(&mut host, WALK, first);
    // Both charts draw this one.
    let both = sma(&mut host, first, walk, "close", 7);
    // The first draws these alone, and the second one reads the shared indicator.
    let alone = sma(&mut host, first, walk, "close", 9);
    let of_both = sma(&mut host, first, both, "sma", 3);
    // No chart draws this one, so it stays with its chart.
    let unseen = sma(&mut host, first, walk, "close", 4);
    // The second chart's own.
    let other = sma(&mut host, second, walk, "close", 5);
    for (node, charts) in [
        (both, vec![first]),
        (both, vec![second]),
        (alone, vec![first]),
        (of_both, vec![first]),
        (other, vec![second]),
    ] {
        draw(&mut host, node, &charts);
    }
    let before = host.graph().save();
    let eth = entry("SYM100");
    let opened = host.open_entry(&open(&eth, first, Some(walk))).unwrap();
    assert_eq!(opened.dropped, []);
    let node = opened.node;

    assert_eq!(owner(&host, walk), Some(Owner::Chart(second)));
    assert_eq!(owner(&host, both), Some(Owner::Chart(second)));
    assert_eq!(fed_by(&host, both), [walk]);
    assert_eq!(fed_by(&host, other), [walk]);
    assert_eq!(fed_by(&host, alone), [node]);
    assert_eq!(fed_by(&host, unseen), [node]);
    let [copy] = fed_by(&host, of_both)[..] else {
        panic!("one input");
    };
    assert_ne!(copy, both, "a copy of the shared indicator");
    assert_eq!(fed_by(&host, copy), [node]);
    assert_eq!(owner(&host, copy), Some(Owner::Chart(first)));
    let series: Vec<NodeId> = host
        .graph()
        .series_in_order()
        .map(|(_, series)| series.inputs[0].node)
        .collect();
    assert_eq!(series, [copy, both, alone, of_both, other]);
    for (node, period) in [(both, 7), (copy, 7), (of_both, 3), (other, 5)] {
        let settings = settings_of(&host, node);
        assert_eq!(settings.get("period"), Some(&i64::into(period)));
        let resolved = host.resolve_settings(Subject::Node(node)).unwrap();
        assert_eq!(resolved.settings.get("period"), Some(&i64::into(period)));
    }
    assert_eq!(host.graph().descriptions().count(), 8);
    undo(&mut host);
    assert_as_before(&host, &before);
}

#[test]
fn a_panel_makes_no_copy_of_what_it_shows() {
    let (mut host, first, second) = charted("entry-shared-viewed");
    let source = add(&mut host, CATALOG, first);
    let shown = sma(&mut host, second, source, "close", 7);
    draw(&mut host, source, &[first, second]);
    draw(&mut host, shown, &[second]);
    let graph = host.graph_mut();
    // The first chart's panel reads the source for its user, and shows the other chart's average.
    let panel = add_viewer(graph, &[source.output(0), shown.output(0)]);
    graph.connect(source.output(0), panel.input(0)).unwrap();
    let owner = Some(Owner::Chart(first));
    graph.set_owner(panel, owner).unwrap();
    let view = Connection::view(shown.output(0), panel.input(1));
    graph.connect_view(view.from, view.to).unwrap();
    let nodes = graph.descriptions().count();

    let eth = entry("SYM042");
    let opened = host.open_entry(&open(&eth, first, Some(source))).unwrap();
    assert_eq!(opened.dropped, []);
    let graph = host.graph();
    assert_eq!(graph.descriptions().count(), nodes + 1, "only a source");
    let users = Connection::forward(opened.node.output(0), panel.input(0));
    assert_eq!(graph.connections(panel), [users, view]);
}

#[test]
fn a_series_on_both_charts_becomes_two() {
    let (mut host, first, second) = charted("entry-shared-series");
    let source = add(&mut host, CATALOG, first);
    let below = draw(&mut host, source, &[first, second]);
    let window = Series {
        owner: Some(Owner::Window(WindowId(1))),
        ..host.graph().series(below).unwrap().clone()
    };
    let above = host.graph_mut().add_series(window).unwrap();
    let eth = entry("SYM042");
    let opened = host.open_entry(&open(&eth, first, Some(source))).unwrap();
    let series: Vec<(SeriesId, NodeId, Vec<Placement>, Option<Owner>)> = host
        .graph()
        .series_in_order()
        .map(|(id, series)| {
            let from = series.inputs[0].node;
            (id, from, series.placements.clone(), series.owner)
        })
        .collect();
    let [first_owns, second_owns] = [first, second].map(|chart| Some(Owner::Chart(chart)));
    let in_window = Some(Owner::Window(WindowId(1)));
    assert_eq!(
        series,
        [
            (below, source, vec![on(second)], second_owns),
            (SeriesId(2), opened.node, vec![on(first)], first_owns),
            (above, source, vec![on(second)], in_window),
            (SeriesId(3), opened.node, vec![on(first)], first_owns),
        ],
        "each next to the one it came from"
    );
}

#[test]
fn an_entry_that_the_shared_sources_variant_overrides_makes_no_edit() {
    let (mut host, first, second) = charted("entry-shared-refused");
    let source = add(&mut host, CATALOG, first);
    draw(&mut host, source, &[second]);
    let for_symbol = LayerTarget {
        variant: Variant::Symbol("SYM042".into()),
        ..own(source)
    };
    let values = Settings::new().with("symbol", "SYM001");
    host.set_settings_layer(&for_symbol, &values).unwrap();
    // Without a history, nothing could take an edit back.
    host.graph_mut().set_undo_limit(0);
    let before = host.graph().save();
    let eth = entry("SYM042");
    let refused = host
        .open_entry(&open(&eth, first, Some(source)))
        .unwrap_err();
    let EntryError::Stack(StackError::Overridden { field, target }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!((field, target), ("symbol".into(), for_symbol));
    assert_eq!(host.graph().save(), before);
}

#[test]
fn a_node_that_passes_to_another_chart_keeps_its_settings() {
    let (mut host, first, second) = charted("entry-shared-closed");
    let walk = add(&mut host, WALK, first);
    let chart_layer = |chart, period: i64| {
        let target = LayerTarget {
            plugin: SMA.into(),
            scope: TargetScope::Chart(chart),
            variant: Variant::All,
        };
        (target, Settings::new().with("period", period))
    };
    // One indicator holds a layer of its own, and the other reads it from its description.
    let held = sma(&mut host, first, walk, "open", 30);
    let bare = add(&mut host, SMA, first);
    for (chart, period) in [(first, 7), (second, 11)] {
        let (target, values) = chart_layer(chart, period);
        host.set_settings_layer(&target, &values).unwrap();
    }
    let own_layer = LayerTarget {
        plugin: SMA.into(),
        ..own(held)
    };
    let values = Settings::new().with("column", "open");
    host.set_settings_layer(&own_layer, &values).unwrap();
    for node in [held, bare] {
        draw(&mut host, node, &[second]);
    }
    let period = |host: &Host, node| settings_of(host, node).get("period").cloned();
    assert_eq!(period(&host, held), Some(7_i64.into()));

    let removed = host.edit_keeping_settings(|graph| graph.remove_chart(first));
    assert!(removed.is_some());
    // Resolving them again on the second chart changes nothing.
    host.set_chart_timeframe(second, "5m".into()).unwrap();
    for node in [held, bare] {
        assert_eq!(owner(&host, node), Some(Owner::Chart(second)));
        assert_eq!(period(&host, node), Some(7_i64.into()), "{node}");
        let resolved = host.resolve_settings(Subject::Node(node)).unwrap();
        assert_eq!(resolved.settings.get("period"), Some(&7_i64.into()));
    }
    undo(&mut host);
    undo(&mut host);
    assert_eq!(owner(&host, held), Some(Owner::Chart(first)));
    assert_eq!(
        host.settings_layer(&own_layer).unwrap(),
        Some(achart_host::LayerValues::Applied(values)),
        "undoing the timeframe and then the close gives back its layer"
    );
}

#[test]
fn an_entry_on_the_chart_that_doesnt_own_the_source_leaves_the_owner_alone() {
    let (mut host, first, second) = charted("entry-shared-not-owner");
    let source = add(&mut host, CATALOG, first);
    let theirs = draw(&mut host, source, &[second]);
    let eth = entry("SYM042");
    // The first chart owns the source, whether it draws it or not.
    for draws in [false, true] {
        let ours = draws.then(|| draw(&mut host, source, &[first]));
        let before = host.graph().save();
        let opened = host.open_entry(&open(&eth, second, Some(source))).unwrap();
        assert_ne!(opened.node, source);
        assert_eq!(read_by(&host, theirs), opened.node);
        assert_eq!(ours.map(|id| read_by(&host, id)), ours.map(|_| source));
        assert_eq!(owner(&host, source), Some(Owner::Chart(first)));
        assert_eq!(owner(&host, opened.node), Some(Owner::Chart(second)));
        assert_eq!(chart(&host, first), ("BTCUSDT".into(), "1h".into()));
        assert_eq!(chart(&host, second), ("SYM042".into(), "5m".into()));
        undo(&mut host);
        assert_as_before(&host, &before);
    }

    // With the owner linked, nothing draws the old source, so it goes.
    let ours = draw(&mut host, source, &[first]);
    let linked = OpenEntry {
        linked: &[first],
        ..open(&eth, second, Some(source))
    };
    let opened = host.open_entry(&linked).unwrap();
    assert!(host.graph().description(source).is_none());
    for id in [ours, theirs] {
        assert_eq!(read_by(&host, id), opened.node);
    }
}

#[test]
fn a_split_series_keeps_its_settings_on_both_charts() {
    let (mut host, first, second) = charted("entry-shared-series-layers");
    let source = add(&mut host, CATALOG, first);
    let schema = host.schema_of(SMA).unwrap().clone();
    // The graph doesn't mind which plugin a series is of, and this one's settings are plain.
    let settings = schema.defaults().encode().unwrap();
    let series = Series {
        kind: SMA.into(),
        settings,
        settings_version: Some(schema.version),
        inputs: vec![source.output(0)],
        owner: Some(Owner::Chart(first)),
        placements: vec![on(first), on(second)],
    };
    let shared = host.graph_mut().add_series(series).unwrap();
    let target = |scope, variant| LayerTarget {
        plugin: SMA.into(),
        scope,
        variant,
    };
    let own_scope = TargetScope::Series(shared);
    let on_symbol = Variant::Symbol("SYM042".into());
    for (target, values) in [
        (
            target(TargetScope::Chart(first), Variant::All),
            Settings::new().with("period", 7_i64),
        ),
        (
            target(own_scope.clone(), Variant::All),
            Settings::new().with("column", "open"),
        ),
        (
            target(own_scope, on_symbol),
            Settings::new().with("period", 50_i64),
        ),
    ] {
        host.set_settings_layer(&target, &values).unwrap();
    }
    let eth = entry("SYM042");
    host.open_entry(&open(&eth, first, Some(source))).unwrap();
    host.set_chart_timeframe(second, "5m".into()).unwrap();
    let found: Vec<(Option<Owner>, Settings)> = host
        .graph()
        .series_in_order()
        .map(|(_, series)| (series.owner, Settings::decode(&series.settings).unwrap()))
        .collect();
    let [(kept_by, kept), (opened_by, opened)] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(*kept_by, Some(Owner::Chart(second)));
    assert_eq!(*opened_by, Some(Owner::Chart(first)));
    let read = |settings: &Settings| {
        let value = |name| settings.get(name).cloned().unwrap();
        (value("column"), value("period"))
    };
    assert_eq!(read(kept), ("open".into(), 7_i64.into()), "as it was");
    assert_eq!(
        read(opened),
        ("open".into(), 50_i64.into()),
        "its own value for the new symbol"
    );
}

#[test]
fn a_node_that_passes_keeps_a_layer_from_a_newer_version() {
    let (mut host, first, second) = charted("entry-shared-newer");
    let walk = add(&mut host, WALK, first);
    let node = sma(&mut host, first, walk, "open", 30);
    draw(&mut host, node, &[second]);
    let target = LayerTarget {
        plugin: SMA.into(),
        ..own(node)
    };
    let newer = SettingsLayer {
        scope: LayerScope::Node(node),
        version: 99,
        values: Settings::new().with("unknown", true).encode().unwrap(),
    };
    host.graph_mut()
        .set_layer(target.key(), newer.clone())
        .unwrap();
    host.edit_keeping_settings(|graph| graph.remove_chart(first));
    assert_eq!(owner(&host, node), Some(Owner::Chart(second)));
    assert_eq!(host.graph().layer(&target.key()), Some(&newer));
}

#[test]
fn nodes_without_an_owner_follow_only_the_chart_that_draws_them() {
    let (mut host, first, second) = charted("entry-shared-unowned");
    let walk = add(&mut host, WALK, first);
    draw(&mut host, walk, &[second]);
    let [drawn, unseen] = [(); 2].map(|()| {
        let node = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
        let from = walk.output(0);
        host.graph_mut().connect(from, node.input(0)).unwrap();
        node
    });
    draw(&mut host, drawn, &[first]);
    let eth = entry("SYM100");
    let opened = host.open_entry(&open(&eth, first, Some(walk))).unwrap();
    assert_eq!(fed_by(&host, drawn), [opened.node]);
    assert_eq!(fed_by(&host, unseen), [walk]);
}

#[test]
fn an_entry_on_a_source_that_nothing_owns_gives_it_to_the_chart() {
    let (mut host, first, second) = charted("entry-unowned");
    let source = host
        .add_resolved(CATALOG, None, YourDefaults::none())
        .unwrap();
    let ours = draw(&mut host, source, &[first]);
    let before = host.graph().save();
    let eth = entry("SYM042");
    let opened = host.open_entry(&open(&eth, first, Some(source))).unwrap();
    assert_eq!(opened.node, source, "no copy, which would leave it running");
    assert_eq!(read_by(&host, ours), source);
    assert_eq!(owner(&host, source), Some(Owner::Chart(first)));
    assert_eq!(
        settings_of(&host, source).get("symbol"),
        Some(&"SYM042".into())
    );
    undo(&mut host);
    assert_as_before(&host, &before);

    draw(&mut host, source, &[second]);
    let opened = host.open_entry(&open(&eth, first, Some(source))).unwrap();
    assert_ne!(opened.node, source, "the second chart draws it too");
}

#[test]
fn a_feedback_wire_and_a_preset_are_copied_and_a_nodes_node_stays_with_it() {
    let (mut host, first, second) = charted("entry-shared-details");
    let walk = add(&mut host, WALK, first);
    let outer = sma(&mut host, first, walk, "close", 7);
    // The outer indicator owns this one, which reads the source by a feedback wire.
    let inner = add(&mut host, SMA, first);
    let graph = host.graph_mut();
    graph
        .connect_feedback(walk.output(0), inner.input(0))
        .unwrap();
    graph.set_owner(inner, Some(Owner::Node(outer))).unwrap();
    for chart in [first, second] {
        for node in [outer, inner] {
            draw(&mut host, node, &[chart]);
        }
    }
    let preset = achart_host::PresetId::User("mine".into());
    let layer = |node| SettingsLayer {
        scope: LayerScope::Node(node),
        version: host.schema_of(SMA).unwrap().version,
        values: Settings::new().with("period", 7_i64).encode().unwrap(),
    };
    let (key, picked) = (preset.key(SMA, outer), layer(outer));
    host.graph_mut().set_layer(key, picked).unwrap();

    let eth = entry("SYM100");
    let opened = host.open_entry(&open(&eth, first, Some(walk))).unwrap();
    assert_eq!(owner(&host, outer), Some(Owner::Chart(second)));
    assert_eq!(owner(&host, inner), Some(Owner::Node(outer)));
    let copies: Vec<NodeId> = host
        .graph()
        .connections(opened.node)
        .into_iter()
        .map(|wire| wire.to.node)
        .collect();
    let [outer_copy, inner_copy] = copies[..] else {
        panic!("{copies:?}");
    };
    assert_eq!(owner(&host, outer_copy), Some(Owner::Chart(first)));
    assert_eq!(owner(&host, inner_copy), Some(Owner::Node(outer_copy)));
    assert_eq!(host.followed_preset(outer_copy), Some(preset.clone()));
    assert_eq!(host.followed_preset(outer), Some(preset));
    let feedback = Connection::feedback(opened.node.output(0), inner_copy.input(0));
    assert_eq!(host.graph().connections(inner_copy), [feedback]);
}

#[test]
fn an_indicator_read_only_through_another_one_is_copied_too() {
    let (mut host, first, second) = charted("entry-shared-chain");
    let walk = add(&mut host, WALK, first);
    let inner = sma(&mut host, first, walk, "close", 7);
    let middle = sma(&mut host, first, inner, "sma", 5);
    let outer = sma(&mut host, first, middle, "sma", 3);
    draw(&mut host, middle, &[second]);
    draw(&mut host, outer, &[first]);
    let eth = entry("SYM100");
    let opened = host.open_entry(&open(&eth, first, Some(walk))).unwrap();
    // From the outer one, which only the first chart draws, back to the new source.
    let mut read = vec![outer];
    while let [from] = fed_by(&host, read[read.len() - 1])[..] {
        read.push(from);
    }
    let [_, middle_copy, inner_copy, source] = read[..] else {
        panic!("{read:?}");
    };
    assert_eq!(source, opened.node);
    assert_ne!((middle_copy, inner_copy), (middle, inner));
    assert_eq!(fed_by(&host, middle), [inner]);
    assert_eq!(fed_by(&host, inner), [walk]);
}
