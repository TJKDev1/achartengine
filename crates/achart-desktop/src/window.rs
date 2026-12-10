//! The window and winit's event loop, which tick the host and draw the app.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use achart_core::Timestamp;
use achart_draw::Command;
use achart_draw::input::Input;
use achart_draw::theme::Theme;
use achart_frontend_wgpu::{InputTranslator, WindowRenderer};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::DesktopError;
use crate::host::Host;

/// What an app on the desktop host does in its window: which sources to wake before each step,
/// what to do with input, and what to draw.
pub trait App {
    /// Runs before each step at `now`. A source that makes data on a timer is woken here, with
    /// [`Graph::wake`](achart_core::Graph::wake) on [`Host::graph_mut`].
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn before_step(&mut self, host: &mut Host, now: Timestamp) -> Result<(), DesktopError>;

    /// Acts on `input` in a window of `size`, and says whether the window should draw again.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn input(
        &mut self,
        host: &mut Host,
        input: &Input,
        size: PhysicalSize<u32>,
    ) -> Result<bool, DesktopError>;

    /// The draw list for a window of `size`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn draw(&mut self, host: &Host, size: PhysicalSize<u32>) -> Result<Vec<Command>, DesktopError>;

    /// Called when a step fails, with the error [`Host::step`] returned. The default stops the
    /// app with it; an app that shows the failure and carries on returns `Ok`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn step_failed(&mut self, error: DesktopError) -> Result<(), DesktopError> {
        Err(error)
    }
}

/// How [`run`] sets up the window and how often it steps the graph.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    /// The window's title.
    pub title: String,
    /// How long from one step to the next.
    pub step_every: Duration,
    /// The theme the draw lists' tokens are resolved with.
    pub theme: Theme,
}

/// Opens a window and runs `app` in it on `host` until the user closes it.
///
/// Every [`step_every`](WindowOptions::step_every), the app's
/// [`before_step`](App::before_step) runs, then [`Host::step`] at the wall clock's time from
/// [`step_time`], and the window draws again. Input goes through an [`InputTranslator`] to the
/// app's [`input`](App::input). Between steps the loop sleeps until the next one or an event.
///
/// # Errors
///
/// [`DesktopError::EventLoop`] if winit's event loop can't start, [`DesktopError::Window`] or
/// [`DesktopError::Renderer`] if the window can't be opened or drawn, and the first error the
/// app returns.
pub fn run(host: Host, app: impl App, options: WindowOptions) -> Result<(), DesktopError> {
    let mut runner = Runner {
        host,
        app,
        options,
        shown: None,
        next_step: None,
        last_step: None,
        failure: None,
    };
    EventLoop::new()?.run_app(&mut runner)?;
    runner.failure.map_or(Ok(()), Err)
}

/// The time of a step taken when the wall clock reads `wall`, nanoseconds since the Unix epoch,
/// after a step at `last`. It is `wall`, or a nanosecond after `last` if the clock went back or
/// stood still, because a graph's steps mustn't go back in time.
#[must_use]
pub fn step_time(wall: i64, last: Option<Timestamp>) -> Timestamp {
    match last {
        Some(last) if wall <= last.0 => Timestamp(last.0.saturating_add(1)),
        Some(_) | None => Timestamp(wall),
    }
}

/// The window and what draws into it.
struct Shown {
    window: Arc<Window>,
    renderer: WindowRenderer,
    input: InputTranslator,
}

/// winit's handler: the host, the app, and the window once it's open.
struct Runner<A> {
    host: Host,
    app: A,
    options: WindowOptions,
    shown: Option<Shown>,
    /// When the next step is due, once the loop has started.
    next_step: Option<Instant>,
    /// The time of the latest step.
    last_step: Option<Timestamp>,
    /// What stopped the app. winit's handlers can't return errors, so the first is kept here,
    /// the loop exits, and `run` returns it.
    failure: Option<DesktopError>,
}

impl<A: App> Runner<A> {
    fn open_window(&self, event_loop: &ActiveEventLoop) -> Result<Shown, DesktopError> {
        let attributes = Window::default_attributes().with_title(self.options.title.clone());
        let window = Arc::new(event_loop.create_window(attributes)?);
        let size = window.inner_size();
        let renderer = WindowRenderer::new(Arc::clone(&window), size.width, size.height)?;
        Ok(Shown {
            window,
            renderer,
            input: InputTranslator::new(),
        })
    }

    /// Runs one step if it's due, and sets when the loop wakes for the next.
    fn step_if_due(&mut self, event_loop: &ActiveEventLoop) -> Result<(), DesktopError> {
        let now = monotonic_now();
        let due = self.next_step.is_none_or(|next| next <= now);
        if due {
            self.step()?;
            if let Some(shown) = &self.shown {
                shown.window.request_redraw();
            }
            self.next_step = Some(now + self.options.step_every);
        }
        if let Some(next) = self.next_step {
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
        Ok(())
    }

    fn step(&mut self) -> Result<(), DesktopError> {
        let now = step_time(wall_clock_nanos(), self.last_step);
        self.last_step = Some(now);
        self.app.before_step(&mut self.host, now)?;
        match self.host.step(now) {
            Ok(()) => Ok(()),
            Err(error) => self.app.step_failed(error),
        }
    }

    fn input(&mut self, input: &Input) -> Result<(), DesktopError> {
        let Some(shown) = &self.shown else {
            return Ok(());
        };
        if self
            .app
            .input(&mut self.host, input, shown.window.inner_size())?
        {
            shown.window.request_redraw();
        }
        Ok(())
    }

    fn redraw(&mut self) -> Result<(), DesktopError> {
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let commands = self.app.draw(&self.host, shown.window.inner_size())?;
        shown.renderer.draw(&self.options.theme, &commands)?;
        Ok(())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, failure: DesktopError) {
        if self.failure.is_none() {
            self.failure = Some(failure);
        }
        event_loop.exit();
    }
}

impl<A: App> ApplicationHandler for Runner<A> {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        // A step is due on the first wake and when the timer ran out. Input wakes the loop too,
        // and doesn't step it.
        let timer = matches!(
            cause,
            StartCause::Init | StartCause::ResumeTimeReached { .. }
        );
        if timer && let Err(failure) = self.step_if_due(event_loop) {
            self.fail(event_loop, failure);
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shown.is_some() {
            return;
        }
        match self.open_window(event_loop) {
            Ok(shown) => self.shown = Some(shown),
            Err(failure) => self.fail(event_loop, failure),
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the host acts on three of winit's window events; input goes through the translator"
    )]
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let input = self
            .shown
            .as_mut()
            .and_then(|shown| shown.input.translate(&event));
        if let Some(input) = input
            && let Err(failure) = self.input(&input)
        {
            self.fail(event_loop, failure);
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(shown) = &mut self.shown {
                    shown.renderer.resize(size.width, size.height);
                    shown.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(failure) = self.redraw() {
                    self.fail(event_loop, failure);
                }
            }
            _ => {}
        }
    }
}

/// The wall clock, in nanoseconds since the Unix epoch, saturating at the ends of `i64`.
#[expect(
    clippy::disallowed_methods,
    reason = "the host gives the graph its time from the wall clock (DESIGN §7); the journal records it"
)]
fn wall_clock_nanos() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |nanos| -nanos),
    }
}

/// A clock that never goes back, for when the next step is due.
#[expect(
    clippy::disallowed_methods,
    reason = "the event loop's timer needs a clock; no node sees it"
)]
fn monotonic_now() -> Instant {
    Instant::now()
}
