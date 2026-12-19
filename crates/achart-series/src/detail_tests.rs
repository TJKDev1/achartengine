//! Differential tests proving block-accelerated drawing in [`Line`], [`Area`], [`Baseline`] and
//! [`Histogram`] produces bit-identical commands and hit shapes to row-by-row scans (#293).

use achart_core::{BLOCK_SIZE, Column, ColumnValues, Dataset, Timestamp, Validity};
use achart_draw::{Command, Point, Rect};
use achart_view::{Frame, LinearScale, LogScale, Shape, Span, TimeScale, XScale, YScale};
use alloc::vec;
use alloc::vec::Vec;

use crate::histogram::histogram_drawn;
use crate::line::{DrawableScale, polylines, runs, segment_shapes};
use crate::{
    Area, AreaStyle, Baseline, BaselineStyle, Drawn, Histogram, HistogramColors, HistogramStyle,
    Line, RowShape, Series, area, baseline,
};

fn pt_bits(p: Point) -> [u32; 2] {
    [p.x.to_bits(), p.y.to_bits()]
}

fn rect_bits(r: Rect) -> [u32; 4] {
    [
        r.x.to_bits(),
        r.y.to_bits(),
        r.width.to_bits(),
        r.height.to_bits(),
    ]
}

fn assert_cmd_bits(a: &Command, b: &Command, ctx: &str) {
    assert_eq!(a, b, "{ctx}: command eq");
    match (a, b) {
        (Command::FillRects { rects: ra, .. }, Command::FillRects { rects: rb, .. })
        | (Command::StrokeRects { rects: ra, .. }, Command::StrokeRects { rects: rb, .. }) => {
            let bits_a: Vec<_> = ra.iter().copied().map(rect_bits).collect();
            let bits_b: Vec<_> = rb.iter().copied().map(rect_bits).collect();
            assert_eq!(bits_a, bits_b, "{ctx}: rect bits");
        }
        (
            Command::FillTriangles { triangles: ta, .. },
            Command::FillTriangles { triangles: tb, .. },
        ) => {
            let bits_a: Vec<_> = ta.iter().map(|t| t.map(pt_bits)).collect();
            let bits_b: Vec<_> = tb.iter().map(|t| t.map(pt_bits)).collect();
            assert_eq!(bits_a, bits_b, "{ctx}: triangle bits");
        }
        (Command::Segments { segments: sa, .. }, Command::Segments { segments: sb, .. }) => {
            let bits_a: Vec<_> = sa.iter().map(|s| s.map(pt_bits)).collect();
            let bits_b: Vec<_> = sb.iter().map(|s| s.map(pt_bits)).collect();
            assert_eq!(bits_a, bits_b, "{ctx}: segment bits");
        }
        (Command::Polyline { points: pa, .. }, Command::Polyline { points: pb, .. }) => {
            let bits_a: Vec<_> = pa.iter().copied().map(pt_bits).collect();
            let bits_b: Vec<_> = pb.iter().copied().map(pt_bits).collect();
            assert_eq!(bits_a, bits_b, "{ctx}: polyline bits");
        }
        (
            Command::FillRects { .. }
            | Command::StrokeRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. },
            Command::FillRects { .. }
            | Command::StrokeRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. },
        ) => {}
    }
}

fn assert_shape_bits(a: &RowShape, b: &RowShape, ctx: &str) {
    assert_eq!(a.row, b.row, "{ctx}: shape row");
    match (a.shape, b.shape) {
        (Shape::Segment(sa), Shape::Segment(sb)) => {
            assert_eq!(
                sa.map(pt_bits),
                sb.map(pt_bits),
                "{ctx}: segment shape bits"
            );
        }
        (Shape::Rect(ra), Shape::Rect(rb)) => {
            assert_eq!(rect_bits(ra), rect_bits(rb), "{ctx}: rect shape bits");
        }
        (
            Shape::Disc {
                center: ca,
                radius: ra,
            },
            Shape::Disc {
                center: cb,
                radius: rb,
            },
        ) => {
            assert_eq!(
                (pt_bits(ca), ra.to_bits()),
                (pt_bits(cb), rb.to_bits()),
                "{ctx}: disc shape bits"
            );
        }
        (
            Shape::Disc { .. } | Shape::Segment(_) | Shape::Rect(_),
            Shape::Disc { .. } | Shape::Segment(_) | Shape::Rect(_),
        ) => {
            assert_eq!(a.shape, b.shape, "{ctx}: shape variant mismatch");
        }
    }
}

fn assert_bit_identical(actual: &Drawn, expected: &Drawn, context: &str) {
    assert_eq!(
        actual.commands.len(),
        expected.commands.len(),
        "{context}: command count"
    );
    for (a, b) in actual.commands.iter().zip(&expected.commands) {
        assert_cmd_bits(a, b, context);
    }
    assert_eq!(
        actual.shapes.len(),
        expected.shapes.len(),
        "{context}: shape count"
    );
    for (a, b) in actual.shapes.iter().zip(&expected.shapes) {
        assert_shape_bits(a, b, context);
    }
}

fn reference_line(dataset: &Dataset, frame: &Frame) -> Drawn {
    let r = runs(dataset, "close", &frame.x, &frame.y).unwrap();
    Drawn {
        commands: polylines(&r, Line::STROKE),
        shapes: segment_shapes(&r),
    }
}

fn reference_area(dataset: &Dataset, frame: &Frame, base: f64) -> Drawn {
    let style = AreaStyle {
        base,
        ..AreaStyle::default()
    };
    let r = runs(dataset, "close", &frame.x, &frame.y).unwrap();
    Drawn {
        commands: area(dataset, "close", &frame.x, &frame.y, style).unwrap(),
        shapes: segment_shapes(&r),
    }
}

fn reference_baseline(dataset: &Dataset, frame: &Frame, base: f64) -> Drawn {
    let style = BaselineStyle {
        base,
        ..BaselineStyle::default()
    };
    let r = runs(dataset, "close", &frame.x, &frame.y).unwrap();
    Drawn {
        commands: baseline(dataset, "close", &frame.x, &frame.y, style).unwrap(),
        shapes: segment_shapes(&r),
    }
}

fn reference_histogram(dataset: &Dataset, frame: &Frame, mode: &str, base: f64) -> Drawn {
    let colors = match mode {
        "by-sign" => HistogramColors::BySign {
            above: achart_draw::theme::ColorToken::Up.into(),
            below: achart_draw::theme::ColorToken::Down.into(),
        },
        "by-bar" => HistogramColors::ByBar {
            up: achart_draw::theme::ColorToken::VolumeUp.into(),
            down: achart_draw::theme::ColorToken::VolumeDown.into(),
        },
        _ => HistogramStyle::default().colors,
    };
    let style = HistogramStyle {
        colors,
        base,
        ..HistogramStyle::default()
    };
    let mut shapes = Vec::new();
    let commands = histogram_drawn(
        dataset,
        "volume",
        &frame.x,
        &DrawableScale::new(&frame.y),
        style,
        Some(&mut shapes),
    )
    .unwrap();
    Drawn { commands, shapes }
}

fn check_all_series(dataset: &Dataset, frame: &Frame, base: f64, label: &str) {
    let got_line = Line
        .draw(&Line::SETTINGS.defaults(), &[dataset], frame)
        .unwrap();
    assert_bit_identical(
        &got_line,
        &reference_line(dataset, frame),
        &alloc::format!("{label} line"),
    );

    let area_settings = Area::SETTINGS.defaults().with("base", base);
    let got_area = Area.draw(&area_settings, &[dataset], frame).unwrap();
    assert_bit_identical(
        &got_area,
        &reference_area(dataset, frame, base),
        &alloc::format!("{label} area"),
    );

    let baseline_settings = Baseline::SETTINGS.defaults().with("base", base);
    let got_baseline = Baseline
        .draw(&baseline_settings, &[dataset], frame)
        .unwrap();
    assert_bit_identical(
        &got_baseline,
        &reference_baseline(dataset, frame, base),
        &alloc::format!("{label} baseline"),
    );

    for mode in ["one", "by-sign", "by-bar"] {
        let hist_settings = Histogram::SETTINGS
            .defaults()
            .with("colors", mode)
            .with("base", base);
        let got_hist = Histogram.draw(&hist_settings, &[dataset], frame).unwrap();
        assert_bit_identical(
            &got_hist,
            &reference_histogram(dataset, frame, mode, base),
            &alloc::format!("{label} histogram/{mode}"),
        );
    }
}

fn make_dataset(times: &[i64], cols: [&[f64]; 3], missing: [&[usize]; 3]) -> Dataset {
    let build_col = |name: &str, values: &[f64], miss: &[usize]| {
        if miss.is_empty() {
            Column::new(name, ColumnValues::F64(values.to_vec()))
        } else {
            let mut bits = vec![true; values.len()];
            for &row in miss {
                if row < bits.len() {
                    bits[row] = false;
                }
            }
            Column::with_validity(
                name,
                ColumnValues::F64(values.to_vec()),
                Validity::from_bools(bits),
            )
        }
    };
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            build_col("open", cols[0], missing[0]),
            build_col("close", cols[1], missing[1]),
            build_col("volume", cols[2], missing[2]),
        ],
        Some("time"),
    )
    .unwrap()
}

fn frames_for(max_time: i64) -> Vec<(&'static str, Frame, f64)> {
    let end = max_time.max(10);
    let lin =
        YScale::Linear(LinearScale::new(Span::new(-50.0, 200.0), Span::new(200.0, 0.0)).unwrap());
    let log = YScale::Log(LogScale::new(Span::new(0.1, 200.0), Span::new(200.0, 0.0)).unwrap());
    let mut out = Vec::new();
    for (x_name, pixels) in [
        ("wide-sub-block", 25.0),
        ("exact-block", f64::from(u32::try_from(end).unwrap()) / 64.0),
        ("narrow-multi-block", 3.0),
        ("unaligned", 7.3),
    ] {
        let px = pixels.max(1.0);
        let x =
            XScale::Time(TimeScale::new(Timestamp(0), Timestamp(end), Span::new(0.0, px)).unwrap());
        out.push((
            x_name,
            Frame {
                x: x.clone(),
                y: lin,
            },
            10.0,
        ));
        out.push((x_name, Frame { x, y: log }, 10.0));
    }
    out
}

#[test]
fn block_paths_are_bit_identical_across_boundary_lengths_and_scales() {
    for len in [
        0,
        1,
        BLOCK_SIZE - 1,
        BLOCK_SIZE,
        BLOCK_SIZE + 1,
        BLOCK_SIZE * 2 - 1,
        BLOCK_SIZE * 2,
        BLOCK_SIZE * 2 + 1,
        BLOCK_SIZE * 4 + 13,
    ] {
        let times: Vec<i64> = (0..len).map(|i| i64::try_from(i).unwrap()).collect();
        let open: Vec<f64> = (0..len)
            .map(|i| f64::from(u32::try_from((i * 7) % 23 + 1).unwrap()))
            .collect();
        let close: Vec<f64> = (0..len)
            .map(|i| f64::from(u32::try_from((i * 11) % 19 + 1).unwrap()))
            .collect();
        let volume: Vec<f64> = (0..len)
            .map(|i| f64::from(u32::try_from((i * 5) % 29).unwrap()) - 5.0)
            .collect();
        let ds = make_dataset(&times, [&open, &close, &volume], [&[], &[], &[]]);
        for (name, frame, base) in frames_for(i64::try_from(len).unwrap()) {
            check_all_series(&ds, &frame, base, &alloc::format!("len={len} {name}"));
        }
    }
}

#[test]
fn block_paths_are_bit_identical_with_special_floats_gaps_and_out_of_safe_range() {
    let len = BLOCK_SIZE * 4 + 7;
    let times: Vec<i64> = (0..len).map(|i| i64::try_from(i * 3).unwrap()).collect();
    let mut open: Vec<f64> = (0..len)
        .map(|i| f64::from(u32::try_from((i * 13) % 31 + 2).unwrap()))
        .collect();
    let mut close: Vec<f64> = (0..len)
        .map(|i| f64::from(u32::try_from((i * 17) % 29 + 2).unwrap()))
        .collect();
    let mut volume: Vec<f64> = (0..len)
        .map(|i| f64::from(u32::try_from((i * 19) % 37).unwrap()) - 10.0)
        .collect();

    close[1] = -0.0;
    close[2] = 0.0;
    close[3] = f64::from_bits(1);
    close[4] = -f64::from_bits(1);
    volume[5] = -0.0;
    volume[6] = 0.0;
    volume[7] = f64::from_bits(1);
    close[BLOCK_SIZE + 5] = f64::NAN;
    close[BLOCK_SIZE + 12] = f64::INFINITY;
    close[BLOCK_SIZE + 18] = f64::NEG_INFINITY;
    open[BLOCK_SIZE + 25] = f64::NAN;
    volume[BLOCK_SIZE + 30] = f64::NAN;
    close[BLOCK_SIZE * 3 + 4] = 1e15;
    close[BLOCK_SIZE * 3 + 5] = -1e15;
    close[BLOCK_SIZE * 3 + 6] = 1e20;
    volume[BLOCK_SIZE * 3 + 8] = 1e15;
    volume[BLOCK_SIZE * 3 + 9] = -1e20;

    let ds = make_dataset(
        &times,
        [&open, &close, &volume],
        [
            &[BLOCK_SIZE * 3 + 12],
            &[BLOCK_SIZE * 3 + 14],
            &[BLOCK_SIZE * 3 + 16],
        ],
    );
    let max_t = *times.last().unwrap();
    for (name, frame, base) in frames_for(max_t) {
        check_all_series(&ds, &frame, base, &alloc::format!("special {name}"));
    }
}

fn synthetic_series_dataset(from: i64, count: usize, bias: f64) -> Dataset {
    let times: Vec<i64> = (0..count)
        .map(|i| from + i64::try_from(i * 10).unwrap())
        .collect();
    let open: Vec<f64> = (0..count)
        .map(|i| bias + f64::from(u32::try_from((i * 3) % 15 + 1).unwrap()))
        .collect();
    let close: Vec<f64> = (0..count)
        .map(|i| bias + f64::from(u32::try_from((i * 7) % 15 + 1).unwrap()))
        .collect();
    let volume: Vec<f64> = (0..count)
        .map(|i| f64::from(u32::try_from((i * 5) % 21).unwrap()) - 8.0 + bias)
        .collect();
    make_dataset(&times, [&open, &close, &volume], [&[], &[], &[]])
}

fn check_edited_dataset(ds: &Dataset, step: &str) {
    let ColumnValues::Timestamp(times) = &ds.key().unwrap().values else {
        panic!("time key");
    };
    let lo = times.first().map_or(0, |t| t.0);
    let hi = times.last().map_or(10, |t| t.0);
    let x =
        XScale::Time(TimeScale::new(Timestamp(lo), Timestamp(hi), Span::new(0.0, 5.0)).unwrap());
    let lin =
        YScale::Linear(LinearScale::new(Span::new(-50.0, 150.0), Span::new(100.0, 0.0)).unwrap());
    let log = YScale::Log(LogScale::new(Span::new(0.5, 150.0), Span::new(100.0, 0.0)).unwrap());
    check_all_series(
        ds,
        &Frame {
            x: x.clone(),
            y: lin,
        },
        5.0,
        &alloc::format!("{step} lin"),
    );
    check_all_series(ds, &Frame { x, y: log }, 5.0, &alloc::format!("{step} log"));
}

#[test]
fn block_paths_stay_bit_identical_across_append_update_revise_and_reset() {
    let n = BLOCK_SIZE * 2 + 5;
    let mut ds = synthetic_series_dataset(1_000, n, 10.0);
    check_edited_dataset(&ds, "initial");

    let next_t = 1_000 + i64::try_from(n * 10).unwrap();
    ds.append(&synthetic_series_dataset(next_t, BLOCK_SIZE + 2, 20.0))
        .unwrap();
    check_edited_dataset(&ds, "append");

    let last_t = 1_000 + i64::try_from((ds.row_count() - 1) * 10).unwrap();
    ds.update_last(&synthetic_series_dataset(last_t, 1, 95.0))
        .unwrap();
    check_edited_dataset(&ds, "update_last");

    let (ps, pe) = (BLOCK_SIZE - 2, BLOCK_SIZE + 3);
    let patch_t: Vec<i64> = (ps..pe)
        .map(|r| 1_000 + i64::try_from(r * 10).unwrap())
        .collect();
    let nan_patch = make_dataset(
        &patch_t,
        [
            &[10.0, 10.0, f64::NAN, 10.0, 10.0],
            &[12.0, f64::NAN, 15.0, 18.0, 20.0],
            &[5.0, 6.0, 7.0, f64::NAN, 9.0],
        ],
        [&[], &[], &[]],
    );
    ds.replace(ps..pe, &nan_patch).unwrap();
    check_edited_dataset(&ds, "in-place revise with NaN");

    let clean_patch = synthetic_series_dataset(1_000 + i64::try_from(ps * 10).unwrap(), 5, 30.0);
    ds.replace(ps..pe, &clean_patch).unwrap();
    check_edited_dataset(&ds, "in-place revise cleared");

    ds.replace(0..0, &synthetic_series_dataset(0, 40, 15.0))
        .unwrap();
    check_edited_dataset(&ds, "growing revise");

    let empty = ds.copy_rows(0..0).unwrap();
    ds.replace(20..95, &empty).unwrap();
    check_edited_dataset(&ds, "shrinking revise");

    ds = synthetic_series_dataset(0, BLOCK_SIZE - 3, 5.0);
    check_edited_dataset(&ds, "reset below block");
}

#[test]
fn histogram_by_bar_rejects_blocks_with_only_open_or_only_close_nan() {
    let len = BLOCK_SIZE * 2;
    let times: Vec<i64> = (0..len).map(|i| i64::try_from(i).unwrap()).collect();
    let mut open = vec![10.0; len];
    let mut close = vec![12.0; len];
    let mut volume = vec![5.0; len];
    // Tallest bar in block 0 has NaN open; tallest bar in block 1 has NaN close.
    open[10] = f64::NAN;
    volume[10] = 100.0;
    close[BLOCK_SIZE + 10] = f64::NAN;
    volume[BLOCK_SIZE + 10] = 100.0;
    let ds = make_dataset(&times, [&open, &close, &volume], [&[], &[], &[]]);
    for (name, frame, base) in frames_for(i64::try_from(len).unwrap()) {
        check_all_series(&ds, &frame, base, &alloc::format!("by-bar-nan {name}"));
    }
}
