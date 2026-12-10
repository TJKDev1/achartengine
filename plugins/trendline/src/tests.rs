use achart_host_wasmtime::testing::{plugin_node, plugin_tool};
use achart_sdk::core::Timestamp;
use achart_sdk::draw::{Color, Point};
use achart_sdk::tools::{
    ChartPoint, Drag, Drawn, Frame, Look, Part, Tool, ToolError, Trendline, TrendlineState, YScale,
};
use achart_sdk::view::{LinearScale, LogScale, Span, TimeScale};

/// Fuel for each call: the trendline's calls take well under a tenth of it.
const FUEL: u64 = 10_000_000;

/// Frames on a linear and a log y scale, one with the time running right to left.
fn frames() -> [Frame; 3] {
    let day = 86_400_000_000_000;
    let time = TimeScale::new(Timestamp(0), Timestamp(30 * day), Span::new(0.0, 800.0)).unwrap();
    let reversed = TimeScale::new(Timestamp(-day), Timestamp(day), Span::new(640.0, 10.0)).unwrap();
    let linear = LinearScale::new(Span::new(90.0, 110.5), Span::new(400.0, 0.0)).unwrap();
    let log = LogScale::new(Span::new(1.0, 50_000.0), Span::new(600.0, 20.0)).unwrap();
    [
        Frame {
            time,
            value: YScale::Linear(linear),
        },
        Frame {
            time,
            value: YScale::Log(log),
        },
        Frame {
            time: reversed,
            value: YScale::Linear(linear),
        },
    ]
}

/// Lines with and without a colour of their own.
fn lines() -> [TrendlineState; 2] {
    let start = ChartPoint {
        time: Timestamp(3_600_000_000_123),
        value: 97.125,
    };
    let end = ChartPoint {
        time: Timestamp(1_900_000_000_000_000),
        value: 104.0,
    };
    [
        TrendlineState {
            start,
            end,
            color: None,
        },
        TrendlineState {
            start: end,
            end: start,
            color: Some(Color {
                r: 1,
                g: 2,
                b: 3,
                a: 128,
            }),
        },
    ]
}

fn plugin() -> impl Tool {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    plugin_tool(&wasm, FUEL).unwrap()
}

/// `drawn` as text, which writes each float in full and tells 0.0 from -0.0, as `==` doesn't.
fn exact_text(drawn: &Drawn) -> String {
    format!("{drawn:?}")
}

#[test]
fn the_plugin_is_a_tool_named_by_its_id() {
    assert_eq!(plugin().kind(), "achart.trendline");
}

#[test]
fn the_plugin_isnt_a_node() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let error = plugin_node(&wasm, &[], FUEL).unwrap_err();
    assert_eq!(
        error.message,
        "`achart.trendline` is a tool plugin; run it with `plugin_tool`"
    );
}

#[test]
fn create_makes_the_same_state_as_the_native_trendline() {
    let plugin = plugin();
    for (index, frame) in frames().iter().enumerate() {
        for at in [
            Point::new(0.0, 0.0),
            Point::new(123.45, 67.8),
            Point::new(-30.0, 900.25),
        ] {
            assert_eq!(
                plugin.create(at, frame),
                Trendline.create(at, frame),
                "frame {index}, at {at:?}"
            );
        }
    }
}

#[test]
fn drag_makes_the_same_state_as_the_native_trendline() {
    let plugin = plugin();
    let parts = [
        Part::Body,
        Part::Handle(0),
        Part::Handle(1),
        Part::Handle(2),
    ];
    for (index, frame) in frames().iter().enumerate() {
        for line in lines() {
            let state = line.encode();
            for part in parts {
                let drag = Drag {
                    part,
                    from: Point::new(100.5, 200.0),
                    to: Point::new(-17.25, 333.0),
                };
                // The plugin's error crosses the ABI as its message.
                let native = Trendline
                    .drag(&state, drag, frame)
                    .map_err(|error| ToolError::Plugin(error.to_string()));
                assert_eq!(
                    plugin.drag(&state, drag, frame),
                    native,
                    "frame {index}, {part:?}"
                );
            }
        }
    }
}

#[test]
fn draw_draws_what_the_native_trendline_draws_to_the_bit() {
    let plugin = plugin();
    for (index, frame) in frames().iter().enumerate() {
        for line in lines() {
            let state = line.encode();
            for look in [Look::Plain, Look::Selected] {
                let native = Trendline.draw(&state, frame, look).unwrap();
                let from_plugin = plugin.draw(&state, frame, look).unwrap();
                assert_eq!(
                    exact_text(&from_plugin),
                    exact_text(&native),
                    "frame {index}, {line:?}, {look:?}"
                );
                assert!(!native.commands.is_empty(), "the line draws something");
            }
        }
    }
}

#[test]
fn a_state_that_isnt_a_trendlines_fails_in_both() {
    let plugin = plugin();
    let frame = &frames()[0];
    let native = Trendline.draw(&[0x93], frame, Look::Plain).unwrap_err();
    assert_eq!(
        plugin.draw(&[0x93], frame, Look::Plain),
        Err(ToolError::Plugin(native.to_string()))
    );
    // A refusal leaves the tool working.
    let state = lines()[0].encode();
    assert_eq!(
        plugin.draw(&state, frame, Look::Plain),
        Trendline.draw(&state, frame, Look::Plain)
    );
}
