//! Copy a frame on the draw queue and read it on a worker.

use core::fmt;
use core::time::Duration;
use std::sync::mpsc;

use super::TextureRenderer;
use crate::Gpu;
use crate::frame::Device;
use crate::renderer::LABEL;

/// A copy of one frame. Move it to a worker and call [`finish`](Self::finish).
/// The renderer can draw another frame or be dropped in the meantime.
#[derive(Debug)]
#[must_use]
pub struct TextureReadback {
    gpu: Gpu,
    buffer: wgpu::Buffer,
    submission: wgpu::SubmissionIndex,
    rows: Rows,
}

/// Why the renderer couldn't copy or read a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadbackError {
    /// The padded rows exceed the caller's or device's limit, or the bytes don't fit in memory.
    TooLarge,
    /// The device shared by the renderers was lost.
    DeviceLost,
    /// The GPU didn't finish the copy or make the buffer readable in time.
    Unavailable,
}

impl fmt::Display for ReadbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "the frame doesn't fit in the readback buffer",
            Self::DeviceLost => "the GPU device was lost",
            Self::Unavailable => "couldn't read the frame from the GPU",
        })
    }
}

impl std::error::Error for ReadbackError {}

impl TextureRenderer {
    /// Queues a copy of the current texture without waiting for the GPU.
    ///
    /// Call after [`draw`](Self::draw). `max_bytes` bounds the staging buffer, including
    /// the padding that rounds each row up to a multiple of 256 bytes. The packed result
    /// takes at most that many more bytes on the worker.
    ///
    /// # Errors
    ///
    /// Fails if the device was lost, the buffer exceeds `max_bytes` or the GPU's limit,
    /// or the GPU rejects the submission.
    pub fn begin_readback(&self, max_bytes: u64) -> Result<TextureReadback, ReadbackError> {
        let gpu = &self.painter.gpu;
        if gpu.device_state() == Device::Lost {
            return Err(ReadbackError::DeviceLost);
        }
        let size = self.texture.size();
        let limit = max_bytes.min(gpu.device.limits().max_buffer_size);
        let rows = Rows::new(size.width, size.height, limit)?;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(LABEL),
            size: rows.size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(rows.stride),
                    ..Default::default()
                },
            },
            size,
        );
        let submission = gpu
            .queue
            .submit([encoder.finish()])
            .ok_or(ReadbackError::Unavailable)?;
        Ok(TextureReadback {
            gpu: gpu.clone(),
            buffer,
            submission,
            rows,
        })
    }
}

impl TextureReadback {
    /// Waits for this copy and returns tightly packed RGBA8 bytes, top row first.
    /// The colour channels hold the sRGB bytes the renderer drew.
    ///
    /// # Errors
    ///
    /// Fails if the device was lost, the bytes don't fit in memory or the GPU can't
    /// make the buffer readable. Each wait (submission and map callback) lasts at
    /// most `timeout`.
    pub fn finish(self, timeout: Duration) -> Result<Vec<u8>, ReadbackError> {
        let (sender, receiver) = mpsc::channel();
        self.buffer
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let _sent = sender.send(result);
            });
        let poll = self.gpu.device.poll(wgpu::PollType::Wait {
            submission_index: Some(self.submission),
            timeout: Some(timeout),
        });
        if self.gpu.device_state() == Device::Lost {
            return Err(ReadbackError::DeviceLost);
        }
        poll.map_err(|_error| ReadbackError::Unavailable)?;
        // A window on the same device may be running the callback on another thread.
        receiver
            .recv_timeout(timeout)
            .map_err(|_error| ReadbackError::Unavailable)?
            .map_err(|_error| ReadbackError::Unavailable)?;
        let mapped = self
            .buffer
            .get_mapped_range(..)
            .map_err(|_error| ReadbackError::Unavailable)?;
        let bytes = self.rows.pack(&mapped);
        drop(mapped);
        self.buffer.unmap();
        bytes
    }
}

#[derive(Debug)]
struct Rows {
    width_bytes: u32,
    stride: u32,
    size: u64,
}

impl Rows {
    fn new(width: u32, height: u32, limit: u64) -> Result<Self, ReadbackError> {
        let width_bytes = width.checked_mul(4).ok_or(ReadbackError::TooLarge)?;
        let stride = width_bytes
            .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or(ReadbackError::TooLarge)?;
        let size = u64::from(stride) * u64::from(height);
        if size == 0 || size > limit || isize::try_from(size).is_err() {
            return Err(ReadbackError::TooLarge);
        }
        Ok(Self {
            width_bytes,
            stride,
            size,
        })
    }

    fn pack(&self, mapped: &[u8]) -> Result<Vec<u8>, ReadbackError> {
        if u64::try_from(mapped.len()) != Ok(self.size) {
            return Err(ReadbackError::Unavailable);
        }
        let width = usize::try_from(self.width_bytes).map_err(|_error| ReadbackError::TooLarge)?;
        let stride = usize::try_from(self.stride).map_err(|_error| ReadbackError::TooLarge)?;
        let mut bytes = Vec::new();
        // Each row contributes at most its stride, so the result fits in the mapped length.
        bytes
            .try_reserve_exact(mapped.len() / stride * width)
            .map_err(|_error| ReadbackError::TooLarge)?;
        for row in mapped.chunks_exact(stride) {
            bytes.extend_from_slice(row.get(..width).ok_or(ReadbackError::Unavailable)?);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{ReadbackError, Rows, TextureReadback};

    #[test]
    fn a_worker_can_own_the_copy() {
        fn sent_to_worker<T: Send + 'static>() {}
        sent_to_worker::<TextureReadback>();
    }

    #[test]
    fn the_limit_includes_padding_on_every_row() {
        for (width, stride) in [(1, 256), (63, 256), (64, 256), (65, 512)] {
            let size = u64::from(stride) * 3;
            let rows = Rows::new(width, 3, size).unwrap();
            assert_eq!(rows.width_bytes, width * 4, "width {width}");
            assert_eq!(rows.stride, stride, "width {width}");
            assert_eq!(rows.size, size, "width {width}");
            assert_eq!(
                Rows::new(width, 3, size - 1).unwrap_err(),
                ReadbackError::TooLarge,
                "width {width}"
            );
        }
    }

    #[test]
    fn empty_or_overflowing_rows_fail_before_allocation() {
        for (width, height) in [
            (0, 1),
            (1, 0),
            (u32::MAX, 1),
            (u32::MAX / 4, 1),
            (u32::MAX / 4 - 63, u32::MAX),
        ] {
            assert_eq!(
                Rows::new(width, height, u64::MAX).unwrap_err(),
                ReadbackError::TooLarge,
                "{width} by {height}"
            );
        }
    }

    #[test]
    fn packing_keeps_channel_and_row_order_and_skips_padding() {
        let rows = Rows::new(1, 2, 512).unwrap();
        let mut mapped = vec![1, 2, 3, 4];
        mapped.resize(256, 99);
        mapped.extend_from_slice(&[5, 6, 7, 8]);
        mapped.resize(512, 88);
        assert_eq!(rows.pack(&mapped).unwrap(), [1, 2, 3, 4, 5, 6, 7, 8]);
        mapped.pop();
        assert_eq!(rows.pack(&mapped), Err(ReadbackError::Unavailable));
    }

    #[test]
    fn aligned_rows_keep_every_byte() {
        let rows = Rows::new(64, 2, 512).unwrap();
        let mapped: Vec<_> = (0..=255).chain((0..=255).rev()).collect();
        assert_eq!(rows.pack(&mapped).unwrap(), mapped);
    }

    #[test]
    fn errors_explain_the_failure() {
        for (error, message) in [
            (
                ReadbackError::TooLarge,
                "the frame doesn't fit in the readback buffer",
            ),
            (ReadbackError::DeviceLost, "the GPU device was lost"),
            (
                ReadbackError::Unavailable,
                "couldn't read the frame from the GPU",
            ),
        ] {
            assert_eq!(error.to_string(), message, "{error:?}");
        }
    }
}
