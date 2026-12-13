//! What the renderer does when the window's surface gives it no frame to draw into.
//!
//! The renderer asks the surface for each frame, and wgpu's answer says what went wrong when
//! there is none. This module decides what to do about each answer, apart from the GPU, so that
//! tests can check the decisions without one.

use crate::RendererError;

/// How often the renderer asks the surface for a frame before it gives up. Each fix gets a
/// try, and two fixes in a row cover a surface that is outdated and then lost.
pub(crate) const TRIES: usize = 3;

/// Why the surface gave no frame: wgpu's `CurrentSurfaceTexture` without the frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoFrame {
    /// The frame didn't come in time.
    Timeout,
    /// The window is hidden, such as minimised or covered.
    Occluded,
    /// The window changed, so the surface's configuration no longer fits it.
    Outdated,
    /// The surface is gone, and has to be made again from the window.
    Lost,
    /// wgpu reported a validation error, which a lost device causes too.
    Validation,
}

/// What the renderer does about a [`NoFrame`].
#[derive(Debug)]
pub(crate) enum Recovery {
    /// Draws nothing this time. The next redraw asks again.
    Skip,
    /// Configures the surface again and asks once more.
    Configure,
    /// Makes a new surface for the window, configures it and asks once more.
    Remake,
    /// Gives up on the frame with this error.
    Fail(RendererError),
}

/// Whether the GPU device still works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Device {
    Working,
    /// wgpu's device-lost callback ran: nothing drawn on the device shows again.
    Lost,
}

/// Whether the renderer may ask the surface for the frame again after this try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// Another try follows.
    NotLast,
    /// The [`TRIES`]th try.
    Last,
}

impl Attempt {
    /// The `number`th try, counting from 1.
    pub(crate) const fn of(number: usize) -> Self {
        if number >= TRIES {
            Self::Last
        } else {
            Self::NotLast
        }
    }
}

/// What to do about `no_frame` on `device`, on try `attempt`.
///
/// A lost device fails every frame with [`RendererError::DeviceLost`], whatever the surface
/// said, since nothing drawn on it shows. wgpu's advice for a lost surface is to make it again
/// from the window, so the renderer gives up with [`RendererError::SurfaceLost`] only when the
/// surface is still lost on the last try.
pub(crate) const fn recovery(no_frame: NoFrame, device: Device, attempt: Attempt) -> Recovery {
    if let Device::Lost = device {
        return Recovery::Fail(RendererError::DeviceLost);
    }
    match (no_frame, attempt) {
        (NoFrame::Timeout | NoFrame::Occluded, _) | (NoFrame::Outdated, Attempt::Last) => {
            Recovery::Skip
        }
        (NoFrame::Outdated, Attempt::NotLast) => Recovery::Configure,
        (NoFrame::Lost, Attempt::NotLast) => Recovery::Remake,
        (NoFrame::Lost, Attempt::Last) => Recovery::Fail(RendererError::SurfaceLost),
        (NoFrame::Validation, _) => Recovery::Fail(RendererError::SurfaceInvalid),
    }
}

#[cfg(test)]
mod tests {
    use super::{Attempt, Device, NoFrame, Recovery, TRIES, recovery};
    use crate::RendererError;

    /// A short name for a recovery, since `RendererError` can't be compared.
    fn name(recovery: &Recovery) -> &'static str {
        match recovery {
            Recovery::Skip => "skip",
            Recovery::Configure => "configure",
            Recovery::Remake => "remake",
            Recovery::Fail(RendererError::DeviceLost) => "device lost",
            Recovery::Fail(RendererError::SurfaceLost) => "surface lost",
            Recovery::Fail(RendererError::SurfaceInvalid) => "surface invalid",
            Recovery::Fail(
                RendererError::CreateSurface(_)
                | RendererError::NoAdapter(_)
                | RendererError::NoDevice(_)
                | RendererError::UnsupportedSurface
                | RendererError::DrawListTooLarge
                | RendererError::FontUnreadable
                | RendererError::TextureSize { .. },
            ) => "another error",
        }
    }

    #[test]
    fn only_the_last_try_is_last() {
        let attempts: Vec<Attempt> = (1..=TRIES).map(Attempt::of).collect();
        assert_eq!(
            attempts,
            [Attempt::NotLast, Attempt::NotLast, Attempt::Last],
            "three tries"
        );
    }

    #[test]
    fn each_answer_of_the_surface_has_its_recovery() {
        use Attempt::{Last, NotLast};
        let all = [
            NoFrame::Timeout,
            NoFrame::Occluded,
            NoFrame::Outdated,
            NoFrame::Lost,
            NoFrame::Validation,
        ];
        let cases = [
            (NoFrame::Timeout, NotLast, "skip"),
            (NoFrame::Timeout, Last, "skip"),
            (NoFrame::Occluded, NotLast, "skip"),
            (NoFrame::Occluded, Last, "skip"),
            (NoFrame::Outdated, NotLast, "configure"),
            (NoFrame::Outdated, Last, "skip"),
            (NoFrame::Lost, NotLast, "remake"),
            (NoFrame::Lost, Last, "surface lost"),
            (NoFrame::Validation, NotLast, "surface invalid"),
            (NoFrame::Validation, Last, "surface invalid"),
        ];
        for (no_frame, attempt, expected) in cases {
            let answer = recovery(no_frame, Device::Working, attempt);
            assert_eq!(
                name(&answer),
                expected,
                "{no_frame:?} on the {attempt:?} try"
            );
        }
        for no_frame in all {
            for attempt in [NotLast, Last] {
                let answer = recovery(no_frame, Device::Lost, attempt);
                assert_eq!(
                    name(&answer),
                    "device lost",
                    "{no_frame:?} on a lost device, {attempt:?} try"
                );
            }
        }
    }
}
