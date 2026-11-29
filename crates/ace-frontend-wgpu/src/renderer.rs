//! The wgpu side: the device, the window's surface and the pipeline that fills triangles.

use std::fmt::Debug;
use std::sync::Arc;

use ace_draw::{Color, Command};
use wgpu::rwh::{HasDisplayHandle, HasWindowHandle};
use wgpu::util::DeviceExt as _;

use crate::RendererError;
use crate::mesh;

/// The name the renderer's GPU objects carry in debuggers and in wgpu's errors.
const LABEL: &str = "ace-frontend-wgpu";

/// Fills each triangle with the colour of its vertices, which are already in clip space.
const SHADER: &str = "
struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vertex(@location(0) position: vec2<f32>, @location(1) color: vec4<f32>) -> Corner {
    return Corner(vec4<f32>(position, 0.0, 1.0), color);
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    return corner.color;
}
";

/// Draws draw lists into one window.
///
/// Colours in a draw list are sRGB bytes, so the renderer draws into a surface format that
/// stores them unchanged, and blends in sRGB the way a browser canvas does.
#[derive(Debug)]
pub struct WindowRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The format the pipeline writes: the surface's format without sRGB encoding.
    view_format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
}

impl WindowRenderer {
    /// Opens the GPU and prepares to draw into `window`, whose inner size is `width` by
    /// `height` pixels. The size comes from the caller because a raw window handle doesn't
    /// carry one. This blocks until the GPU is ready.
    ///
    /// # Errors
    ///
    /// If wgpu can't make a surface for the window, finds no adapter that draws to it, or can't
    /// open a device.
    pub fn new<W>(window: Arc<W>, width: u32, height: u32) -> Result<Self, RendererError>
    where
        W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
    {
        pollster::block_on(Self::new_async(window, width, height))
    }

    async fn new_async<W>(window: Arc<W>, width: u32, height: u32) -> Result<Self, RendererError>
    where
        W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
    {
        let display = Box::new(Arc::clone(&window));
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(display));
        let surface = instance
            .create_surface(window)
            .map_err(RendererError::CreateSurface)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(RendererError::NoAdapter)?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(RendererError::NoDevice)?;
        let mut config = surface
            .get_default_config(&adapter, width, height)
            .ok_or(RendererError::UnsupportedSurface)?;
        let view_format = plain_format(&mut config, &surface.get_capabilities(&adapter).formats);
        let pipeline = create_pipeline(&device, view_format);
        let renderer = Self {
            surface,
            device,
            queue,
            config,
            view_format,
            pipeline,
        };
        renderer.configure();
        Ok(renderer)
    }

    /// Follows the window to its new size, in pixels.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width;
        self.config.height = height;
        self.configure();
    }

    /// Draws one frame: fills the window with `background`, then draws `commands` in order.
    ///
    /// A frame that can't be shown right now, because the window is hidden or has no area, is
    /// skipped without an error.
    ///
    /// # Errors
    ///
    /// If the window's surface is lost or invalid, or the draw list doesn't fit on the GPU.
    pub fn draw(&mut self, background: Color, commands: &[Command]) -> Result<(), RendererError> {
        if !self.has_area() {
            return Ok(());
        }
        let vertices = mesh::triangles(
            commands,
            pixels(self.config.width),
            pixels(self.config.height),
        );
        let count = self.check_fits(vertices.len())?;
        let Some((frame, suboptimal)) = self.next_frame()? else {
            return Ok(());
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        self.submit(&view, background, &mesh::to_bytes(&vertices), count);
        self.queue.present(frame);
        if suboptimal {
            self.configure();
        }
        Ok(())
    }

    /// The number of vertices as the draw call takes it, if they all fit in one vertex buffer.
    fn check_fits(&self, vertices: usize) -> Result<u32, RendererError> {
        let bytes = vertices
            .checked_mul(mesh::VERTEX_SIZE)
            .and_then(|bytes| u64::try_from(bytes).ok());
        let fits = bytes.is_some_and(|bytes| bytes <= self.device.limits().max_buffer_size);
        match u32::try_from(vertices) {
            Ok(count) if fits => Ok(count),
            Ok(_) | Err(_) => Err(RendererError::DrawListTooLarge),
        }
    }

    /// The texture to draw the next frame into, and whether the surface should be configured
    /// again after it. `None` when there's no frame to draw right now.
    ///
    /// An outdated surface, which happens when the window changes without a resize, is
    /// configured again and asked once more, so the frame isn't lost.
    fn next_frame(&self) -> Result<Option<(wgpu::SurfaceTexture, bool)>, RendererError> {
        for _ in 0..2 {
            match self.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame) => return Ok(Some((frame, false))),
                wgpu::CurrentSurfaceTexture::Suboptimal(frame) => return Ok(Some((frame, true))),
                // The next redraw tries again.
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    return Ok(None);
                }
                wgpu::CurrentSurfaceTexture::Outdated => self.configure(),
                wgpu::CurrentSurfaceTexture::Lost => return Err(RendererError::SurfaceLost),
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(RendererError::SurfaceInvalid);
                }
            }
        }
        Ok(None)
    }

    /// Records the render pass that clears `view` to `background` and fills `count` vertices
    /// from `bytes`, and sends it to the GPU.
    fn submit(&self, view: &wgpu::TextureView, background: Color, bytes: &[u8], count: u32) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let buffer = (count > 0).then(|| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(LABEL),
                    contents: bytes,
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        // The pass borrows the encoder, so it has to end before `finish`.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(LABEL),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color(background)),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let Some(buffer) = &buffer {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..count, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
    }

    /// A surface with no area can't be configured, so a minimised window waits until it has one.
    const fn has_area(&self) -> bool {
        self.config.width > 0 && self.config.height > 0
    }

    /// Applies the configuration to the surface, unless the window has no area.
    fn configure(&self) {
        if self.has_area() {
            self.surface.configure(&self.device, &self.config);
        }
    }
}

/// Picks the format the renderer draws in, one that stores sRGB bytes unchanged, and sets up
/// `config` for it. A surface format without sRGB encoding is the first choice. Otherwise the
/// surface keeps its format, and the renderer draws through a view without the encoding.
fn plain_format(
    config: &mut wgpu::SurfaceConfiguration,
    available: &[wgpu::TextureFormat],
) -> wgpu::TextureFormat {
    if let Some(plain) = available.iter().find(|format| !format.is_srgb()) {
        config.format = *plain;
    }
    let view_format = config.format.remove_srgb_suffix();
    if view_format != config.format {
        config.view_formats.push(view_format);
    }
    view_format
}

/// The pipeline that fills triangles of [`mesh::Vertex`]es into a `format` target, blending
/// with straight alpha.
fn create_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(LABEL),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(LABEL),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(LABEL),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: mesh::VERTEX_SIZE as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// `color` as the clear colour of a target that stores sRGB values unchanged.
fn clear_color(color: Color) -> wgpu::Color {
    let channel = |value: u8| f64::from(value) / 255.0;
    wgpu::Color {
        r: channel(color.r),
        g: channel(color.g),
        b: channel(color.b),
        a: channel(color.a),
    }
}

/// A surface size in pixels as the `f32` the mesh works in.
#[expect(
    clippy::cast_precision_loss,
    reason = "surfaces are far smaller than 2^24 pixels, where f32 starts to round"
)]
const fn pixels(size: u32) -> f32 {
    size as f32
}
