//! The wgpu side: the device, the window's surface and the pipeline that fills triangles.

use std::fmt::Debug;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use achart_draw::theme::{ColorToken, Theme};
use achart_draw::{Color, Command};
use achart_text::FontRegistry;
use wgpu::rwh::{HasDisplayHandle, HasWindowHandle};
use wgpu::util::DeviceExt as _;

use crate::RendererError;
use crate::Tessellator;
use crate::frame::{self, Attempt, Device, NoFrame, Recovery};
use crate::mesh;

mod texture;

pub use texture::{ReadbackError, TextureReadback, TextureRenderer};

/// The name the renderer's GPU objects carry in debuggers and in wgpu's errors.
const LABEL: &str = "achart-frontend-wgpu";

/// Fills each triangle with the colour of its vertices, which are already in clip space. The
/// alpha is scaled by the coverage at the vertices' place in the glyph atlas.
const SHADER: &str = "
@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var nearest: sampler;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vertex(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> Corner {
    return Corner(vec4<f32>(position, 0.0, 1.0), uv, color);
}

@fragment
fn fragment(corner: Corner) -> @location(0) vec4<f32> {
    let coverage = textureSample(atlas, nearest, corner.uv).r;
    return vec4<f32>(corner.color.rgb, corner.color.a * coverage);
}
";

/// The GPU the renderers draw with: wgpu's instance, the adapter it picked and the device it
/// opened. Cloning it is cheap, and every clone names the same device.
///
/// One device serves every window of an app: [`WindowRenderer::with_gpu`] draws a further
/// window with the GPU of the first, so the windows share the device and its memory, and the
/// GPU opens once.
#[derive(Clone, Debug)]
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Set by wgpu's device-lost callback. wgpu reports a lost device there alone: a frame
    /// asked of its surfaces comes back as a validation error, which says nothing of why.
    lost: Arc<AtomicBool>,
}

impl Gpu {
    /// Whether the device works, or is gone, after which nothing drawn with it shows.
    fn device_state(&self) -> Device {
        if self.lost.load(Ordering::Relaxed) {
            Device::Lost
        } else {
            Device::Working
        }
    }
}

/// A window the renderer can make a surface for, and print in its `Debug` output.
trait SurfaceWindow: wgpu::WindowHandle + HasDisplayHandle + Debug {}

impl<W: wgpu::WindowHandle + HasDisplayHandle + Debug> SurfaceWindow for W {}

/// Draws draw lists into one window.
///
/// Colours in a draw list are sRGB bytes, so the renderer draws into a surface format that
/// stores them unchanged, and blends in sRGB the way a browser canvas does.
#[derive(Debug)]
pub struct WindowRenderer {
    /// The window the surface draws into, kept to make the surface again when it's lost.
    window: Arc<dyn SurfaceWindow>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    painter: Painter,
}

/// What draws a draw list on the GPU into a target: the pipeline, the tessellator with its
/// glyph atlas, and the GPU's copy of the atlas. Each window, or texture, has its own, since
/// each lays out its own frames.
#[derive(Debug)]
pub(crate) struct Painter {
    pub(crate) gpu: Gpu,
    /// The format the pipeline writes, which stores sRGB bytes unchanged.
    pub(crate) view_format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    /// Turns the draw list into triangles, and holds the glyph atlas.
    tessellator: Tessellator,
    /// The GPU's copy of the glyph atlas, made again when the atlas grows.
    atlas_texture: wgpu::Texture,
    /// The layout of `bind_group`, for binding a new atlas texture.
    bind_group_layout: wgpu::BindGroupLayout,
    /// Binds the atlas and its sampler for the pipeline.
    bind_group: wgpu::BindGroup,
}

impl WindowRenderer {
    /// Opens the GPU on `display` and prepares to draw into `window`, whose inner size is
    /// `width` by `height` pixels. The size comes from the caller because a raw window handle
    /// doesn't carry one. This blocks until the GPU is ready.
    ///
    /// `display` is the display the windows are on, such as winit's
    /// `ActiveEventLoop::owned_display_handle`. wgpu keeps it for as long as the GPU lives, so
    /// it mustn't be a window: that window would stay on screen while any renderer on the GPU
    /// draws.
    ///
    /// # Errors
    ///
    /// If wgpu can't make a surface for the window, finds no adapter that draws to it or can't
    /// open a device, or if the built-in font doesn't load.
    pub fn new<D, W>(
        display: D,
        window: Arc<W>,
        width: u32,
        height: u32,
    ) -> Result<Self, RendererError>
    where
        D: HasDisplayHandle + Debug + Send + Sync + 'static,
        W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
    {
        pollster::block_on(Self::new_async(display, window, width, height))
    }

    /// Prepares to draw into `window`, of `width` by `height` pixels, with the GPU another
    /// renderer opened, which [`gpu`](Self::gpu) gives. The window must be on the same display
    /// as that renderer's.
    ///
    /// # Errors
    ///
    /// If wgpu can't make a surface for the window, the GPU's adapter can't draw to it, or the
    /// built-in font doesn't load.
    pub fn with_gpu<W>(
        gpu: &Gpu,
        window: Arc<W>,
        width: u32,
        height: u32,
    ) -> Result<Self, RendererError>
    where
        W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
    {
        let window: Arc<dyn SurfaceWindow> = window;
        let surface = create_surface(gpu, &window)?;
        Self::on_surface(gpu.clone(), window, surface, width, height)
    }

    /// The GPU this renderer draws with, for [`with_gpu`](Self::with_gpu).
    #[must_use]
    pub fn gpu(&self) -> Gpu {
        self.painter.gpu.clone()
    }

    async fn new_async<D, W>(
        display: D,
        window: Arc<W>,
        width: u32,
        height: u32,
    ) -> Result<Self, RendererError>
    where
        D: HasDisplayHandle + Debug + Send + Sync + 'static,
        W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
    {
        let descriptor = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display));
        let instance = wgpu::Instance::new(descriptor);
        let window: Arc<dyn SurfaceWindow> = window;
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(RendererError::CreateSurface)?;
        let gpu = Gpu::open(instance, Some(&surface)).await?;
        Self::on_surface(gpu, window, surface, width, height)
    }

    /// Sets up the pipeline and the glyph atlas to draw into `surface` with `gpu`.
    fn on_surface(
        gpu: Gpu,
        window: Arc<dyn SurfaceWindow>,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, RendererError> {
        let (config, view_format) = surface_config(&gpu, &surface, width, height)?;
        let renderer = Self {
            window,
            surface,
            config,
            painter: Painter::new(gpu, view_format)?,
        };
        renderer.configure();
        Ok(renderer)
    }

    /// Follows the window to its new size, in physical pixels.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width;
        self.config.height = height;
        self.configure();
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

    /// Sets the scale factor from logical pixels to the surface's physical pixels.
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

    /// Draws one frame: fills the window with the theme's [`ColorToken::Background`], then draws
    /// `commands` in order, in the colours and lengths `theme` gives their tokens.
    ///
    /// A frame that can't be shown right now, because the window is hidden or has no area, is
    /// skipped without an error. A lost surface is made again from the window, and the frame
    /// draws on the new one.
    ///
    /// # Errors
    ///
    /// [`RendererError::DeviceLost`] once the GPU device is gone, after which every renderer
    /// on its [`Gpu`] has to be made again. Otherwise, if the surface can't be made again or
    /// is lost once more, or is invalid, or the draw list doesn't fit on the GPU.
    pub fn draw(&mut self, theme: &Theme, commands: &[Command]) -> Result<(), RendererError> {
        if self.painter.gpu.device_state() == Device::Lost {
            return Err(RendererError::DeviceLost);
        }
        if !self.has_area() {
            return Ok(());
        }
        let (width, height) = (self.config.width, self.config.height);
        let triangles = self.painter.prepare(theme, commands, width, height)?;
        let Some((frame, suboptimal)) = self.next_frame()? else {
            return Ok(());
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.painter.view_format),
            ..Default::default()
        });
        self.painter.submit(&view, theme, &triangles);
        self.painter.gpu.queue.present(frame);
        if suboptimal {
            self.configure();
        }
        Ok(())
    }

    /// The texture to draw the next frame into, and whether the surface should be configured
    /// again after it. `None` when there's no frame to draw right now.
    ///
    /// An outdated surface, which happens when the window changes without a resize, is
    /// configured again, and a lost one made again, and each asked once more, so the frame
    /// isn't lost ([`frame::recovery`]).
    fn next_frame(&mut self) -> Result<Option<(wgpu::SurfaceTexture, bool)>, RendererError> {
        for attempt in 1..=frame::TRIES {
            let no_frame = match self.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame) => return Ok(Some((frame, false))),
                wgpu::CurrentSurfaceTexture::Suboptimal(frame) => return Ok(Some((frame, true))),
                wgpu::CurrentSurfaceTexture::Timeout => NoFrame::Timeout,
                wgpu::CurrentSurfaceTexture::Occluded => NoFrame::Occluded,
                wgpu::CurrentSurfaceTexture::Outdated => NoFrame::Outdated,
                wgpu::CurrentSurfaceTexture::Lost => NoFrame::Lost,
                wgpu::CurrentSurfaceTexture::Validation => NoFrame::Validation,
            };
            match frame::recovery(
                no_frame,
                self.painter.gpu.device_state(),
                Attempt::of(attempt),
            ) {
                Recovery::Skip => return Ok(None),
                Recovery::Configure => self.configure(),
                Recovery::Remake => self.remake_surface()?,
                Recovery::Fail(error) => return Err(error),
            }
        }
        Ok(None)
    }

    /// Makes a new surface for the window after wgpu lost the old one, and configures it.
    ///
    /// The new surface may offer other formats, so the pipeline is made again for its format
    /// if that changed.
    fn remake_surface(&mut self) -> Result<(), RendererError> {
        let gpu = &self.painter.gpu;
        let surface = create_surface(gpu, &self.window)?;
        let (config, view_format) =
            surface_config(gpu, &surface, self.config.width, self.config.height)?;
        // Assigning drops the old surface before the new one is configured: Vulkan and DX12
        // give a window one swap chain at a time.
        self.surface = surface;
        self.config = config;
        self.painter.set_view_format(view_format);
        self.configure();
        Ok(())
    }

    /// A surface with no area can't be configured, so a minimised window waits until it has one.
    const fn has_area(&self) -> bool {
        self.config.width > 0 && self.config.height > 0
    }

    /// Applies the configuration to the surface, unless the window has no area.
    fn configure(&self) {
        if self.has_area() {
            self.surface
                .configure(&self.painter.gpu.device, &self.config);
        }
    }
}

impl Gpu {
    /// Opens a device on `instance` whose adapter can draw to `surface`, or any adapter if
    /// there is none, as for drawing into a texture.
    pub(crate) async fn open(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, RendererError> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: surface,
                ..Default::default()
            })
            .await
            .map_err(RendererError::NoAdapter)?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(RendererError::NoDevice)?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&lost);
        device.set_device_lost_callback(move |_reason, _message| {
            flag.store(true, Ordering::Relaxed);
        });
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            lost,
        })
    }
}

impl Painter {
    /// A painter on `gpu` whose pipeline writes `view_format`.
    ///
    /// # Errors
    ///
    /// [`RendererError::FontUnreadable`] if the built-in font doesn't load.
    pub(crate) fn new(gpu: Gpu, view_format: wgpu::TextureFormat) -> Result<Self, RendererError> {
        let device = &gpu.device;
        let tessellator = Tessellator::for_device(device.limits().max_texture_dimension_2d)?;
        let atlas_texture = create_atlas(device, tessellator.atlas().size());
        let bind_group_layout = create_bind_group_layout(device);
        let bind_group = create_bind_group(device, &bind_group_layout, &atlas_texture);
        let pipeline = create_pipeline(device, &bind_group_layout, view_format);
        Ok(Self {
            gpu,
            view_format,
            pipeline,
            tessellator,
            atlas_texture,
            bind_group_layout,
            bind_group,
        })
    }

    /// Makes the pipeline again for `view_format`, if it writes another.
    fn set_view_format(&mut self, view_format: wgpu::TextureFormat) {
        if view_format != self.view_format {
            self.view_format = view_format;
            self.pipeline = create_pipeline(&self.gpu.device, &self.bind_group_layout, view_format);
        }
    }

    /// Sets the scale factor from logical pixels to device pixels on the tessellator.
    pub(crate) fn set_scale_factor(&mut self, scale_factor: f64) {
        self.tessellator.set_scale_factor(scale_factor);
    }

    /// The scale factor from logical pixels to device pixels.
    pub(crate) const fn scale_factor(&self) -> f64 {
        self.tessellator.scale_factor()
    }

    /// The triangles of `commands` on a target `width` by `height` physical pixels, with the glyphs
    /// they added copied to the GPU's atlas.
    ///
    /// # Errors
    ///
    /// [`RendererError::DrawListTooLarge`] if the triangles don't fit in one vertex buffer.
    pub(crate) fn prepare(
        &mut self,
        theme: &Theme,
        commands: &[Command],
        width: u32,
        height: u32,
    ) -> Result<mesh::Triangles, RendererError> {
        let triangles = self.tessellator.triangles(theme, commands, width, height);
        self.check_fits(triangles.vertices.len())?;
        self.copy_atlas();
        Ok(triangles)
    }

    /// Makes a new atlas texture and bind group when the atlas has grown to `size`. The grown
    /// atlas marks all its rows changed, so the copy after this fills the new texture.
    fn resize_atlas_texture(&mut self, size: u32) {
        if size == self.atlas_texture.width() {
            return;
        }
        self.atlas_texture = create_atlas(&self.gpu.device, size);
        self.bind_group = create_bind_group(
            &self.gpu.device,
            &self.bind_group_layout,
            &self.atlas_texture,
        );
    }

    /// Copies the rows of the atlas that changed since the last frame to the GPU.
    fn copy_atlas(&mut self) {
        let size = self.tessellator.atlas().size();
        self.resize_atlas_texture(size);
        let atlas = self.tessellator.atlas_mut();
        let Some(rows) = atlas.take_changed_rows() else {
            return;
        };
        let row_bytes = size as usize;
        let bytes = (rows.start as usize * row_bytes)..(rows.end as usize * row_bytes);
        let Some(coverage) = atlas.coverage().get(bytes) else {
            return;
        };
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: rows.start,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            coverage,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: size,
                height: rows.end - rows.start,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Checks that `vertices` vertices fit in one vertex buffer, and that a draw call can count
    /// them.
    fn check_fits(&self, vertices: usize) -> Result<(), RendererError> {
        let bytes = vertices
            .checked_mul(mesh::VERTEX_SIZE)
            .and_then(|bytes| u64::try_from(bytes).ok());
        let fits = bytes.is_some_and(|bytes| bytes <= self.gpu.device.limits().max_buffer_size);
        if fits && u32::try_from(vertices).is_ok() {
            Ok(())
        } else {
            Err(RendererError::DrawListTooLarge)
        }
    }

    /// Records the render pass that clears `view` to `theme`'s [`ColorToken::Background`] and
    /// draws `triangles`, a draw call for each batch with its scissor rectangle, and sends it to
    /// the GPU.
    pub(crate) fn submit(
        &self,
        view: &wgpu::TextureView,
        theme: &Theme,
        triangles: &mesh::Triangles,
    ) {
        let background = theme.color(ColorToken::Background);
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let buffer = (!triangles.vertices.is_empty()).then(|| {
            self.gpu
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(LABEL),
                    contents: &mesh::to_bytes(&triangles.vertices),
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
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                draw_batches(&mut pass, &triangles.batches);
            }
        }
        self.gpu.queue.submit([encoder.finish()]);
    }
}

/// A new surface for `window` on `gpu`'s instance, which `gpu`'s adapter can draw to.
fn create_surface(
    gpu: &Gpu,
    window: &Arc<dyn SurfaceWindow>,
) -> Result<wgpu::Surface<'static>, RendererError> {
    let surface = gpu
        .instance
        .create_surface(Arc::clone(window))
        .map_err(RendererError::CreateSurface)?;
    if gpu.adapter.is_surface_supported(&surface) {
        Ok(surface)
    } else {
        Err(RendererError::UnsupportedSurface)
    }
}

/// The configuration of `surface` at `width` by `height` pixels, and the format the pipeline
/// writes to it ([`plain_format`]).
fn surface_config(
    gpu: &Gpu,
    surface: &wgpu::Surface<'_>,
    width: u32,
    height: u32,
) -> Result<(wgpu::SurfaceConfiguration, wgpu::TextureFormat), RendererError> {
    let mut config = surface
        .get_default_config(&gpu.adapter, width, height)
        .ok_or(RendererError::UnsupportedSurface)?;
    let formats = surface.get_capabilities(&gpu.adapter).formats;
    let view_format = plain_format(&mut config, &formats);
    Ok((config, view_format))
}

/// Draws each of `batches` with its scissor rectangle. The caller has checked that the vertex
/// count fits a `u32`, so every batch's range does too.
fn draw_batches(pass: &mut wgpu::RenderPass<'_>, batches: &[mesh::Batch]) {
    for batch in batches {
        let range = &batch.vertices;
        let (Ok(start), Ok(end)) = (u32::try_from(range.start), u32::try_from(range.end)) else {
            continue;
        };
        let mesh::Scissor {
            x,
            y,
            width,
            height,
        } = batch.scissor;
        pass.set_scissor_rect(x, y, width, height);
        pass.draw(start..end, 0..1);
    }
}

/// Picks the format the renderer draws in, one that stores sRGB bytes unchanged, and sets up
/// `config` for it. A surface format without sRGB encoding is the first choice. Otherwise the
/// surface keeps its format, and the renderer draws through a view without the encoding.
fn plain_format(
    config: &mut wgpu::SurfaceConfiguration,
    available: &[wgpu::TextureFormat],
) -> wgpu::TextureFormat {
    if let Some(plain) = available.iter().find(|format| !format.has_srgb_suffix()) {
        config.format = *plain;
    }
    let view_format = config.format.remove_srgb_suffix();
    if view_format != config.format {
        config.view_formats.push(view_format);
    }
    view_format
}

/// The texture the glyph atlas is copied into, `size` texels a side and one byte of coverage
/// per texel.
fn create_atlas(device: &wgpu::Device, size: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(LABEL),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// The layout of what the shader reads besides its vertices: the atlas and its sampler.
fn create_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(LABEL),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                count: None,
            },
        ],
    })
}

/// Binds `atlas` with a sampler that reads the nearest texel. Glyph quads sit on whole pixels
/// and are as large as their masks, so each pixel reads exactly one texel.
fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    atlas: &wgpu::Texture,
) -> wgpu::BindGroup {
    let view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(LABEL),
        ..Default::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(LABEL),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    })
}

/// The pipeline that fills triangles of [`mesh::Vertex`]es into a `format` target, blending
/// with straight alpha.
fn create_pipeline(
    device: &wgpu::Device,
    bind_group_layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(LABEL),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(LABEL),
        bind_group_layouts: &[Some(bind_group_layout)],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4];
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
