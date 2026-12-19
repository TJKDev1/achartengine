use achart_workspace::{FramePosition, FrameSize, WindowFrame};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::window::{Fullscreen, WindowAttributes};

use super::{
    MIN_VISIBLE, Monitor, Seen, fitted, framed, next_frame, opening, placed, seen_size,
    still_settling,
};

/// A 1920 by 1080 monitor at 100% scale with its top-left corner at `x`, `y`.
const fn monitor(x: i32, y: i32) -> Monitor {
    Monitor {
        x,
        y,
        width: 1920,
        height: 1080,
        scale: 1.0,
    }
}

const PRIMARY: Monitor = monitor(0, 0);
/// A monitor left of the primary one, as Windows and macOS put one there.
const LEFT: Monitor = monitor(-1920, 0);

const fn at(x: i32, y: i32) -> FramePosition {
    FramePosition { x, y }
}

const fn size(width: u32, height: u32) -> FrameSize {
    FrameSize { width, height }
}

#[test]
fn a_position_on_an_attached_monitor_stays() {
    for (case, position, monitors) in [
        ("on the primary", at(100, 50), &[PRIMARY, LEFT][..]),
        ("on the left monitor", at(-1800, 100), &[PRIMARY, LEFT]),
        ("hanging off the left edge", at(-500, 0), &[PRIMARY]),
        ("Windows' maximized border", at(-8, -8), &[PRIMARY]),
        (
            "on the bottom-right edge",
            at(1920 - 32, 1080 - 32),
            &[PRIMARY],
        ),
    ] {
        assert_eq!(
            placed(position, Some(size(800, 600)), monitors, Some(PRIMARY)),
            Some(position),
            "{case}"
        );
    }
}

#[test]
fn a_position_on_no_attached_monitor_moves_onto_the_primary() {
    let centred = at((1920 - 800) / 2, (1080 - 600) / 2);
    for (case, position) in [
        ("on a monitor unplugged since", at(-1800, 100)),
        ("far off to the right", at(5000, 0)),
        ("above every monitor", at(0, -2000)),
        ("one pixel short of enough", at(1920 - 31, 100)),
        ("one pixel short below", at(100, 1080 - 31)),
        ("left by one pixel too many", at(-800 + 31, 100)),
    ] {
        assert_eq!(
            placed(position, Some(size(800, 600)), &[PRIMARY], Some(PRIMARY)),
            Some(centred),
            "{case}"
        );
    }
}

#[test]
fn the_overlap_counts_the_size_at_the_monitors_scale() {
    // 600 logical pixels are 1200 physical at 200%, so 500 of them reach onto the monitor.
    let retina = Monitor {
        scale: 2.0,
        ..PRIMARY
    };
    let position = at(-700, 0);
    assert_eq!(
        placed(position, Some(size(600, 400)), &[retina], Some(retina)),
        Some(position),
        "at 200%"
    );
    assert_ne!(
        placed(position, Some(size(600, 400)), &[PRIMARY], Some(PRIMARY)),
        Some(position),
        "at 100% the window ends 100 pixels left of the monitor"
    );
}

#[test]
fn a_moved_window_is_centred_on_the_primary_or_put_in_its_corner() {
    let primary = monitor(100, 200);
    let gone = at(-5000, -5000);
    assert_eq!(
        placed(gone, Some(size(800, 600)), &[primary], Some(primary)),
        Some(at(100 + 560, 200 + 240)),
        "centred"
    );
    assert_eq!(
        placed(gone, Some(size(4000, 600)), &[primary], Some(primary)),
        Some(at(100, 200 + 240)),
        "too wide: at the left edge"
    );
    let side = i32::try_from(MIN_VISIBLE).unwrap();
    assert_eq!(
        placed(gone, None, &[primary], Some(primary)),
        Some(at(100 + (1920 - side) / 2, 200 + (1080 - side) / 2)),
        "no size: counted as the smallest visible square"
    );
}

#[test]
fn without_a_primary_the_first_monitor_takes_the_window() {
    let monitors = [monitor(3000, 0), PRIMARY];
    assert_eq!(
        placed(at(-5000, 0), Some(size(1920, 1080)), &monitors, None),
        Some(at(3000, 0))
    );
}

#[test]
fn without_a_monitor_the_system_places_the_window() {
    assert_eq!(placed(at(10, 10), Some(size(800, 600)), &[], None), None);
}

#[test]
fn a_small_window_needs_all_of_itself_on_a_monitor() {
    assert_eq!(
        placed(at(1900, 10), Some(size(20, 20)), &[PRIMARY], Some(PRIMARY)),
        Some(at(1900, 10)),
        "20 pixels wide and wholly on it"
    );
    assert_ne!(
        placed(at(1901, 10), Some(size(20, 20)), &[PRIMARY], Some(PRIMARY)),
        Some(at(1901, 10)),
        "one pixel off"
    );
}

const NORMAL: Seen = Seen {
    size: Some(size(1024, 768)),
    position: Some(at(40, 60)),
    maximized: false,
    full_screen: false,
    minimized: false,
};

const SAVED: WindowFrame = WindowFrame {
    size: Some(size(800, 600)),
    position: Some(at(10, 20)),
    maximized: false,
    full_screen: false,
};

#[test]
fn a_normal_window_saves_what_the_system_says() {
    assert_eq!(
        next_frame(SAVED, NORMAL),
        WindowFrame {
            size: NORMAL.size,
            position: NORMAL.position,
            maximized: false,
            full_screen: false,
        }
    );
}

#[test]
fn a_maximized_or_full_screen_window_keeps_its_last_bounds() {
    for (case, maximized, full_screen) in [
        ("maximized", true, false),
        ("full screen", false, true),
        ("both", true, true),
    ] {
        let seen = Seen {
            maximized,
            full_screen,
            ..NORMAL
        };
        assert_eq!(
            next_frame(SAVED, seen),
            WindowFrame {
                maximized,
                full_screen,
                ..SAVED
            },
            "{case}"
        );
    }
}

#[test]
fn restoring_a_maximized_window_clears_its_state() {
    let maximized = WindowFrame {
        maximized: true,
        full_screen: true,
        ..SAVED
    };
    let restored = next_frame(maximized, NORMAL);
    assert!(!restored.maximized, "not maximized");
    assert!(!restored.full_screen, "not full screen");
}

#[test]
fn a_minimized_window_keeps_everything() {
    let seen = Seen {
        size: None,
        position: Some(at(-32000, -32000)),
        minimized: true,
        ..NORMAL
    };
    assert_eq!(next_frame(SAVED, seen), SAVED);
}

#[test]
fn what_the_system_doesnt_say_is_kept_or_left_unknown() {
    let wayland = Seen {
        position: None,
        ..NORMAL
    };
    assert_eq!(
        next_frame(SAVED, wayland).position,
        SAVED.position,
        "no position"
    );
    assert_eq!(
        next_frame(WindowFrame::NONE, wayland).position,
        None,
        "never a position"
    );
    let empty = Seen {
        size: None,
        ..NORMAL
    };
    assert_eq!(next_frame(SAVED, empty).size, SAVED.size, "no size");
}

#[test]
fn a_size_larger_than_the_monitor_shrinks_to_fit() {
    let retina = Monitor {
        scale: 2.0,
        ..PRIMARY
    };
    for (case, saved, monitor, fit) in [
        ("fits", size(800, 600), PRIMARY, size(800, 600)),
        ("too wide", size(5120, 600), PRIMARY, size(1920, 600)),
        ("too tall", size(800, 2880), PRIMARY, size(800, 1080)),
        ("too large at 200%", size(1280, 720), retina, size(960, 540)),
        (
            "the largest size",
            size(u32::MAX, u32::MAX),
            PRIMARY,
            size(1920, 1080),
        ),
    ] {
        assert_eq!(fitted(saved, &monitor), fit, "{case}");
    }
}

#[test]
fn a_window_opens_fitted_to_the_monitor_its_position_is_on() {
    let small = Monitor {
        width: 1280,
        height: 800,
        ..LEFT
    };
    let frame = WindowFrame {
        size: Some(size(1600, 900)),
        position: Some(at(-1900, 0)),
        ..WindowFrame::NONE
    };
    assert_eq!(
        opening(frame, &[PRIMARY, small], Some(PRIMARY)),
        (Some(size(1280, 800)), Some(at(-1900, 0))),
        "fitted to the small monitor it stays on"
    );
    let gone = WindowFrame {
        position: Some(at(-5000, 0)),
        size: Some(size(4000, 3000)),
        ..frame
    };
    assert_eq!(
        opening(gone, &[PRIMARY], Some(PRIMARY)),
        (Some(size(1920, 1080)), Some(at(0, 0))),
        "fitted to the primary it moves onto"
    );
    let no_position = WindowFrame {
        position: None,
        ..frame
    };
    assert_eq!(
        opening(no_position, &[small, PRIMARY], Some(PRIMARY)),
        (Some(size(1600, 900)), None),
        "fitted to the primary without a position"
    );
    assert_eq!(
        opening(frame, &[], None),
        (frame.size, None),
        "kept without a monitor"
    );
    assert_eq!(
        opening(WindowFrame::NONE, &[PRIMARY], Some(PRIMARY)),
        (None, None),
        "nothing saved"
    );
}

#[test]
fn a_window_restored_maximized_waits_until_the_system_says_so() {
    let maximized = Seen {
        maximized: true,
        ..NORMAL
    };
    let full_screen = Seen {
        full_screen: true,
        ..NORMAL
    };
    for (case, settling, seen, still) in [
        ("not yet maximized", true, NORMAL, true),
        ("maximized now", true, maximized, false),
        ("full screen now", true, full_screen, false),
        ("not settling", false, NORMAL, false),
        ("settled and maximized", false, maximized, false),
    ] {
        assert_eq!(still_settling(settling, seen), still, "{case}");
    }
}

#[test]
fn a_size_with_no_area_isnt_seen() {
    for (case, physical, seen) in [
        ("both zero", PhysicalSize::new(0, 0), None),
        ("zero width", PhysicalSize::new(0, 600), None),
        ("zero height", PhysicalSize::new(800, 0), None),
        ("one by one", PhysicalSize::new(1, 1), Some(size(1, 1))),
        ("one wide", PhysicalSize::new(1, 600), Some(size(1, 600))),
        ("one high", PhysicalSize::new(800, 1), Some(size(800, 1))),
    ] {
        assert_eq!(seen_size(physical, 1.0), seen, "{case}");
    }
}

#[test]
fn a_seen_size_is_in_logical_pixels() {
    assert_eq!(
        seen_size(PhysicalSize::new(1600, 900), 2.0),
        Some(size(800, 450)),
        "at 200%"
    );
    assert_eq!(
        seen_size(PhysicalSize::new(1600, 900), f64::NAN),
        Some(size(1600, 900)),
        "a broken scale counts as 100%"
    );
}

#[test]
fn the_attributes_carry_the_frame() {
    let frame = WindowFrame {
        size: Some(size(800, 600)),
        position: Some(at(-1800, 100)),
        maximized: true,
        full_screen: true,
    };
    let attributes = framed(
        WindowAttributes::default(),
        frame,
        &[PRIMARY, LEFT],
        Some(PRIMARY),
    );
    assert_eq!(
        attributes.inner_size,
        Some(LogicalSize::new(800, 600).into()),
        "size"
    );
    assert_eq!(
        attributes.position,
        Some(PhysicalPosition::new(-1800, 100).into()),
        "position"
    );
    assert!(attributes.maximized, "maximized");
    assert_eq!(
        attributes.fullscreen,
        Some(Fullscreen::Borderless(None)),
        "full screen"
    );
}

#[test]
fn attributes_without_a_frame_leave_the_system_to_choose() {
    let attributes = framed(
        WindowAttributes::default(),
        WindowFrame::NONE,
        &[PRIMARY],
        Some(PRIMARY),
    );
    assert_eq!(attributes.inner_size, None, "size");
    assert_eq!(attributes.position, None, "position");
    assert!(!attributes.maximized, "maximized");
    assert_eq!(attributes.fullscreen, None, "full screen");
}
