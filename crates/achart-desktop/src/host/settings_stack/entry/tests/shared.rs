use achart_core::{AxisId, Graph, PaneId, Placement, SavedGraph};

use super::*;

/// Adds a series that reads `node` on `charts`, owned by the first.
fn draw(host: &mut Host, node: NodeId, charts: &[ChartId]) -> SeriesId {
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

fn add(host: &mut Host, plugin: &str, chart: ChartId) -> NodeId {
    host.add_resolved(plugin, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap()
}

/// An SMA of `column` of `from`, owned by `chart`.
fn sma(host: &mut Host, chart: ChartId, from: NodeId, column: &str, period: i64) -> NodeId {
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
fn read_by(host: &Host, id: SeriesId) -> NodeId {
    host.graph().series(id).unwrap().inputs[0].node
}

fn owner(host: &Host, node: NodeId) -> Option<Owner> {
    host.graph().owner(node)
}

fn fed_by(host: &Host, node: NodeId) -> Vec<NodeId> {
    let wires = host.graph().connections(node).into_iter();
    wires
        .filter(|wire| wire.to.node == node)
        .map(|wire| wire.from.node)
        .collect()
}

/// Asserts that the host's graph holds what `before` did, apart from the history.
fn assert_as_before(host: &Host, before: &SavedGraph) {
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
fn a_chart_that_draws_the_source_of_another_gets_one_of_its_own() {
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
fn an_entry_refused_after_the_split_takes_it_back() {
    let (mut host, first, second) = charted("entry-shared-refused");
    let source = add(&mut host, CATALOG, first);
    draw(&mut host, source, &[second]);
    let for_symbol = LayerTarget {
        variant: Variant::Symbol("SYM042".into()),
        ..own(source)
    };
    let values = Settings::new().with("symbol", "SYM001");
    host.set_settings_layer(&for_symbol, &values).unwrap();
    let before = host.graph().save();
    let eth = entry("SYM042");
    let refused = host
        .open_entry(&open(&eth, first, Some(source)))
        .unwrap_err();
    let EntryError::Stack(StackError::Overridden { field, target }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(field, "symbol");
    assert!(matches!(target.scope, TargetScope::Node(node) if node != source));
    assert_eq!(target.variant, for_symbol.variant, "copied with the source");
    assert_eq!(host.graph().save(), before, "with its history");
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
    let before = host.graph().save();
    for node in [held, bare] {
        draw(&mut host, node, &[second]);
    }
    let period = |host: &Host, node| settings_of(host, node).get("period").cloned();
    assert_eq!(period(&host, held), Some(7_i64.into()));
    assert_eq!(before.nodes.len(), 3);

    let removed = host.passing_on(|graph| graph.remove_chart(first));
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
        "one undo gives back its layer"
    );
}
