use std::path::Path;
use std::sync::Arc;

use achart_chart::{Size, testing};
use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Input, LicenceRule, Node, NodeDescription,
    NodeError, Owner, Schema, Timestamp,
};
use achart_dev_channel::{ErrorKind, Json};
use achart_view::{Area, Span};

use super::super::AppView;
use super::super::tests::{args, ask_with, get, opened, text};
use super::{Args, Export, Frame, export_nodes, logical_axis};
use crate::{NewChart, Windows};
use achart_draw::theme::Theme;
use achart_view::{Chart, ChartRange, PaneLayout};

#[test]
fn export_shares_the_desktop_fonts_at_its_own_scale() {
    let (host, _channel) = opened("dev-export-fonts");
    let measure = host.export_measurer(2.5, &Theme::default()).unwrap();
    assert!(Arc::ptr_eq(&measure.fonts(), host.fonts().unwrap()));
    assert_eq!(measure.scale_factor().to_bits(), 2.5_f64.to_bits());
}

#[test]
fn logical_size_and_scale_default_independently() {
    let area = Area {
        x: Span::new(50.0, 250.0),
        y: Span::new(10.0, 111.0),
    };
    let defaults = Args::of(None).unwrap();
    let split = Area {
        x: Span::new(0.5, 151.0),
        ..area
    };
    let scaled = Frame::new(&defaults, Some(split), 2.0).unwrap();
    assert_eq!(scaled.pixels, Size::new(301, 202));
    let frame = Frame::new(&defaults, Some(area), 1.5).unwrap();
    assert_eq!(frame.logical, Size::new(200, 101).area());
    assert_eq!(frame.pixels, Size::new(300, 152));
    assert_eq!(
        Frame::new(&defaults, None, 1.0).unwrap_err().kind,
        ErrorKind::BadRequest
    );
    let request = args(r#"{"width":4096,"height":4096,"scale":2}"#);
    let frame = Frame::new(&Args::of(Some(&request)).unwrap(), None, 1.0).unwrap();
    assert_eq!(frame.pixels, Size::new(8192, 8192));
}

#[test]
fn readback_limit_pads_each_device_row() {
    let defaults = Args::of(None).unwrap();
    for (width, bytes) in [(64, 768), (65, 1536)] {
        let frame = Frame::new(&defaults, Some(Size::new(width, 3).area()), 1.0).unwrap();
        assert_eq!(frame.readback_limit(), bytes);
    }
    let scaled = Frame::new(&defaults, Some(Size::new(4096, 4096).area()), 2.0).unwrap();
    assert_eq!(scaled.readback_limit(), 268_435_456);
}

#[test]
fn logical_axis_rejects_zero_before_scaling() {
    let request = args(r#"{"width":0,"height":1}"#);
    let args = Args::of(Some(&request)).unwrap();
    let last = Some(Span::new(0.0, 100.0));
    assert_eq!(
        logical_axis(&args, "width", last).unwrap_err().kind,
        ErrorKind::BadRequest
    );
    assert_eq!(
        logical_axis(&args, "height", last).unwrap(),
        Span::new(0.0, 1.0)
    );
}

#[test]
fn rejects_bad_sizes_before_allocating() {
    for case in [
        r#"{"width":0}"#,
        r#"{"height":-1}"#,
        r#"{"width":1.5}"#,
        r#"{"scale":"2"}"#,
        r#"{"scale":0}"#,
        r#"{"scale":-2}"#,
        r#"{"scale":1e999}"#,
        r#"{"scale":1e-310}"#,
        r#"{"scale":0.001}"#,
        r#"{"scale":1e308}"#,
        r#"{"width":8193,"height":8192}"#,
    ] {
        let request = args(case);
        let frame = Frame::new(
            &Args::of(Some(&request)).unwrap(),
            Some(Size::new(100, 100).area()),
            1.0,
        );
        assert_eq!(frame.unwrap_err().kind, ErrorKind::BadRequest, "{case}");
    }
}

#[derive(Debug)]
struct Feed(Dataset);

impl Node for Feed {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![self.0.schema()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(self.0.clone())]])
    }
}

#[test]
fn checks_secondary_inputs_by_placement_and_hashes_each_node_once() {
    for export in [LicenceRule::Allowed, LicenceRule::Forbidden] {
        let (mut graph, first) = testing::graph(3, true).unwrap();
        let (id, _) = testing::chart(&mut graph, first, &["close"]).unwrap();
        let (owner, _) = testing::chart(&mut graph, first, &[]).unwrap();
        let mut column = Column::new("x", ColumnValues::F64(vec![1.0]));
        column.meta.licence.export = export;
        column.meta.licence.redistribute = LicenceRule::Forbidden;
        let feed = Feed(Dataset::new(vec![column], None).unwrap());
        let second = graph.add_node(
            Box::new(feed),
            NodeDescription {
                kind: "feed".into(),
                settings: Vec::new(),
                settings_version: 1,
            },
        );
        let mut line = testing::line(first, "close", id);
        line.owner = Some(Owner::Chart(owner));
        line.inputs.push(second.output(0));
        graph.add_series(line).unwrap();
        assert_eq!(
            export_nodes(&graph, id).unwrap_err().kind,
            ErrorKind::Licence,
            "no dataset yet"
        );
        graph.step(Timestamp(2)).unwrap();
        assert!(export_nodes(&graph, owner).unwrap().is_empty());
        let nodes = export_nodes(&graph, id);
        if export == LicenceRule::Forbidden {
            assert_eq!(nodes.unwrap_err().kind, ErrorKind::Licence);
        } else {
            assert_eq!(nodes.unwrap(), [first, second]);
        }
    }
}

#[test]
fn worker_writes_private_rgba_and_removes_incomplete_files() {
    let (_host, channel) = opened("dev-png");
    let out = channel.folder().join("out");
    let export = || Export {
        permit: Arc::new(()),
        folder: channel.folder().to_owned(),
        step: args("42"),
        nodes: Json::Array(vec![]),
        frame: Frame {
            logical: Size::new(1, 1).area(),
            pixels: Size::new(2, 2),
            scale: 2.0,
        },
    };
    assert_eq!(export().write(&[]).unwrap_err().kind, ErrorKind::Failed);
    assert_eq!(out.read_dir().unwrap().count(), 0);
    let rgba = [1, 2, 3, 255, 4, 5, 6, 0, 7, 8, 9, 10, 11, 12, 13, 14];
    let answer = export().write(&rgba).unwrap();
    assert_eq!(get(&answer, "step"), &args("42"));
    assert_eq!(get(&answer, "width"), &args("2"));
    assert_eq!(get(&answer, "height"), &args("2"));
    let path = Path::new(text(get(&answer, "path")));
    assert_eq!(path.parent(), Some(out.as_path()));
    assert_eq!(path.extension().unwrap(), "png");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut decoded = [0; 16];
    let info = reader.next_frame(&mut decoded).unwrap();
    assert_eq!((info.width, info.height), (2, 2));
    assert_eq!(decoded, rgba);
}

#[test]
fn an_undrawn_chart_checks_licences_and_capacity_before_the_gpu() {
    let (mut host, channel) = opened("dev-draw");
    let mut windows = Windows::new(host.bus());
    let new = NewChart {
        view: achart_chart::ChartView::new(),
        chart: Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        },
        symbol: String::new(),
        timeframe: String::new(),
    };
    let (key, id) = windows.open(&mut host, new).unwrap();
    let source = testing::rows(host.graph_mut(), vec![1]).unwrap();
    host.graph_mut()
        .add_series(testing::line(source, "close", id))
        .unwrap();
    let theme = Theme::default();
    let app = AppView {
        layout: Some(&windows),
        display: Some(&|_| Some((2.0, &theme))),
        ..AppView::default()
    };
    let query = |extra: &str| {
        args(&format!(
            r#"{{"window":{},"chart":{}{extra}}}"#,
            key.0, id.0
        ))
    };
    let ask = |host: &mut super::Host, extra: &str| {
        ask_with(host, "render.chart", Some(query(extra)), &app)
            .unwrap_err()
            .kind
    };
    assert_eq!(ask(&mut host, ""), ErrorKind::BadRequest);
    let dimensions = r#","width":320,"height":200"#;
    let active = Arc::new(());
    host.dev.as_mut().unwrap().rendering = Arc::downgrade(&active);
    assert_eq!(ask(&mut host, dimensions), ErrorKind::Busy);
    drop(active);
    assert_eq!(ask(&mut host, dimensions), ErrorKind::Licence);
    host.step(Timestamp(42)).unwrap();
    assert_eq!(
        ask(&mut host, dimensions),
        ErrorKind::Failed,
        "only the GPU is missing"
    );
    assert_eq!(channel.folder().join("out").read_dir().unwrap().count(), 0);
}
