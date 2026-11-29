//! The wgpu side: the device, the window's surface and the pipeline that fills triangles.

use std::fmt::Debug;
use std::sync::Arc;

use ace_draw::{Color, Command};
use wgpu::rwh::{HasDisplayHandle, HasWindowHandle};
use wgpu::util::DeviceExt as _;

use crate::RendererError;
use crate::mesh;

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
    /// Opens the GPU and prepares to draw into `window`, whose inside is `width` by `height`
    /// pixels. This blocks until the GPU is ready.
    ///
    /// # Errors
    ///
    /// If wgpu can't make a surface for the window, finds no adapter that draws to it, or can't
    /// open a device.
    pub fn new<W>(window: Arc<W>, width: u32, height: u32) -> Result<Self, RendererError>
    where
        W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
    {
        pollster::block_on(Self::connect(window, width, height))
    }

    async fn connect<W>(window: Arc<W>, width: u32, height: u32) -> Result<Self, RendererError>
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
        let formats = surface.get_capabilities(&adapter).formats;
        if let Some(plain) = formats.iter().find(|format| !format.is_srgb()) {
            config.format = *plain;
        }
        let view_format = config.format.remove_srgb_suffix();
        if view_format != config.format {
            config.view_formats.push(view_format);
        }
        let pipeline = pipeline(&device, view_format);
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
    /// A frame that can't be shown right now, because the window is hidden, has no area or is
    /// changing size, is skipped without an error.
    ///
    /// # Errors
    ///
    /// If the window's surface is lost or invalid, or the draw list doesn't fit on the GPU.
    pub fn draw(&mut self, background: Color, commands: &[Command]) -> Result<(), RendererError> {
        if !self.has_area() {
            return Ok(());
        }
        let (frame, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.configure();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => return Err(RendererError::SurfaceLost),
            wgpu::CurrentSurfaceTexture::Validation => return Err(RendererError::SurfaceInvalid),
        };
        let vertices = mesh::triangles(
            commands,
            pixels(self.config.width),
            pixels(self.config.height),
        );
        let bytes = mesh::to_bytes(&vertices);
        let Ok(count) = u32::try_from(vertices.len()) else {
            return Err(RendererError::TooManyShapes);
        };
        let fits = u64::try_from(bytes.len())
            .is_ok_and(|size| size <= self.device.limits().max_buffer_size);
        if !fits {
            return Err(RendererError::TooManyShapes);
        }
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        self.encode(&view, background, &bytes, count);
        self.queue.present(frame);
        if suboptimal {
            self.configure();
        }
        Ok(())
    }

    /// Records and submits the render pass that clears to `background` and fills `count`
    /// vertices from `bytes`.
    fn encode(&self, view: &wgpu::TextureView, background: Color, bytes: &[u8], count: u32) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let buffer = (count > 0).then(|| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("ace shapes"),
                    contents: bytes,
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ace frame"),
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

    fn configure(&self) {
        if self.has_area() {
            self.surface.configure(&self.device, &self.config);
        }
    }
}

/// The pipeline that fills triangles of [`mesh::Vertex`]es into a `format` target, blending
/// with straight alpha.
fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ace shapes"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ace shapes"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ace shapes"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: mesh::VERTEX_SIZE,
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
