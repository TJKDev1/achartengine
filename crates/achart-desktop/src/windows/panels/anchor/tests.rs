use achart_draw::Rect;

use super::cut;

const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn a_control_is_cut_to_the_panel() {
    // The panel's own place in the window doesn't matter here.
    let area = rect(500.0, 600.0, 100.0, 50.0);
    let cases = [
        (
            rect(10.0, 5.0, 20.0, 30.0),
            Some(rect(10.0, 5.0, 20.0, 30.0)),
        ),
        (
            rect(-10.0, -5.0, 20.0, 30.0),
            Some(rect(0.0, 0.0, 10.0, 25.0)),
        ),
        (
            rect(90.0, 40.0, 20.0, 30.0),
            Some(rect(90.0, 40.0, 10.0, 10.0)),
        ),
        (
            rect(-10.0, -10.0, 500.0, 500.0),
            Some(rect(0.0, 0.0, 100.0, 50.0)),
        ),
        (rect(100.0, 10.0, 20.0, 20.0), None),
        (rect(10.0, 50.0, 20.0, 20.0), None),
        (rect(-20.0, 10.0, 20.0, 20.0), None),
        (rect(10.0, -20.0, 20.0, 20.0), None),
        (rect(10.0, 10.0, 0.0, 20.0), None),
        (rect(f32::MAX, 0.0, f32::MAX, 20.0), None),
    ];
    for (control, part) in cases {
        assert_eq!(cut(control, area), part, "{control:?}");
    }
}
