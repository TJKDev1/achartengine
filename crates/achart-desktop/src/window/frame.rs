//! Where a window opens and how large, and what the loop tells the app when that changes
//! (#334). Sizes are logical pixels and positions physical pixels of the virtual screen, as
//! [`WindowFrame`] says why.

use achart_workspace::{FramePosition, FrameSize, WindowFrame};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowAttributes};

use super::{logical_size, sanitize_scale};

/// How much of a window, in physical pixels each way, has to be on a monitor for the window to
/// count as on it. A sliver of a few pixels can't be grabbed with the pointer; 32 is about the
/// height of a title bar at 100% scale.
const MIN_VISIBLE: u32 = 32;

/// A monitor's bounds in the virtual screen, in physical pixels, and its scale.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Monitor {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    /// Logical to physical pixels on this monitor.
    scale: f64,
}

impl Monitor {
    fn of(handle: &MonitorHandle) -> Self {
        let position = handle.position();
        let size = handle.size();
        Self {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
            scale: sanitize_scale(handle.scale_factor()),
        }
    }
}

/// `attributes` with the size, position and state of `frame`, among the monitors
/// `event_loop` lists ([`framed`]). Wayland ignores the position: it doesn't let a window
/// choose where it opens.
pub(super) fn with_frame(
    attributes: WindowAttributes,
    frame: WindowFrame,
    event_loop: &ActiveEventLoop,
) -> WindowAttributes {
    let monitors: Vec<Monitor> = event_loop
        .available_monitors()
        .map(|handle| Monitor::of(&handle))
        .collect();
    let primary = event_loop
        .primary_monitor()
        .map(|handle| Monitor::of(&handle));
    framed(attributes, frame, &monitors, primary)
}

/// `attributes` with the size, position and state of `frame` among `monitors`. The size
/// shrinks to fit the monitor the window opens on ([`fitted`]), and a saved position on no
/// monitor attached now moves onto the primary one ([`placed`]).
fn framed(
    attributes: WindowAttributes,
    frame: WindowFrame,
    monitors: &[Monitor],
    primary: Option<Monitor>,
) -> WindowAttributes {
    let (size, position) = opening(frame, monitors, primary);
    let mut attributes = attributes.with_maximized(frame.maximized);
    if let Some(size) = size {
        attributes = attributes.with_inner_size(LogicalSize::new(size.width, size.height));
    }
    if let Some(at) = position {
        attributes = attributes.with_position(PhysicalPosition::new(at.x, at.y));
    }
    if frame.full_screen {
        // `None` fills the monitor the window opens on, which the position above picks.
        attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
    }
    attributes
}

/// The size and position a window saved with `frame` opens at among `monitors`: its size
/// [`fitted`] to the monitor its saved position shows enough of, or else to the [`fallback`],
/// and its position [`placed`] with that size.
fn opening(
    frame: WindowFrame,
    monitors: &[Monitor],
    primary: Option<Monitor>,
) -> (Option<FrameSize>, Option<FramePosition>) {
    let on = frame.position.and_then(|position| {
        monitors
            .iter()
            .find(|monitor| shows_enough(position, frame.size, monitor))
            .copied()
    });
    let monitor = on.or_else(|| fallback(monitors, primary));
    let size = match monitor {
        Some(monitor) => frame.size.map(|size| fitted(size, &monitor)),
        None => frame.size,
    };
    let position = frame
        .position
        .and_then(|position| placed(position, size, monitors, primary));
    (size, position)
}

/// `size` shrunk on each side to the logical size of `monitor`, so a window saved on a larger
/// monitor, or with a size edited by hand, fits on this one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the quotient is floored and clamped into the u32 range first"
)]
fn fitted(size: FrameSize, monitor: &Monitor) -> FrameSize {
    let most = |physical: u32| {
        (f64::from(physical) / monitor.scale)
            .floor()
            .max(1.0)
            .min(f64::from(u32::MAX)) as u32
    };
    FrameSize {
        width: size.width.min(most(monitor.width)),
        height: size.height.min(most(monitor.height)),
    }
}

/// Where a window saved at `position`, `size` large, opens among `monitors`.
///
/// It opens at `position` if at least [`MIN_VISIBLE`] pixels each way are on some monitor.
/// Otherwise it is centred on the [`fallback`] monitor, or put in its top-left corner if it is
/// larger, so its title bar shows. `None` if there is no monitor, so the system places the
/// window. Without a saved size the window counts as [`MIN_VISIBLE`] square, since its size is
/// the system's choice.
fn placed(
    position: FramePosition,
    size: Option<FrameSize>,
    monitors: &[Monitor],
    primary: Option<Monitor>,
) -> Option<FramePosition> {
    if monitors
        .iter()
        .any(|monitor| shows_enough(position, size, monitor))
    {
        return Some(position);
    }
    let target = fallback(monitors, primary)?;
    let (width, height) = physical_size(size, &target);
    let centre = |start: i32, monitor_side: u32, side: i64| {
        let offset = (i64::from(monitor_side) - side).max(0) / 2;
        i32::try_from(i64::from(start) + offset).unwrap_or(start)
    };
    Some(FramePosition {
        x: centre(target.x, target.width, width),
        y: centre(target.y, target.height, height),
    })
}

/// The monitor a window goes to when its saved position is on none: `primary`, or the first
/// monitor if the system names no primary one, as X11 may not.
fn fallback(monitors: &[Monitor], primary: Option<Monitor>) -> Option<Monitor> {
    primary.or_else(|| monitors.first().copied())
}

/// Whether at least [`MIN_VISIBLE`] pixels each way of a window at `position`, `size` large at
/// `monitor`'s scale, are on `monitor`. A window smaller than that needs all of itself on it.
fn shows_enough(position: FramePosition, size: Option<FrameSize>, monitor: &Monitor) -> bool {
    let (width, height) = physical_size(size, monitor);
    let overlap = |start: i32, side: i64, monitor_start: i32, monitor_side: u32| {
        let low = i64::from(start).max(i64::from(monitor_start));
        let high =
            (i64::from(start) + side).min(i64::from(monitor_start) + i64::from(monitor_side));
        high - low >= side.min(i64::from(MIN_VISIBLE))
    };
    overlap(position.x, width, monitor.x, monitor.width)
        && overlap(position.y, height, monitor.y, monitor.height)
}

/// `size` in physical pixels at `monitor`'s scale, or [`MIN_VISIBLE`] square without one.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the product is rounded and clamped into the u32 range first"
)]
fn physical_size(size: Option<FrameSize>, monitor: &Monitor) -> (i64, i64) {
    let Some(size) = size else {
        let smallest = i64::from(MIN_VISIBLE);
        return (smallest, smallest);
    };
    let scaled = |logical: u32| {
        (f64::from(logical) * monitor.scale)
            .round()
            .max(1.0)
            .min(f64::from(u32::MAX)) as i64
    };
    (scaled(size.width), scaled(size.height))
}

/// What the system says of a window: its inner size in logical pixels and its outer position,
/// each `None` when it gives none, and its state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    size: Option<FrameSize>,
    position: Option<FramePosition>,
    maximized: bool,
    full_screen: bool,
    minimized: bool,
}

impl Seen {
    /// What `window` says of itself now. Wayland gives no position, and a window with no area,
    /// as some systems report while it is minimized, has no size.
    pub(super) fn of(window: &Window) -> Self {
        Self {
            size: seen_size(window.inner_size(), window.scale_factor()),
            position: window
                .outer_position()
                .ok()
                .map(|at| FramePosition { x: at.x, y: at.y }),
            maximized: window.is_maximized(),
            full_screen: window.fullscreen().is_some(),
            minimized: window.is_minimized().unwrap_or(false),
        }
    }
}

/// A window's physical inner `size` in logical pixels at `scale_factor`, or `None` if it has
/// no area, as some systems report while it is minimized.
fn seen_size(size: PhysicalSize<u32>, scale_factor: f64) -> Option<FrameSize> {
    let size = logical_size(size, sanitize_scale(scale_factor));
    (size.width > 0 && size.height > 0).then_some(FrameSize {
        width: size.width,
        height: size.height,
    })
}

/// The frame to save after the system said `seen` of a window whose frame was `last`.
///
/// A maximized or full-screen window keeps `last`'s size and position: those are what it gets
/// back when the user restores it, and the ones it should open at before it maximizes again.
///
/// A minimized window keeps all of `last`, since Windows moves it to -32000 and gives it no
/// size.
///
/// Otherwise the window gets what the system says, keeping `last`'s size or position where the
/// system gives none, as Wayland gives no position.
pub(super) fn next_frame(last: WindowFrame, seen: Seen) -> WindowFrame {
    if seen.minimized {
        return last;
    }
    if seen.maximized || seen.full_screen {
        return WindowFrame {
            maximized: seen.maximized,
            full_screen: seen.full_screen,
            ..last
        };
    }
    WindowFrame {
        size: seen.size.or(last.size),
        position: seen.position.or(last.position),
        maximized: false,
        full_screen: false,
    }
}

/// Whether to keep waiting for the system to confirm that a window is maximized or full
/// screen.
///
/// X11 and macOS may report the screen's size as a plain window's while they animate. Saving
/// that would lose the size the window had before, so the loop stays quiet until `seen` says the
/// window is maximized or full screen. `settling` is whether it is still waiting.
pub(super) const fn still_settling(settling: bool, seen: Seen) -> bool {
    settling && !seen.maximized && !seen.full_screen
}

#[cfg(test)]
mod tests;
