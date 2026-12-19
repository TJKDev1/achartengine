//! Runs a random walk through an SMA and two EMAs into lines. It also draws the walk as an area,
//! a baseline and a histogram, and checks all of these against hashes written down from an
//! earlier run (DESIGN §7). `achart-market-series` draws the same walk as candles, OHLC bars,
//! markers and a volume profile.
//!
//! CI runs this on Linux, Windows, macOS and as wasm32 under wasmtime, so every platform has
//! to give the same bits. A change that means to alter these outputs, such as a new formula
//! in the walk, updates the hashes; the failure message prints the new ones.

use crate::{
    AreaStyle, BaselineStyle, HistogramColors, HistogramStyle, ValueScale, area, baseline,
    histogram, line,
};
use achart_core::NodeDescription;
use achart_core::{Graph, NodeId, Timestamp};
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Color, Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};
use achart_indicators::{Ema, Sma};
use achart_sources::RandomWalk;
use achart_view::{LinearScale, LogScale, Span, TimeScale, XScale};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// A description for a node the test builds itself. Nothing builds it again from this.
fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

const GRAPH_HASH: u64 = 0xef6c_2037_f9d4_f530;
const LINEAR_DRAW_HASH: u64 = 0x84b3_b5c9_a407_14f7;
const LOG_DRAW_HASH: u64 = 0x3e6b_2307_7c15_80c3;
/// Includes the area line's `dash.series-1`.
const MARKS_DRAW_HASH: u64 = 0x0e17_5743_557b_a26e;

struct Slice {
    graph: Graph,
    walk: NodeId,
    sma: NodeId,
    ema_of_sma: NodeId,
    ema: NodeId,
}

/// A walk from 100 with volatility 0.05, a 10-bar SMA of its closes, an 8-bar EMA of that and
/// a 20-bar EMA of the closes, stepped once a minute for 300 bars.
fn run() -> Slice {
    let mut graph = Graph::with_seed(0x5EED);
    let walk = graph.add_node(
        Box::new(RandomWalk::new(100.0, 0.05).unwrap()),
        describe("walk"),
    );
    let sma = graph.add_node(Box::new(Sma::new("close", 10).unwrap()), describe("sma"));
    let ema_of_sma = graph.add_node(
        Box::new(Ema::new("sma", 8).unwrap()),
        describe("ema_of_sma"),
    );
    let ema = graph.add_node(Box::new(Ema::new("close", 20).unwrap()), describe("ema"));
    for (from, to) in [(walk, sma), (sma, ema_of_sma), (walk, ema)] {
        graph.connect(from.output(0), to.input(0)).unwrap();
    }
    for minute in 1..=300 {
        graph.wake(walk);
        graph.step(Timestamp(minute * 60_000)).unwrap();
    }
    Slice {
        graph,
        walk,
        sma,
        ema_of_sma,
        ema,
    }
}

/// The last 200 minutes of the walk across a 1200-pixel-wide surface.
fn last_200_minutes() -> XScale {
    XScale::Time(
        TimeScale::new(
            Timestamp(100 * 60_000),
            Timestamp(300 * 60_000),
            Span::new(0.0, 1200.0),
        )
        .unwrap(),
    )
}

/// The three lines on a 1200 by 600 surface, showing the last 200 minutes.
fn draw(slice: &Slice, y: &impl ValueScale) -> Vec<Command> {
    let output = |node: NodeId| slice.graph.output(node.output(0)).unwrap();
    let x = last_200_minutes();
    let stroke = Stroke {
        color: Paint::Color(Color::rgb(41, 98, 255)),
        width: Length::Pixels(1.5),
        dash: Dash::SOLID,
    };
    let mut commands = Vec::new();
    for (node, column) in [
        (slice.sma, "sma"),
        (slice.ema_of_sma, "ema"),
        (slice.ema, "ema"),
    ] {
        commands.extend(line(output(node), column, &x, y, stroke).unwrap());
    }
    commands
}

#[test]
fn the_lines_give_the_same_bits_everywhere() {
    let slice = run();
    // Wide enough for any walk of 300 bars at 5%, so no bar falls off the chart.
    let prices = Span::new(1.0, 10_000.0);
    let pixels = Span::new(600.0, 0.0);
    let linear = draw(&slice, &LinearScale::new(prices, pixels).unwrap());
    let log = draw(&slice, &LogScale::new(prices, pixels).unwrap());
    // Otherwise a hash of nothing could pass: one polyline at least for each line.
    for commands in [&linear, &log] {
        assert!(commands.len() >= 3, "only {} commands", commands.len());
    }

    let actual = [
        slice.graph.outputs_hash(),
        draw_hash(&linear),
        draw_hash(&log),
    ];
    assert_eq!(
        actual,
        [GRAPH_HASH, LINEAR_DRAW_HASH, LOG_DRAW_HASH],
        "the outputs changed; if that was meant, the new hashes are {actual:#x?}"
    );
}

#[test]
fn the_other_marks_give_the_same_bits_everywhere() {
    let slice = run();
    let bars = slice.graph.output(slice.walk.output(0)).unwrap();
    let x = last_200_minutes();
    let prices = Span::new(1.0, 10_000.0);
    let linear = LinearScale::new(prices, Span::new(450.0, 0.0)).unwrap();
    let log = LogScale::new(prices, Span::new(450.0, 0.0)).unwrap();
    let volume = LinearScale::new(Span::new(0.0, 50_000.0), Span::new(600.0, 450.0)).unwrap();
    let by_bar = HistogramStyle {
        colors: HistogramColors::ByBar {
            up: Paint::Color(Color::rgb(38, 166, 154)),
            down: Paint::Color(Color::rgb(239, 83, 80)),
        },
        ..HistogramStyle::default()
    };
    let around_100 = BaselineStyle {
        base: 100.0,
        ..BaselineStyle::default()
    };
    let drawn = [
        histogram(bars, "volume", &x, &volume, by_bar),
        area(bars, "close", &x, &linear, AreaStyle::default()),
        baseline(bars, "close", &x, &log, around_100),
    ]
    .map(Result::unwrap);
    // Otherwise a hash of nothing could pass: the histogram gives one or two commands, and area
    // and baseline a fill and a line at least.
    for (commands, least) in drawn.iter().zip([1, 2, 2]) {
        assert!(commands.len() >= least, "only {} commands", commands.len());
    }

    let actual = draw_hash(&drawn.concat());
    assert_eq!(
        actual, MARKS_DRAW_HASH,
        "the outputs changed; if that was meant, the new hash is {actual:#x}"
    );
}

/// 64-bit FNV-1a over the commands, writing each `f32` as its bits so `-0.0` and `0.0` differ.
/// `achart-market-series` hashes its draw lists the same way, with a copy of this function.
#[expect(clippy::too_many_lines, reason = "one arm for each command")]
fn draw_hash(commands: &[Command]) -> u64 {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    for command in commands {
        match command {
            Command::FillRects { color, rects } => {
                hash.bytes(&[0]);
                hash.paint(*color);
                hash.rects(rects);
            }
            Command::FillTriangles { color, triangles } => {
                hash.bytes(&[4]);
                hash.paint(*color);
                hash.len(triangles.len());
                for &corner in triangles.iter().flatten() {
                    hash.point(corner);
                }
            }
            Command::Segments { stroke, segments } => {
                hash.bytes(&[1]);
                hash.stroke(*stroke);
                hash.len(segments.len());
                for &point in segments.iter().flatten() {
                    hash.point(point);
                }
            }
            Command::Polyline { stroke, points } => {
                hash.bytes(&[2]);
                hash.stroke(*stroke);
                hash.len(points.len());
                for &point in points {
                    hash.point(point);
                }
            }
            Command::StrokeRects { stroke, rects } => {
                hash.bytes(&[6]);
                hash.stroke(*stroke);
                hash.rects(rects);
            }
            Command::Text {
                origin,
                content,
                size,
                color,
                font,
                weight,
            } => {
                hash.bytes(&[3]);
                hash.point(*origin);
                hash.str(content);
                hash.length(*size);
                hash.paint(*color);
                hash.font(*font, *weight);
            }
            Command::Shadow { .. } => hash.bytes(&[7]),
            Command::Clip {
                offset,
                rect,
                commands,
            } => hash.clip(*offset, *rect, commands),
        }
    }
    hash.0
}

struct Fnv(u64);

impl Fnv {
    fn rects(&mut self, rects: &[Rect]) {
        self.len(rects.len());
        for value in rects.iter().flat_map(|r| [r.x, r.y, r.width, r.height]) {
            self.f32(value);
        }
    }

    fn clip(&mut self, offset: Point, rect: Rect, commands: &[Command]) {
        self.bytes(&[5]);
        self.point(offset);
        for value in [rect.x, rect.y, rect.width, rect.height] {
            self.f32(value);
        }
        self.len(commands.len());
        self.bytes(&draw_hash(commands).to_le_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// `text`'s length, then its bytes.
    fn str(&mut self, text: &str) {
        self.len(text.len());
        self.bytes(text.as_bytes());
    }

    fn len(&mut self, len: usize) {
        // usize is at most 64 bits on every target Rust supports.
        self.bytes(&u64::try_from(len).unwrap_or(u64::MAX).to_le_bytes());
    }

    fn f32(&mut self, value: f32) {
        self.bytes(&value.to_bits().to_le_bytes());
    }

    fn point(&mut self, point: Point) {
        self.f32(point.x);
        self.f32(point.y);
    }

    fn color(&mut self, color: Color) {
        self.bytes(&[color.r, color.g, color.b, color.a]);
    }

    /// A colour hashes as its four bytes, as before tokens. A token hashes as 255 and then its
    /// name, which matches a colour whose red is 255 and whose other bytes spell the name's
    /// start; no test draws such a colour. A raised token hashes as 254, its name and its steps,
    /// and a surface as 253 and its steps, likewise.
    fn paint(&mut self, paint: Paint) {
        match paint {
            Paint::Color(color) => self.color(color),
            Paint::Token(token) => {
                self.bytes(&[u8::MAX]);
                self.bytes(token.name().as_bytes());
            }
            Paint::Raised(token, steps) => {
                self.bytes(&[u8::MAX - 1]);
                self.bytes(token.name().as_bytes());
                self.bytes(&[steps]);
            }
            Paint::Surface(steps) => self.bytes(&[u8::MAX - 2, steps]),
        }
    }

    /// Pixels hash as their bits, as before tokens, and a token as 255 and then its name, as in
    /// [`Self::paint`].
    fn length(&mut self, length: Length) {
        match length {
            Length::Pixels(pixels) => self.f32(pixels),
            Length::Token(token) => {
                self.bytes(&[u8::MAX]);
                self.bytes(token.name().as_bytes());
            }
        }
    }

    /// A solid line hashes as nothing, as before dashes, and any other dash as 255 and then its
    /// token's name or its lengths.
    fn stroke(&mut self, stroke: Stroke) {
        self.paint(stroke.color);
        self.length(stroke.width);
        match stroke.dash {
            Dash::Pattern(pattern) => {
                if !pattern.is_solid() {
                    self.bytes(&[u8::MAX]);
                    for &length in pattern.lengths() {
                        self.f32(length);
                    }
                }
            }
            Dash::Token(token) => {
                self.bytes(&[u8::MAX]);
                self.bytes(token.name().as_bytes());
            }
        }
    }

    /// Text in `font.ui` at `weight.text` hashes as nothing, as before fonts, and any other font
    /// or weight as 255 and then its names or number.
    fn font(&mut self, font: Font, weight: Weight) {
        let Font::Token(font) = font;
        if font == FontToken::Ui && weight == Weight::Token(WeightToken::Text) {
            return;
        }
        self.bytes(&[u8::MAX]);
        self.bytes(font.name().as_bytes());
        match weight {
            Weight::Number(number) => self.bytes(&number.to_le_bytes()),
            Weight::Token(token) => self.bytes(token.name().as_bytes()),
        }
    }
}
