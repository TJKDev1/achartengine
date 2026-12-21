//! Submit one chart between steps. Its connection finishes the GPU copy and writes the PNG.

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use achart_chart::Size;
use achart_core::{ChartId, Graph, LicenceRule, NodeId};
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json};
use achart_frontend_wgpu::{Gpu, RendererError, TextMeasurer, TextureRenderer};
use achart_view::{Area, Span};

use super::answers::step_json;
use super::json::{Args, bad_request, error, float, number, object, text};
use super::{AppView, Host, WindowKey};
use crate::dev_channel::{Finish, write_export};

const MAX_PIXELS: u64 = 67_108_864;

impl Host {
    fn export_measurer(
        &self,
        scale: f64,
        theme: &achart_draw::theme::Theme,
    ) -> Result<TextMeasurer, ErrorAnswer> {
        let measure = TextMeasurer::with_scale_factor(scale).map_err(failed)?;
        if let Some(fonts) = self.fonts() {
            measure.set_fonts(Arc::clone(fonts));
        }
        measure.set_theme(theme.clone());
        Ok(measure)
    }

    pub(super) fn render_chart(
        &mut self,
        args: &Args<'_>,
        app: &AppView<'_>,
    ) -> Result<Finish, ErrorAnswer> {
        let key = WindowKey(required_id(args, "window")?);
        let id = ChartId(required_id(args, "chart")?);
        let dev = self.dev.as_mut().ok_or_else(|| failed("channel closed"))?;
        if dev.rendering.upgrade().is_some() {
            return Err(error(ErrorKind::Busy, "a chart is already rendering"));
        }
        let permit = Arc::new(());
        dev.rendering = Arc::downgrade(&permit);
        let step = step_json(dev);
        let folder = dev.folder.clone();
        let layout = app
            .layout
            .ok_or_else(|| error(ErrorKind::Unsupported, "the app exposes no chart windows"))?;
        let missing = || error(ErrorKind::NotFound, "no such chart in that window");
        let window = layout.window(key).ok_or_else(missing)?;
        let (mut view, chart, last) = layout.export_view(key, id).ok_or_else(missing)?;
        let (scale, fallback) = app
            .display
            .and_then(|display| display(key))
            .ok_or_else(missing)?;
        let frame = Frame::new(args, last, scale)?;
        let nodes = self.node_hashes(export_nodes(self.graph(), id)?)?;
        let gpu = app.gpu.ok_or_else(|| failed("no window GPU"))?;
        let mut renderer = frame.renderer(gpu)?;
        let theme = window.export_theme(id, fallback);
        let measure = self.export_measurer(frame.scale, theme)?;
        renderer.set_fonts(measure.fonts());
        self.before_frame(&[id]);
        let (graph, series, _, drawings) = self.window_draw_parts();
        let area = frame.logical;
        let commands = if let Some(drawings) = drawings {
            view.draw_with_overlays(
                (graph, series),
                (id, chart, area),
                (theme, &measure),
                &mut drawings.export_overlay(graph, id),
            )
        } else {
            view.draw_in_measured((graph, series), (id, chart), area, (theme, &measure))
        }
        .map_err(failed)?;
        renderer.draw(theme, &commands).map_err(failed)?;
        let copy = renderer
            .begin_readback(frame.readback_limit())
            .map_err(failed)?;
        let export = Export {
            permit,
            folder,
            step,
            nodes,
            frame,
        };
        Ok(Box::new(move || {
            let rgba = copy.finish(Duration::from_secs(5)).map_err(failed)?;
            export.write(&rgba)
        }))
    }
}

/// All metadata travels with the submitted frame, even if the graph steps again.
struct Export {
    permit: Arc<()>,
    folder: std::path::PathBuf,
    step: Json,
    nodes: Json,
    frame: Frame,
}

impl Export {
    fn write(self, rgba: &[u8]) -> Result<Json, ErrorAnswer> {
        let size = self.frame.pixels;
        let path =
            write_export(&self.folder, "png", |file| encode(file, size, rgba)).map_err(failed)?;
        drop(self.permit);
        Ok(object([
            ("step", self.step),
            ("nodes", self.nodes),
            ("path", text(&path.display().to_string())),
            ("width", number(size.width)),
            ("height", number(size.height)),
            ("scale", float(self.frame.scale)),
        ]))
    }
}

fn required_id(args: &Args<'_>, name: &str) -> Result<u64, ErrorAnswer> {
    if args.get(name).is_none() {
        return Err(bad_request(&format!("{name} is missing")));
    }
    args.count(name, 0, u64::MAX)
}

fn failed(reason: impl std::fmt::Display) -> ErrorAnswer {
    error(ErrorKind::Failed, &reason.to_string())
}

/// Placement determines what the chart draws. A series can belong to another chart.
fn export_nodes(graph: &Graph, id: ChartId) -> Result<Vec<NodeId>, ErrorAnswer> {
    let mut nodes = BTreeSet::new();
    for (_, series) in graph.series_in_order() {
        if !series.placements.iter().any(|place| place.chart == id) {
            continue;
        }
        for &port in &series.inputs {
            if graph
                .licence(port)
                .is_none_or(|rules| rules.export == LicenceRule::Forbidden)
            {
                return Err(error(ErrorKind::Licence, &format!("cannot export {port}")));
            }
            nodes.insert(port.node);
        }
    }
    Ok(nodes.into_iter().collect())
}

#[derive(Debug)]
struct Frame {
    logical: Area,
    pixels: Size,
    scale: f64,
}

impl Frame {
    /// Allow one RGBA staging buffer, including the GPU's 256-byte row alignment.
    fn readback_limit(&self) -> u64 {
        let row = u64::from(self.pixels.width) * 4;
        row.next_multiple_of(256) * u64::from(self.pixels.height)
    }

    fn renderer(&self, gpu: &Gpu) -> Result<TextureRenderer, ErrorAnswer> {
        let Size { width, height } = self.pixels;
        let mut renderer = TextureRenderer::with_gpu(gpu, width, height).map_err(|reason| {
            if matches!(reason, RendererError::TextureSize { .. }) {
                bad_request("the image exceeds the GPU texture limit")
            } else {
                failed(reason)
            }
        })?;
        renderer.set_scale_factor(self.scale);
        Ok(renderer)
    }

    fn new(args: &Args<'_>, last: Option<Area>, default_scale: f64) -> Result<Self, ErrorAnswer> {
        let invalid = || bad_request("scale must be a positive finite number");
        let scale = match args.get("scale") {
            None => default_scale,
            Some(Json::Number(value)) => value.parse::<f64>().map_err(|_parse| invalid())?,
            Some(_) => return Err(invalid()),
        };
        if !scale.is_normal() || scale <= 0.0 {
            return Err(invalid());
        }
        let logical = Area {
            x: logical_axis(args, "width", last.map(|a| a.x))?,
            y: logical_axis(args, "height", last.map(|a| a.y))?,
        };
        let pixels = Size::new(
            dimension(logical.x.max() * scale)?,
            dimension(logical.y.max() * scale)?,
        );
        if u64::from(pixels.width) * u64::from(pixels.height) > MAX_PIXELS {
            return Err(bad_request("image exceeds 67,108,864 pixels"));
        }
        Ok(Self {
            logical,
            pixels,
            scale,
        })
    }
}

/// Keep fractional spans from split panes until scaling to device pixels.
fn logical_axis(args: &Args<'_>, name: &str, last: Option<Span>) -> Result<Span, ErrorAnswer> {
    let length = if args.get(name).is_some() {
        let n = u32::try_from(args.count(name, 0, u32::MAX.into())?)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| bad_request("logical dimensions must be positive"))?;
        f64::from(n)
    } else {
        let span = last
            .ok_or_else(|| bad_request(&format!("give {name} before the chart has been drawn")))?;
        span.max() - span.min()
    };
    Ok(Span::new(0.0, length))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded and checked against the positive u32 range"
)]
fn dimension(value: f64) -> Result<u32, ErrorAnswer> {
    let rounded = value.round();
    if !(1.0..=f64::from(u32::MAX)).contains(&rounded) {
        return Err(bad_request(
            "image dimensions must fit positive whole pixels",
        ));
    }
    Ok(rounded as u32)
}

fn encode(file: impl Write, size: Size, rgba: &[u8]) -> io::Result<()> {
    let mut encoder = png::Encoder::new(file, size.width, size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer.write_image_data(rgba).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)
}

#[cfg(test)]
mod tests;
