//! The session's messages, sent to real windows from another thread, as Windows sends them.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::windows::EventLoopBuilderExtWindows as _;
use winit::window::WindowId;

use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_QUERYENDSESSION};

use super::*;

/// How long the test waits for the event loop before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a `CloseRequested` asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Close {
    ByUser,
    SessionEnded,
}

/// An app with two windows that records the closes it was asked for.
struct TwoWindows {
    windows: Vec<Window>,
    opened: mpsc::Sender<Vec<usize>>,
    closes: mpsc::Sender<Close>,
}

impl ApplicationHandler<()> for TwoWindows {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attributes = Window::default_attributes().with_visible(false);
        self.windows = (0..2)
            .map(|_| event_loop.create_window(attributes.clone()).unwrap())
            .collect();
        let handles = self.windows.iter().map(|window| {
            watch(window);
            let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw() else {
                panic!("a Win32 window");
            };
            handle.hwnd.get().cast_unsigned()
        });
        self.opened.send(handles.collect()).unwrap();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            let close = if has_ended() {
                Close::SessionEnded
            } else {
                Close::ByUser
            };
            self.closes.send(close).unwrap();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, (): ()) {
        event_loop.exit();
    }
}

/// Sends `message` to the window `window` and returns its answer, once it gave one.
#[expect(unsafe_code, reason = "the test sends a window its messages")]
fn send(window: usize, message: u32, wparam: WPARAM) -> LRESULT {
    // SAFETY: the window is open until the test ends the loop, and the message carries no data.
    unsafe { SendMessageW(std::ptr::without_provenance_mut(window), message, wparam, 0) }
}

#[test]
fn a_sessions_end_reaches_the_app_before_windows_gets_its_answer() {
    let (opened, windows) = mpsc::channel();
    let (closes, asked_to_close) = mpsc::channel();
    let (started, proxy) = mpsc::channel();
    let app = thread::spawn(move || {
        let event_loop = EventLoop::<()>::with_user_event()
            .with_any_thread(true)
            .build()
            .unwrap();
        started.send(event_loop.create_proxy()).unwrap();
        let mut app = TwoWindows {
            windows: Vec::new(),
            opened,
            closes,
        };
        event_loop.run_app(&mut app).unwrap();
    });
    let proxy = proxy.recv_timeout(PATIENCE).unwrap();
    let windows = windows.recv_timeout(PATIENCE).unwrap();

    // On a thread of its own, so a loop that never answers fails the test instead of hanging it.
    let (answered, answers) = mpsc::channel();
    thread::spawn(move || {
        for &window in &windows {
            answered.send(send(window, WM_QUERYENDSESSION, 0)).unwrap();
        }
        answered.send(send(windows[0], WM_ENDSESSION, 0)).unwrap();
        answered.send(send(windows[0], WM_CLOSE, 0)).unwrap();
        for &window in &windows {
            answered.send(send(window, WM_ENDSESSION, 1)).unwrap();
        }
    });
    let answer = || answers.recv_timeout(PATIENCE).unwrap();

    assert_eq!([answer(), answer()], [1, 1], "each window lets it end");
    answer(); // the cancelled end
    answer(); // the user's close
    assert_eq!(
        asked_to_close.try_recv(),
        Ok(Close::ByUser),
        "after a cancelled end, only the user's own close reaches the app"
    );
    for which in ["first", "second"] {
        assert_eq!(answer(), 0, "the {which} window answers");
        assert_eq!(
            asked_to_close.try_recv(),
            Ok(Close::SessionEnded),
            "the app heard of it through the {which} window before the answer"
        );
    }
    proxy.send_event(()).unwrap();
    app.join().unwrap();
}
