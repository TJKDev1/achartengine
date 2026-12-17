use achart_sdk::Settings;
use achart_sdk::core::{ColumnSpec, ColumnType, Node};

use crate::bar_replay;

#[test]
fn bar_replay_requires_a_close_column() {
    let replay = bar_replay(&Settings::new()).unwrap();
    let inputs = replay.inputs();
    assert_eq!(inputs.len(), 1, "one input port");
    assert_eq!(
        inputs[0].columns,
        vec![ColumnSpec::new("close", ColumnType::F64)],
        "requires close: f64"
    );
}
