use achart_chart::Part;

use super::InspectQuery;

/// The point falls between the candles to the background, so the hit test walks every command
/// of the list: the slowest query on the chart.
#[test]
fn the_query_walks_down_to_the_background() {
    let mut query =
        InspectQuery::new(crate::THOUSAND).unwrap_or_else(|error| panic!("setting up: {error}"));
    let found = query.run().unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(found.part, Part::Background);
}
