use achart_sdk::core::{Column, ColumnValues, Dataset, StrValues, Timestamp, Validity};

use super::{Part, Template};

fn rows() -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2)]),
            ),
            Column::new("quantity", ColumnValues::F64(vec![1.5, -2.0])),
            Column::new("count", ColumnValues::I64(vec![3, 4])),
            Column::new("live", ColumnValues::Bool(vec![false, true])),
            Column::new(
                "symbol",
                ColumnValues::Str(StrValues::from_strs(["BTC", "ETH"]).unwrap()),
            ),
            Column::with_validity(
                "price",
                ColumnValues::F64(vec![10.0, 0.0]),
                Validity::from_bools([true, false]),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn parse_splits_text_and_columns() {
    let template = Template::parse("bought {quantity} at {price}!").unwrap();
    assert_eq!(
        template.parts,
        [
            Part::Text("bought ".into()),
            Part::Column("quantity".into()),
            Part::Text(" at ".into()),
            Part::Column("price".into()),
            Part::Text("!".into()),
        ]
    );
    assert_eq!(Template::parse("").unwrap().parts, []);
    assert_eq!(
        Template::parse("{a}{b}").unwrap().parts,
        [Part::Column("a".into()), Part::Column("b".into())]
    );
}

#[test]
fn parse_refuses_unmatched_braces_and_empty_names() {
    for (text, error) in [
        ("bought {quantity", "a `{` without a `}`"),
        ("bought }", "a `}` without a `{`"),
        ("{}", "must have a column's name"),
        ("{a{b}", "must have a column's name"),
        ("{{a}", "a `}` without a `{`"),
    ] {
        let Err(message) = Template::parse(text) else {
            panic!("{text:?} parsed");
        };
        assert!(message.contains(error), "{message:?} for {text:?}");
    }
}

#[test]
fn render_writes_each_type_of_value() {
    let template = Template::parse("{symbol} {quantity} {count} {live} {time} {price}").unwrap();
    let rows = rows();
    assert_eq!(template.render(&rows, 0).unwrap(), "BTC 1.5 3 false 1 10");
    assert_eq!(
        template.render(&rows, 1).unwrap(),
        "ETH -2 4 true 2 -",
        "a missing price shows -"
    );
}

#[test]
fn render_names_a_missing_column() {
    let template = Template::parse("{volume}").unwrap();
    assert_eq!(
        template.render(&rows(), 0),
        Err("the input has no column `volume`".into())
    );
}

#[test]
fn doubled_braces_write_braces() {
    let template = Template::parse("{{\"qty\": {quantity}}}").unwrap();
    assert_eq!(
        template.parts,
        [
            Part::Text("{\"qty\": ".into()),
            Part::Column("quantity".into()),
            Part::Text("}".into()),
        ]
    );
    assert_eq!(template.render(&rows(), 0).unwrap(), "{\"qty\": 1.5}");
    assert_eq!(
        Template::parse("{{}}").unwrap().parts,
        [Part::Text("{}".into())]
    );
}
