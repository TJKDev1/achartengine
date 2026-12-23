//! Drawing into a texture of the renderer's own, without a window.

use std::sync::Arc;

use achart_draw::Command;
use achart_draw::theme::Theme;
use achart_text::FontRegistry;

use super::{Gpu, Painter};
use crate::RendererError;
use crate::frame::Device;

mod readback;

pub use readback::{ReadbackError, TextureReadback};

/// The format the texture stores: sRGB bytes as they are, as a window's surface does.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Draws draw lists into a texture on the GPU, with the same pipelines, tessellator and glyph
/// atlas a [`WindowRenderer`](crate::WindowRenderer) draws a window with.
///
/// Call [`draw`](Self::draw) to submit a frame and [`begin_readback`](Self::begin_readback)
/// to copy its pixels before drawing the next one.
#[derive(Debug)]
pub struct TextureRenderer {
    painter: Painter,
    view: wgpu::TextureView,
    texture: wgpu::Texture,
}

impl TextureRenderer {
    /// Opens the GPU and makes a texture `width` by `height` pixels to draw into. This blocks
    /// until the GPU is ready.
    ///
    /// # Errors
    ///
    /// [`RendererError::TextureSize`] if a side is 0 or larger than the GPU's textures go, and
    /// otherwise if wgpu finds no adapter or can't open a device, or the built-in font doesn't
    /// load.
    pub fn new(width: u32, height: u32) -> Result<Self, RendererError> {
        let wrong_size = RendererError::TextureSize { width, height };
        if width == 0 || height == 0 {
            return Err(wrong_size);
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let gpu = pollster::block_on(Gpu::open(instance, None))?;
        Self::with_gpu(&gpu, width, height)
    }

    /// Makes a texture in physical pixels on an existing [`Gpu`], such as a window's
    /// [`gpu`](crate::WindowRenderer::gpu).
    ///
    /// # Errors
    ///
    /// Fails if the device was lost, either side is zero or exceeds the device limit,
    /// or the built-in font fails to load.
    pub fn with_gpu(gpu: &Gpu, width: u32, height: u32) -> Result<Self, RendererError> {
        if gpu.device_state() == Device::Lost {
            return Err(RendererError::DeviceLost);
        }
        let largest = gpu.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > largest || height > largest {
            return Err(RendererError::TextureSize { width, height });
        }
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(super::LABEL),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Self {
            painter: Painter::new(gpu.clone(), FORMAT)?,
            view,
            texture,
        })
    }

    /// Pass a clone of the registry used by [`crate::TextMeasurer::set_fonts`].
    /// A different `Arc` allocation clears cached glyphs and missing families, even
    /// when the faces are identical. Cloning the current `Arc` preserves both.
    pub fn set_fonts(&mut self, fonts: Arc<FontRegistry>) {
        self.painter.tessellator.set_fonts(fonts);
    }

    /// Named and generic families the last tessellated frame requested but the registry
    /// lacked, once each. The next frame replaces this list, even if it draws no text.
    #[must_use]
    pub fn missing_families(&self) -> &[String] {
        self.painter.tessellator.missing_families()
    }

    /// Sets the scale factor from logical pixels to the texture's physical pixels.
    ///
    /// Defaults to `1.0`. A non-positive, subnormal or non-finite value falls back to `1.0`.
    pub fn set_scale_factor(&mut self, scale_factor: f64) {
        self.painter.set_scale_factor(scale_factor);
    }

    /// The scale factor from logical pixels to physical pixels this renderer draws with.
    #[must_use]
    pub const fn scale_factor(&self) -> f64 {
        self.painter.scale_factor()
    }

    /// Draws one frame into the texture, as [`WindowRenderer::draw`](crate::WindowRenderer::draw)
    /// draws one into a window, and returns once it is submitted to the GPU's queue. Work the GPU
    /// finished since the last frame is cleaned up first, without waiting for any.
    ///
    /// # Errors
    ///
    /// [`RendererError::DeviceLost`] once the GPU device is gone, and
    /// [`RendererError::DrawListTooLarge`] if the draw list doesn't fit on the GPU.
    pub fn draw(&mut self, theme: &Theme, commands: &[Command]) -> Result<(), RendererError> {
        if self.painter.gpu.device_state() == Device::Lost {
            return Err(RendererError::DeviceLost);
        }
        // Frees the buffers of frames the GPU has finished, without waiting for any. It doesn't
        // hold the next frame back while the GPU is behind, as a window's surface does.
        let _status = self.painter.gpu.device.poll(wgpu::PollType::Poll);
        let triangles =
            self.painter
                .prepare(theme, commands, self.texture.width(), self.texture.height())?;
        self.painter.submit(&self.view, theme, &triangles);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use achart_draw::theme::{ColorToken, Mode, Theme};
    use achart_draw::{Color, Command, Dash, Length, Point, Rect, Stroke};

    use super::TextureRenderer;
    use crate::RendererError;

    #[test]
    fn an_empty_texture_is_refused_before_the_gpu_opens() {
        for (width, height) in [(0, 10), (10, 0)] {
            assert!(
                matches!(
                    TextureRenderer::new(width, height),
                    Err(RendererError::TextureSize { .. })
                ),
                "{width} by {height}"
            );
        }
    }

    /// Draws a rectangle into a texture, on a machine with a GPU. CI's runners have none, so
    /// the test does nothing where no adapter opens.
    #[test]
    fn a_frame_draws_into_the_texture_where_there_is_a_gpu() {
        let mut renderer = match TextureRenderer::new(64, 32) {
            Ok(renderer) => renderer,
            Err(RendererError::NoAdapter(_) | RendererError::NoDevice(_)) => return,
            Err(error) => panic!("{error}"),
        };
        let rect = Command::FillRects {
            color: ColorToken::Line.into(),
            rects: vec![Rect {
                x: 4.0,
                y: 4.0,
                width: 16.0,
                height: 8.0,
            }],
        };
        renderer
            .draw(&Theme::new(Mode::Dark), core::slice::from_ref(&rect))
            .unwrap();
        assert_eq!(renderer.scale_factor().to_bits(), 1.0_f64.to_bits());
        renderer.set_scale_factor(2.0);
        assert_eq!(renderer.scale_factor().to_bits(), 2.0_f64.to_bits());
        renderer.draw(&Theme::new(Mode::Dark), &[rect]).unwrap();
        assert!(
            matches!(
                TextureRenderer::new(u32::MAX, 32),
                Err(RendererError::TextureSize { .. })
            ),
            "wider than the GPU's textures"
        );
    }

    /// The red of each pixel after red lines `width` wide in `alpha` were drawn through `lines`
    /// on black, on a surface 64 pixels a side, or `None` on a machine without a GPU.
    fn reds(lines: &[&[(f32, f32)]], width: f32, alpha: u8) -> Option<Vec<u8>> {
        let mut renderer = match TextureRenderer::new(64, 64) {
            Ok(renderer) => renderer,
            Err(RendererError::NoAdapter(_) | RendererError::NoDevice(_)) => return None,
            Err(error) => panic!("{error}"),
        };
        let mut commands = vec![Command::FillRects {
            color: Color::rgb(0, 0, 0).into(),
            rects: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            }],
        }];
        commands.extend(lines.iter().map(|line| {
            Command::Polyline {
                stroke: Stroke {
                    color: Color {
                        r: 255,
                        g: 0,
                        b: 0,
                        a: alpha,
                    }
                    .into(),
                    width: Length::Pixels(width),
                    dash: Dash::SOLID,
                },
                points: line.iter().map(|&(x, y)| Point::new(x, y)).collect(),
            }
        }));
        renderer.draw(&Theme::new(Mode::Dark), &commands).unwrap();
        let frame = renderer.begin_readback(1 << 20).unwrap();
        let bytes = frame.finish(Duration::from_secs(10)).unwrap();
        let pixels = bytes.as_chunks::<4>().0;
        assert!(
            pixels.iter().all(|&[.., alpha]| alpha == 255),
            "the frame is opaque again"
        );
        Some(pixels.iter().map(|&[red, ..]| red).collect())
    }

    #[test]
    fn the_shader_smooths_a_sloped_line() {
        let Some(reds) = reds(&[&[(0.0, 0.0), (64.0, 64.0)]], 1.0, 255) else {
            return;
        };
        let red = |x: usize, y: usize| i32::from(reds[y * 64 + x]);
        // The pixels beside the diagonal lie 0.707 from it, so they are 0.293 covered.
        for at in 8..56 {
            assert_eq!(red(at, at), 255, "on the line at {at}");
            for beside in [red(at + 1, at), red(at, at + 1)] {
                assert!((beside - 75).abs() <= 2, "beside it at {at}: {beside}");
            }
            assert_eq!(red(at + 2, at), 0, "away from it at {at}");
        }
    }

    #[test]
    fn the_gpu_covers_an_overlapping_translucent_line_once() {
        let zigzag: Vec<(f32, f32)> = (0..40_u8)
            .map(|i| (10.0 + f32::from(i), if i % 2 == 0 { 16.0 } else { 48.0 }))
            .collect();
        let Some(once) = reds(&[&zigzag], 4.0, 128) else {
            return;
        };
        let middle = 32 * 64 + 30;
        assert_eq!(once.iter().max(), Some(&128), "no darker than its colour");
        assert_eq!(once[middle], 128, "inside it");
        let twice = reds(&[&zigzag, &zigzag], 4.0, 128).unwrap();
        assert!((191..=193).contains(&twice[middle]), "two lines add up");
    }
}
