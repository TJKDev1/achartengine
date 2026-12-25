//! The windows and winit's event loop, which tick the host and draw the app.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use achart_abi::panel::{Cursor, TextArea};
use achart_core::Timestamp;
use achart_draw::Command;
use achart_draw::input::{Input, Modifiers, PointerAction, PointerEvent, TextEvent};
use achart_draw::theme::{Mode, Theme};
use achart_frontend_wgpu::{Gpu, InputTranslator, RendererError, WindowRenderer};
use achart_workspace::WindowFrame;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, Ime, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{CursorIcon, Icon, Theme as SystemTheme, Window, WindowAttributes, WindowId};

use crate::folder_dialog::{DialogAnswer, DialogId, FolderAnswer, NativePicker};
use crate::host::{AppView, Host, Loop, PluginLoaded};
use crate::share_dialog::ShareAnswer;
use crate::windows::WindowKey;
use crate::{Decision, DesktopError, PermissionPrompt};
use frame::{Seen, next_frame, still_settling, with_frame};
use step_clock::StepClock;

mod frame;
#[cfg(windows)]
mod session_end;
mod step_clock;
#[cfg(unix)]
mod terminate;

/// What an app on the desktop host does in its window: which sources to wake before each step,
/// what to do with input, and what to draw.
pub trait App {
    /// Runs before each step on the loop's timer, at `now`. A source that makes data on a timer
    /// is woken here, with [`Graph::wake`](achart_core::Graph::wake) on [`Host::graph_mut`]. A
    /// step that a plugin's network result wakes doesn't run it.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn before_step(&mut self, host: &mut Host, now: Timestamp) -> Result<(), DesktopError>;

    /// Acts on `input` in a window of logical `size`, and says whether the window should draw
    /// again.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn input(
        &mut self,
        host: &mut Host,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError>;

    /// The draw list for a window of logical `size`. An app that shows charts gets the host's
    /// series ready first, with [`Host::before_frame`].
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn draw(
        &mut self,
        host: &mut Host,
        size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError>;

    /// The theme the window resolves the draw list's tokens with, read before each frame, so
    /// an app that switches themes returns the new one from the next frame on and asks for a
    /// redraw. The default, `None`, keeps [`WindowOptions::theme`].
    fn theme(&self) -> Option<&Theme> {
        None
    }

    /// The operating system shows `mode`: the loop calls this once the window opens, if the
    /// system says which mode it shows, and again each time it switches. An app whose mode
    /// follows the system's builds its [`ThemeStack`](crate::ThemeStack) again with it and
    /// returns `true`, so the window draws again. The default ignores it and returns `false`.
    fn system_mode_changed(&mut self, _mode: Mode) -> bool {
        false
    }

    /// Runs when the user asks to close the window, and returns whether it closes. An app
    /// saves its work here with `host`. If the save fails, it keeps the window open, for
    /// example to show a confirm in [`Dialogs`](crate::Dialogs), and closes once
    /// [`is_open`](Self::is_open) returns `false` or a later close request returns `true`.
    /// The default closes it.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn close_requested(&mut self, _host: &mut Host) -> Result<bool, DesktopError> {
        Ok(true)
    }

    /// Whether the window stays open. The loop checks this after each event and step, and
    /// closes the window and ends once it returns `false`, such as after the user confirms
    /// closing in a [`Dialogs`](crate::Dialogs) opened from
    /// [`close_requested`](Self::close_requested). The default stays open until
    /// [`close_requested`](Self::close_requested) returns `true`.
    fn is_open(&self) -> bool {
        true
    }

    /// Files are dragged over the window, leave it, or are dropped on it, as `drop` says. An
    /// app highlights the window while files hover over it, and installs, imports or opens them
    /// once the user drops them. Returns whether the window should draw again. The default
    /// ignores it and returns `false`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn file_drop(&mut self, _host: &mut Host, _drop: &FileDrop) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// The folder dialog `id`, which the app asked for with [`Host::choose_folder`], gave
    /// `answer`. Returns whether the window should draw again. The default ignores it and
    /// returns `false`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn folder_chosen(
        &mut self,
        _host: &mut Host,
        _id: DialogId,
        _answer: FolderAnswer,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// The share dialog `id`, which the app asked for with [`Host::choose_share`], gave
    /// `answer`. Returns whether the window should draw again. The default ignores it and
    /// returns `false`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn share_chosen(
        &mut self,
        _host: &mut Host,
        _id: DialogId,
        _answer: ShareAnswer,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// A developer tool's `plugins.load` or `plugins.reload` opened `prompt` over the developer
    /// channel (ADR 0074). The app shows it like an install's prompt, with the tool's name, and
    /// passes the user's decision to [`Host::answer_dev_prompt`]; until then a load or reload
    /// over the channel gets `busy`. Returns whether the window should draw again. The default
    /// refuses the plugin, since an app that shows no prompt can't ask the user.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn developer_tool_prompt(
        &mut self,
        host: &mut Host,
        prompt: PermissionPrompt,
    ) -> Result<bool, DesktopError> {
        host.answer_dev_prompt(prompt.plugin(), &Decision::Refused);
        Ok(false)
    }

    /// A load the app began with [`Host::begin_load`] ended. On success the plugin is loaded and
    /// the app can add its nodes. On failure `loaded.result` holds why, such as the compile
    /// error, for the app to tell the user. Returns whether the window should draw again. The default ignores it and
    /// returns `false`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn plugin_loaded(
        &mut self,
        _host: &mut Host,
        _loaded: PluginLoaded,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// Called when a step fails, with the error [`Host::step`] returned. The default stops the
    /// app with it; an app that shows the failure and carries on returns `Ok`.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run`] returns it.
    fn step_failed(&mut self, error: DesktopError) -> Result<(), DesktopError> {
        Err(error)
    }

    /// The loop is ending while the window is still open, after a quit from the macOS app menu, a
    /// SIGTERM on Linux or macOS, the end of a Windows session, or a `failure` that stopped the
    /// app. This is the app's last call with `host`, and it comes once, so the app saves what it
    /// can. The system may end the process if the save takes long (ADR 0099). The default does
    /// nothing.
    ///
    /// A save that failed in [`close_requested`](Self::close_requested) kept the window open, so
    /// the app tries again here. The app reports a failed save itself, because [`run`] may never
    /// return: after a quit from the macOS app menu the process ends when this returns, and
    /// Windows may end it then too. Logging off and shutting down reach this on both.
    ///
    /// An app that handles SIGTERM itself keeps its handler, and gets this call only if it ends
    /// the loop.
    ///
    /// # Errors
    ///
    /// A failed save. After a `failure`, [`run`] returns both as [`DesktopError::Exit`].
    fn exiting(
        &mut self,
        _host: &mut Host,
        _failure: Option<&DesktopError>,
    ) -> Result<(), DesktopError> {
        Ok(())
    }
}

/// What an app with several windows on one host does: which windows are open, what each does
/// with its input and draws, and what it does when the bus delivers (ADR 0058).
///
/// [`Windows`](crate::Windows) keeps the windows' charts, so an app built on it passes most of
/// these on to it.
pub trait MultiWindowApp {
    /// Runs before each step at `now`, as [`App::before_step`] does.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn before_step(&mut self, host: &mut Host, now: Timestamp) -> Result<(), DesktopError>;

    /// The windows that should be open, each with its title. After each window event and each
    /// step the loop opens the ones it hasn't and closes the ones no longer listed, and once
    /// the list is empty it stops.
    fn windows(&self) -> Vec<(WindowKey, String)>;

    /// The frame the window `window` opens with (#334). The loop asks when it opens the window;
    /// an app built on [`Windows`](crate::Windows) answers with
    /// [`Windows::frame`](crate::Windows::frame). A position on no attached monitor, as after
    /// unplugging one, moves onto the primary monitor, and Wayland ignores it. The default is
    /// [`WindowFrame::NONE`], so the system picks.
    fn frame(&self, _window: WindowKey) -> WindowFrame {
        WindowFrame::NONE
    }

    /// Return the app's [`Windows`](crate::Windows) to preload installed fonts for chart
    /// overrides before layout. The developer channel uses them to list charts and panels in
    /// `app.info` and export a chart with `render.chart` (ADR 0074). With the default `None`,
    /// only window keys and titles are available.
    fn chart_windows(&self) -> Option<&crate::Windows> {
        None
    }

    /// Called when the window `window` opens, moves, resizes, or is maximized, restored or made
    /// full screen. `frame` is where it is now, for the app to save; an app built on
    /// [`Windows`](crate::Windows) passes it to [`Windows::set_frame`](crate::Windows::set_frame).
    ///
    /// While the window is maximized or full screen, `frame` keeps the size and position it had
    /// before. The loop says nothing while the window is minimized, or after it opened maximized
    /// or full screen and before the system says it is. The default does nothing.
    fn frame_changed(&mut self, _window: WindowKey, _frame: WindowFrame) {}

    /// Acts on `input` in the window `window`, of logical `size`, and says whether the windows
    /// should draw again.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn input(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError>;

    /// Runs after the bus delivered, at the end of each step and after each input, so what one
    /// window published reaches the others before they draw. [`Host::take_unreached`] gives
    /// the commands the deliveries took to no node. Says whether the windows should draw again.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn delivered(&mut self, host: &mut Host) -> Result<bool, DesktopError>;

    /// The draw list for the window `window`, of logical `size`. An app that shows charts gets
    /// the host's series on them ready first, with [`Host::before_frame`] and
    /// [`Windows::shown_charts`](crate::Windows::shown_charts).
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn draw(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError>;

    /// The user asked to close the window `window`. It closes once [`windows`](Self::windows)
    /// no longer lists it, which the loop checks right after this returns, and every window
    /// draws again. The loop and the host end once the list is empty, so an app saves its work
    /// here with `host` before it drops the last window. If the save fails, it keeps the window
    /// listed.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn close_requested(&mut self, host: &mut Host, window: WindowKey) -> Result<(), DesktopError>;

    /// The window `window` got the keyboard from the system, or lost it. An app built on
    /// [`Windows`](crate::Windows) passes it to
    /// [`Windows::set_focused`](crate::Windows::set_focused), which tells the window's focused
    /// panel. Returns whether the windows should draw again.
    fn focused(&mut self, host: &mut Host, window: WindowKey, focused: bool) -> bool;

    /// The input method composed or committed text in the window `window` (ADR 0009). An app
    /// built on [`Windows`](crate::Windows) passes it to [`Windows::text`](crate::Windows::text),
    /// which hands it to the panel with the keyboard. Returns whether the windows should draw
    /// again. After it the bus delivers, as after [`input`](Self::input). The default does
    /// nothing.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn text(
        &mut self,
        _host: &mut Host,
        _window: WindowKey,
        _event: TextEvent,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// The cursor the pointer shows over the window `window`, such as
    /// [`Windows::cursor`](crate::Windows::cursor) gives. The loop asks after each input and
    /// each frame. The default is the arrow.
    fn cursor(&self, _window: WindowKey) -> Cursor {
        Cursor::Arrow
    }

    /// The focused text field and its caret in the window `window`, in its pixels, such as
    /// [`Windows::text_area`](crate::Windows::text_area) gives. While there is one the loop
    /// turns the input method on and places its candidate window by the caret; otherwise it
    /// turns it off. The loop asks after each input and each frame. The default is `None`.
    fn text_area(&self, _host: &Host, _window: WindowKey) -> Option<TextArea> {
        None
    }

    /// Whether a press landed on the window `window`'s title bar where the shell claims no
    /// region since the last call, such as
    /// [`Windows::take_title_bar_press`](crate::Windows::take_title_bar_press) says. The loop
    /// asks after each input, and then moves the window with the pointer, or maximizes it, or
    /// puts it back, on a second press within [`double_click`](Self::double_click) with no
    /// press elsewhere between (ADR 0064). The default is `false`.
    fn take_title_bar_press(&mut self, _window: WindowKey) -> bool {
        false
    }

    /// The longest time between the two presses of a double-click on the title bar, which
    /// maximizes the window. The default is [`DOUBLE_CLICK`]. An app that reads the platform's
    /// setting, such as the double-click speed of macOS or Windows, returns it.
    fn double_click(&self) -> Duration {
        DOUBLE_CLICK
    }

    /// The theme every window resolves its draw list's tokens with, as [`App::theme`] is for
    /// one window. An app that switches themes returns the new one and asks for a redraw, and
    /// every window draws with it from its next frame on.
    fn theme(&self) -> Option<&Theme> {
        None
    }

    /// The operating system shows `mode`, as [`App::system_mode_changed`] says, for every
    /// window. Returns whether the windows should draw again.
    fn system_mode_changed(&mut self, _mode: Mode) -> bool {
        false
    }

    /// The theme the window `window` resolves its draw list's tokens with, such as the app's
    /// theme with the window's own layer on top, which [`Windows::theme`](crate::Windows::theme)
    /// gives. The default is [`theme`](Self::theme), for every window alike.
    fn window_theme(&self, _window: WindowKey) -> Option<&Theme> {
        self.theme()
    }

    /// Files are dragged over the window `window`, leave it, or are dropped on it, as
    /// [`App::file_drop`] says. Returns whether the windows should draw again. After it the bus
    /// delivers, as after [`input`](Self::input), so what the app published reaches the other
    /// windows at once.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn file_drop(
        &mut self,
        _host: &mut Host,
        _window: WindowKey,
        _drop: &FileDrop,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// The folder dialog `id`, which the app asked for with [`Host::choose_folder`], gave
    /// `answer`, as [`App::folder_chosen`] says. The app opens or saves the workspace here.
    /// Returns whether the windows should draw again. After it the bus delivers, as after
    /// [`input`](Self::input).
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn folder_chosen(
        &mut self,
        _host: &mut Host,
        _id: DialogId,
        _answer: FolderAnswer,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// The share dialog `id`, which the app asked for with [`Host::choose_share`], gave
    /// `answer`, as [`App::share_chosen`] says. The app previews and imports what the user
    /// opened, or exports to where they chose, here. Returns whether the windows should draw
    /// again. After it the bus delivers, as after [`input`](Self::input).
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn share_chosen(
        &mut self,
        _host: &mut Host,
        _id: DialogId,
        _answer: ShareAnswer,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// A developer tool opened `prompt` over the developer channel, as
    /// [`App::developer_tool_prompt`] says. Returns whether the windows should draw again.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn developer_tool_prompt(
        &mut self,
        host: &mut Host,
        prompt: PermissionPrompt,
    ) -> Result<bool, DesktopError> {
        host.answer_dev_prompt(prompt.plugin(), &Decision::Refused);
        Ok(false)
    }

    /// A load that the app began with [`Host::begin_load`] ended, as [`App::plugin_loaded`]
    /// says. Returns whether the windows should draw again. After it the bus delivers, as after
    /// [`input`](Self::input).
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn plugin_loaded(
        &mut self,
        _host: &mut Host,
        _loaded: PluginLoaded,
    ) -> Result<bool, DesktopError> {
        Ok(false)
    }

    /// Called when a step fails, as [`App::step_failed`] is.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn step_failed(&mut self, error: DesktopError) -> Result<(), DesktopError> {
        Err(error)
    }

    /// The window `window` couldn't open, or its renderer failed and the loop closed it, with
    /// `error`. The other windows stay open. The loop doesn't open the window again while
    /// [`windows`](Self::windows) lists it. To give up on the window, drop it from the list,
    /// for example after moving its charts to another window. Listing it again later tries
    /// again.
    ///
    /// When no window is left open, the loop ends and [`run_windows`] returns the error of a
    /// window that failed, after [`exiting`](Self::exiting). The default does nothing more.
    ///
    /// # Errors
    ///
    /// Whatever stops the app; [`run_windows`] returns it.
    fn window_failed(
        &mut self,
        _host: &mut Host,
        _window: WindowKey,
        _error: &DesktopError,
    ) -> Result<(), DesktopError> {
        Ok(())
    }

    /// The loop is ending while [`windows`](Self::windows) still lists windows, after a quit
    /// from the macOS app menu, a SIGTERM, the end of a Windows session or a `failure`, as
    /// [`App::exiting`] says. A loop that ends because the list is empty doesn't call it, since
    /// the app saved in [`close_requested`](Self::close_requested). A save that failed there kept
    /// a window listed, so the app tries again here. The default does nothing.
    ///
    /// # Errors
    ///
    /// A failed save. After a `failure`, [`run_windows`] returns both as
    /// [`DesktopError::Exit`]; after a quit from the macOS app menu it never returns.
    fn exiting(
        &mut self,
        _host: &mut Host,
        _failure: Option<&DesktopError>,
    ) -> Result<(), DesktopError> {
        Ok(())
    }
}

/// Files dragged over a window or dropped on it, which [`App::file_drop`] and
/// [`MultiWindowApp::file_drop`] get.
///
/// A drag that enters the window gives `Hovered` with every file it carries, and dropping them
/// gives `Dropped` with the same files, so an app asks once about a drop of several plugins.
/// No `Cancelled` follows a drop, so an app clears its highlight on `Dropped` as well.
/// `Cancelled` can come with no `Hovered` before it, because macOS reports any drag leaving the
/// window, files or not, so clearing a highlight that isn't shown must do nothing. Wayland
/// reports no drags: winit doesn't support them there yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDrop {
    /// The files are dragged over the window, in the order the system lists them.
    Hovered(Vec<PathBuf>),
    /// The drag left the window without a drop.
    Cancelled,
    /// The files were dropped on the window, in the order the system lists them.
    Dropped(Vec<PathBuf>),
}

/// How [`run`] and [`run_windows`] set up the windows and how often they step the graph.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    /// The title of the window [`run`] opens. [`run_windows`] takes each window's title from
    /// the app.
    pub title: String,
    /// How long from one step to the next, unless a feedback edge holds changes, which steps
    /// again at once.
    pub step_every: Duration,
    /// The theme the draw lists' tokens are resolved with, unless the app picks one with
    /// [`App::theme`] or [`MultiWindowApp::theme`].
    pub theme: Theme,
    /// The icon of every window the app opens, in its title bar and, on Windows, the taskbar.
    /// `None` keeps the system's. macOS and Wayland ignore it: macOS takes the icon from the
    /// app bundle, and Wayland from the app's `.desktop` file.
    pub icon: Option<WindowIcon>,
}

/// A window's icon in one or more sizes, each as RGBA pixels, 8 bits a channel, row by row from
/// the top left. The app rasterises each size; the host gives the system the size that fits
/// each place the icon shows.
///
/// Windows shows a small icon in the title bar and a large one in Alt+Tab and the taskbar, 16
/// and 32 pixels across at 100% scale. It gets the smallest size at least that big, or the
/// largest if none is, because scaling down blurs less than scaling up. winit gives X11 one image
/// for every place, which it scales, so it gets the largest.
#[derive(Clone, Debug)]
pub struct WindowIcon {
    /// Smallest first, one for each side.
    sizes: Vec<IconSize>,
}

/// One size of a [`WindowIcon`].
#[derive(Clone, Debug)]
struct IconSize {
    /// The longer of the image's width and height, in pixels.
    side: u32,
    icon: Icon,
}

/// The sides of Windows' small and large icons at 100% scale, in pixels (`SM_CXSMICON` and
/// `SM_CXICON`).
const WINDOWS_SMALL_ICON: f64 = 16.0;
const WINDOWS_LARGE_ICON: f64 = 32.0;

impl WindowIcon {
    /// The icon of `width` by `height` pixels in `rgba`.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Icon`] if `rgba` isn't `width * height * 4` bytes, or the system can't
    /// make an icon of it.
    pub fn from_rgba(rgba: Vec<u8>, width: u32, height: u32) -> Result<Self, DesktopError> {
        Self { sizes: Vec::new() }.with_rgba(rgba, width, height)
    }

    /// The icon with another size, of `width` by `height` pixels in `rgba`. A drawing made for
    /// 16 pixels keeps thin lines that a large one scaled down would blur. A size of the same
    /// side as one the icon has replaces it.
    ///
    /// # Errors
    ///
    /// As [`from_rgba`](Self::from_rgba).
    pub fn with_rgba(
        mut self,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<Self, DesktopError> {
        let icon = Icon::from_rgba(rgba, width, height).map_err(DesktopError::Icon)?;
        let size = IconSize {
            side: width.max(height),
            icon,
        };
        match self.sizes.binary_search_by_key(&size.side, |old| old.side) {
            Ok(at) => {
                if let Some(old) = self.sizes.get_mut(at) {
                    *old = size;
                }
            }
            Err(at) => self.sizes.insert(at, size),
        }
        Ok(self)
    }

    /// The size to show `at_least` pixels across: the smallest that big, or the largest.
    fn fitting(&self, at_least: f64) -> Option<&IconSize> {
        self.sizes
            .iter()
            .find(|size| f64::from(size.side) >= at_least)
            .or_else(|| self.sizes.last())
    }

    /// The sizes for Windows' small and large icon in a window at `scale`.
    #[cfg_attr(
        all(not(windows), not(test)),
        expect(dead_code, reason = "only Windows has a small and a large icon")
    )]
    fn windows_sizes(&self, scale: f64) -> (Option<&IconSize>, Option<&IconSize>) {
        (
            self.fitting(WINDOWS_SMALL_ICON * scale),
            self.fitting(WINDOWS_LARGE_ICON * scale),
        )
    }

    /// The size for X11, which takes one image.
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows takes two sizes")
    )]
    fn largest(&self) -> Option<&IconSize> {
        self.sizes.last()
    }
}

/// Opens a window and runs `app` in it on `host` until the user closes it.
///
/// Every [`step_every`](WindowOptions::step_every), the app's
/// [`before_step`](App::before_step) runs, then [`Host::step`] at the wall clock's time from
/// [`step_time`], and the window draws again. While a feedback edge holds changes or a node
/// asked to update again ([`Graph::feedback_waiting`](achart_core::Graph::feedback_waiting)),
/// the next step runs at once instead, so a strategy gets its broker's fills and a chunked
/// node finishes without waiting. Input goes through an [`InputTranslator`] to the
/// app's [`input`](App::input). Between steps the loop sleeps until the next one or an event.
/// A plugin's response or stream event wakes it and steps the graph at once, without the
/// app's [`before_step`](App::before_step), so the node reads it without waiting for the next
/// step.
///
/// # Errors
///
/// [`DesktopError::EventLoop`] if winit's event loop can't start, [`DesktopError::Window`] or
/// [`DesktopError::Renderer`] if the window can't be opened or drawn, and the first error the
/// app returns.
pub fn run(host: Host, app: impl App, options: WindowOptions) -> Result<(), DesktopError> {
    let app = OneWindow {
        title: options.title.clone(),
        app,
        open: true,
    };
    run_windows(host, app, options)
}

/// Runs `app` on `host` in the windows it lists, until it lists none.
///
/// It steps as [`run`] does. Each window's input goes through its own [`InputTranslator`] to
/// the app, with the window's key, and after it the bus delivers, so a crosshair one window
/// published reaches the others at once. Every window draws with one GPU device.
///
/// # Errors
///
/// As [`run`].
pub fn run_windows(
    host: Host,
    app: impl MultiWindowApp,
    options: WindowOptions,
) -> Result<(), DesktopError> {
    let mut runner = Runner {
        host,
        app,
        options,
        shown: BTreeMap::new(),
        dialog_parent: None,
        gpu: None,
        since_rebuild: SinceRebuild::Drawn,
        failed: BTreeMap::new(),
        started: false,
        next_step: None,
        stepped: None,
        step_clock: StepClock::default(),
        failure: None,
        system_mode: None,
        drops: PendingDrops::default(),
        titled_dev: false,
        last_call: LastCall::default(),
    };
    // Live use: a panel's or shell's hung View stops after 2 s (ADR 0063, ADR 0064).
    runner.host.watch_views();
    let event_loop = EventLoop::<Woke>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let dialog_proxy = proxy.clone();
    let channel_proxy = proxy.clone();
    let load_proxy = proxy.clone();
    #[cfg(unix)]
    let _sigterm_watch = {
        let terminate_proxy = proxy.clone();
        // If this fails, a SIGTERM ends the process at once, as it does by default, so the app
        // runs anyway.
        terminate::SigtermWatch::watch(move || {
            let _ended = terminate_proxy.send_event(Woke::Terminated);
        })
        .ok()
    };
    runner.host.network_wake().set(move || {
        // Once the loop has ended there's nothing to wake.
        let _ended = proxy.send_event(Woke::Network);
    });
    runner.host.file_dialogs.wake().set(move || {
        let _ended = dialog_proxy.send_event(Woke::FileDialog);
    });
    runner.host.dev_wake().set(move || {
        let _ended = channel_proxy.send_event(Woke::DevChannel);
    });
    // A request that came before the wake was set rang nothing, and its pending wake would
    // swallow every later ring, so it's answered now.
    runner.serve_dev_channel()?;
    runner.host.loads.wake().set(move || {
        let _ended = load_proxy.send_event(Woke::PluginCompiled);
    });
    if let Err(error) = event_loop.run_app(&mut runner) {
        runner.failure.get_or_insert(error.into());
    }
    // winit calls `exiting` before it returns a loop's error, so this gives the call only if a
    // path in winit misses it.
    runner.give_last_call();
    runner.failure.map_or(Ok(()), Err)
}

/// What a worker thread wakes the loop for.
#[derive(Clone, Copy, Debug)]
enum Woke {
    /// A response or a stream's event waits for its node, so the graph steps at once instead
    /// of at the next tick (ADR 0072).
    Network,
    /// A folder or share dialog answered (#478, #599).
    FileDialog,
    /// The developer channel has requests for the loop to answer, or it closed (ADR 0074).
    DevChannel,
    /// A plugin that [`Host::begin_load`] compiles on a worker is ready to load (#519).
    PluginCompiled,
    /// The process got a SIGTERM, so the loop ends (ADR 0099).
    #[cfg(unix)]
    Terminated,
}

/// Whether a step runs the app's `before_step`, which wakes its sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakeSources {
    Yes,
    No,
}

/// The title a window shows for the app's `title`: with ` · Dev` at the end while the developer
/// channel is open, so the user knows another process may be steering the app (ADR 0074).
fn window_title(title: &str, dev_channel_open: bool) -> String {
    if dev_channel_open {
        format!("{title} · Dev")
    } else {
        title.to_owned()
    }
}

/// The time of a step taken when the wall clock reads `wall`, nanoseconds since the Unix epoch,
/// after a step at `last`. It is `wall`, or a nanosecond after `last` if the clock went back or
/// stood still, because a graph's steps mustn't go back in time.
///
/// Steps timed by this alone almost stand still while the clock is behind, and so does each wait
/// a node measures in them. The event loop goes on at a monotonic clock's pace instead.
#[must_use]
pub fn step_time(wall: i64, last: Option<Timestamp>) -> Timestamp {
    match last {
        Some(last) if wall <= last.0 => Timestamp(last.0.saturating_add(1)),
        Some(_) | None => Timestamp(wall),
    }
}

/// When the step after one at `now` is due: [`step_every`](WindowOptions::step_every) later,
/// or at once while a feedback edge holds changes (ADR 0042) or a node asked to update again.
/// A strategy reads its broker's fills a step after the broker made them, and a node working
/// through history in pieces needs a step for each piece, so waiting the interval between them
/// would take minutes. Events still run between the steps, since the loop wakes for each.
fn next_step_at(now: Instant, step_every: Duration, feedback_waiting: bool) -> Instant {
    if feedback_waiting {
        now
    } else {
        now + step_every
    }
}

/// Which step is due at `now`: the one of the timer at `tick`, or one that only the price feeds need
/// at `feeds`. The timer's goes first, since it serves the feeds too.
fn due_step(now: Instant, tick: Option<Instant>, feeds: Option<Instant>) -> Option<WakeSources> {
    if tick.is_none_or(|tick| tick <= now) {
        Some(WakeSources::Yes)
    } else if feeds.is_some_and(|feeds| feeds <= now) {
        Some(WakeSources::No)
    } else {
        None
    }
}

/// When the price feeds need a step, if they need one by themselves, after one that ended at
/// `stepped` (ADR 0107). It changes outside a step too, such as when a plugin is loaded, so ask each
/// time.
fn feeds_due(host: &Host, stepped: Option<Instant>) -> Option<Instant> {
    Some(stepped? + host.until_feeds()?)
}

/// When the loop wakes next: for the timer's step at `tick` or for the price feeds at `feeds`.
fn next_wake(tick: Option<Instant>, feeds: Option<Instant>) -> Option<Instant> {
    tick.into_iter().chain(feeds).min()
}

/// The mode the system shows `theme` in, if it's a change from `last`, the mode the app was last
/// told of. Each window reports a switch, so the loop tells the app once.
fn system_mode_change(last: Option<Mode>, theme: Option<SystemTheme>) -> Option<Mode> {
    let mode = match theme? {
        SystemTheme::Light => Mode::Light,
        SystemTheme::Dark => Mode::Dark,
    };
    (last != Some(mode)).then_some(mode)
}

/// The file drops winit reported since the loop last handed them to the app.
///
/// The system gives a drag's files as one group, and winit 0.30 splits it into an event for
/// each file, all sent before the loop waits again. Joining a window's run of hovers, or of
/// drops, gives the app the group back.
#[derive(Debug, Default)]
struct PendingDrops(Vec<(WindowKey, FileDrop)>);

impl PendingDrops {
    /// Keeps `event` if it is about files, joined to the last drop if that is of the same kind
    /// in the same window.
    fn add(&mut self, window: WindowKey, event: &WindowEvent) {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "three of winit's many window events are about files"
        )]
        let (path, hovered) = match event {
            WindowEvent::HoveredFile(path) => (path, true),
            WindowEvent::DroppedFile(path) => (path, false),
            WindowEvent::HoveredFileCancelled => {
                self.0.push((window, FileDrop::Cancelled));
                return;
            }
            _ => return,
        };
        let last = self.0.last_mut().filter(|(key, _)| *key == window);
        match (last, hovered) {
            (Some((_, FileDrop::Hovered(paths))), true)
            | (Some((_, FileDrop::Dropped(paths))), false) => paths.push(path.clone()),
            (Some(_) | None, true) => self.0.push((window, FileDrop::Hovered(vec![path.clone()]))),
            (Some(_) | None, false) => self.0.push((window, FileDrop::Dropped(vec![path.clone()]))),
        }
    }

    /// The drops in the order they came, each with its window, leaving none.
    fn take(&mut self) -> Vec<(WindowKey, FileDrop)> {
        std::mem::take(&mut self.0)
    }
}

/// The attributes of a window titled `title`, with the icon in `options`. On Windows the sizes
/// are those for 100% scale; `Runner::fit_icon` picks again once the window has its own.
fn attributes(title: String, options: &WindowOptions) -> WindowAttributes {
    let attributes = Window::default_attributes().with_title(title);
    let Some(icon) = &options.icon else {
        return attributes;
    };
    // winit sets a window's icon as Windows' small icon only. The taskbar shows the large one.
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowAttributesExtWindows as _;
        let (small, large) = icon.windows_sizes(1.0);
        attributes
            .with_window_icon(small.map(|size| size.icon.clone()))
            .with_taskbar_icon(large.map(|size| size.icon.clone()))
    }
    #[cfg(not(windows))]
    attributes.with_window_icon(icon.largest().map(|size| size.icon.clone()))
}

/// The windows to open and those to close, so that the ones `shown` become the ones `wanted`.
/// A window that `failed` stays closed: opening it again would most likely fail again.
pub(crate) fn windows_to_change(
    shown: &[WindowKey],
    wanted: &[WindowKey],
    failed: &[WindowKey],
) -> (Vec<WindowKey>, Vec<WindowKey>) {
    let open = wanted
        .iter()
        .filter(|key| !shown.contains(key) && !failed.contains(key))
        .copied()
        .collect();
    let close = shown
        .iter()
        .filter(|key| !wanted.contains(key))
        .copied()
        .collect();
    (open, close)
}

/// What the loop does when a window's renderer fails to draw.
#[derive(Debug, PartialEq, Eq)]
enum DrawFailure {
    /// Opens a new GPU device and makes every window's renderer again on it.
    Rebuild,
    /// Closes the window and tells the app, keeping the others open.
    CloseWindow,
    /// Stops the app.
    Stop,
}

/// Whether a draw returned without error since the renderers were last made again on a new
/// GPU device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SinceRebuild {
    /// A draw returned without error, or the renderers were never made again.
    Drawn,
    /// No draw has returned without error yet.
    NothingDrawn,
}

/// What to do when a window's renderer fails with `error`, `since_rebuild` the renderers
/// were last made again.
///
/// A lost device takes every window with it, and wgpu's advice is to open a new device and
/// make everything again. If the new one is lost too before a draw returned without error,
/// the GPU isn't coming back and the app stops, instead of opening devices without end. Any
/// other error is the window's own.
fn draw_failure(error: &RendererError, since_rebuild: SinceRebuild) -> DrawFailure {
    match error {
        RendererError::DeviceLost => match since_rebuild {
            SinceRebuild::Drawn => DrawFailure::Rebuild,
            SinceRebuild::NothingDrawn => DrawFailure::Stop,
        },
        RendererError::CreateSurface(_)
        | RendererError::NoAdapter(_)
        | RendererError::NoDevice(_)
        | RendererError::UnsupportedSurface
        | RendererError::SurfaceLost
        | RendererError::SurfaceInvalid
        | RendererError::DrawListTooLarge
        | RendererError::FontUnreadable
        | RendererError::TextureSize { .. } => DrawFailure::CloseWindow,
    }
}

/// The error the loop ends with once no window is open: that of the failed window with the
/// lowest key the app still lists, taken out of `failed`. `None` when the app closed them all.
fn ending_failure(failed: &mut BTreeMap<WindowKey, DesktopError>) -> Option<DesktopError> {
    failed.pop_first().map(|(_, error)| error)
}

/// The text event of the input method's `ime`, or `None` for its turning on and off, which
/// the panel learns of as focus (ADR 0009).
fn text_event(ime: &Ime) -> Option<TextEvent> {
    match ime {
        Ime::Preedit(text, cursor) => Some(TextEvent::Preedit {
            text: text.clone(),
            cursor: *cursor,
        }),
        Ime::Commit(text) => Some(TextEvent::Commit(text.clone())),
        Ime::Enabled | Ime::Disabled => None,
    }
}

/// winit's cursor for a panel's `cursor`.
fn cursor_icon(cursor: Cursor) -> CursorIcon {
    match cursor {
        Cursor::Arrow => CursorIcon::Default,
        Cursor::Hand => CursorIcon::Pointer,
        Cursor::Text => CursorIcon::Text,
        Cursor::ResizeLeftRight => CursorIcon::EwResize,
        Cursor::ResizeUpDown => CursorIcon::NsResize,
    }
}

/// Where the input method's candidate window keeps clear of: a caret, in whole logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ImeArea {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl ImeArea {
    /// The area of `caret`, rounded out to whole logical pixels and at least one wide and high,
    /// or `None` if it isn't finite.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the values are rounded and clamped into range first"
    )]
    fn of(caret: achart_draw::Rect) -> Option<Self> {
        let edges = [
            caret.x,
            caret.y,
            caret.x + caret.width,
            caret.y + caret.height,
        ];
        if !edges.iter().all(|edge| edge.is_finite()) {
            return None;
        }
        let limit = |value: f32| value.max(-1e9).min(1e9);
        let [left, top, right, bottom] = edges.map(limit);
        let (x, y) = (left.floor() as i32, top.floor() as i32);
        let (end_x, end_y) = (right.ceil() as i32, bottom.ceil() as i32);
        let size = |from: i32, to: i32| u32::try_from(to.saturating_sub(from)).unwrap_or(0).max(1);
        Some(Self {
            x,
            y,
            width: size(x, end_x),
            height: size(y, end_y),
        })
    }

    fn position(self) -> LogicalPosition<i32> {
        LogicalPosition::new(self.x, self.y)
    }

    fn size(self) -> LogicalSize<u32> {
        LogicalSize::new(self.width, self.height)
    }
}

/// The IME state last sent to winit: the logical caret rectangle and the scale factor bits at
/// which winit converted it to physical coordinates. On Windows and X11 winit converts logical
/// coordinates eagerly at `set_ime_cursor_area` call time, so a scale change needs a fresh call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SentCaret {
    area: ImeArea,
    scale_bits: u64,
}

/// What winit needs updated when the app's logical caret and the window's scale factor move from
/// the previously sent state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ImeUpdate {
    /// `Some(allowed)` when `set_ime_allowed` needs to flip on or off.
    allowed: Option<bool>,
    /// `Some(area)` when `set_ime_cursor_area` needs to be sent (new area or new scale).
    cursor_area: Option<ImeArea>,
    /// The state to keep on the window for the next check.
    next: Option<SentCaret>,
}

fn ime_update(previous: Option<SentCaret>, caret: Option<ImeArea>, scale_factor: f64) -> ImeUpdate {
    let next = caret.map(|area| SentCaret {
        area,
        scale_bits: sanitize_scale(scale_factor).to_bits(),
    });
    let allowed = (previous.is_some() != next.is_some()).then_some(next.is_some());
    let cursor_area = (previous != next).then_some(caret).flatten();
    ImeUpdate {
        allowed,
        cursor_area,
        next,
    }
}

/// A positive normal scale factor, falling back to `1.0` for non-positive, subnormal or
/// non-finite values.
const fn sanitize_scale(scale_factor: f64) -> f64 {
    if scale_factor.is_normal() && scale_factor.is_sign_positive() {
        scale_factor
    } else {
        1.0
    }
}

/// `size` in physical pixels converted to whole logical pixels at `scale_factor`.
///
/// Rounds each side to match `winit::dpi::PhysicalSize::to_logical::<u32>`. A non-positive,
/// subnormal or non-finite scale falls back to `1.0`. A physical side of 0 stays 0, and any
/// positive side stays at least 1 so a tiny window never collapses to empty.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "each side is rounded and clamped to 1..=u32::MAX before casting"
)]
fn logical_size(size: PhysicalSize<u32>, scale_factor: f64) -> LogicalSize<u32> {
    let scale = sanitize_scale(scale_factor);
    let axis = |physical: u32| {
        if physical == 0 {
            0
        } else {
            (f64::from(physical) / scale)
                .round()
                .max(1.0)
                .min(f64::from(u32::MAX)) as u32
        }
    };
    LogicalSize::new(axis(size.width), axis(size.height))
}

/// Updates a window's scale factor, its input translator and `host`'s measurer when the window
/// reports `new_scale`, advancing the host's measure generation only when the window's own
/// sanitized scale factor changed. Returns the sanitized scale factor.
fn apply_scale_change(
    window_scale: &mut f64,
    input: &mut InputTranslator,
    host: &Host,
    new_scale: f64,
) -> f64 {
    let scale = sanitize_scale(new_scale);
    let changed = window_scale.to_bits() != scale.to_bits();
    *window_scale = scale;
    input.set_scale_factor(scale);
    host.use_scale_factor(scale);
    if changed {
        host.fonts_changed();
    }
    scale
}

/// Whether a key's event says that its window is about to lose the focus. On Windows and X11 winit
/// makes up a release of each key that is held then, and says only afterwards that the window lost
/// it. The user let go of nothing, so nothing may act on it as on a press.
fn loses_focus(state: ElementState, is_synthetic: bool) -> bool {
    is_synthetic && state == ElementState::Released
}

/// The text a pressed key typed, as the input method would commit it, or `None` for a key that
/// came up, a shortcut chord (Meta, or Control without `AltGr`) or one that typed nothing but
/// control characters, such as Enter, Tab or Backspace.
fn typed(pressed: bool, modifiers: Modifiers, text: Option<&str>) -> Option<TextEvent> {
    if !pressed || modifiers.meta || (modifiers.control && !modifiers.alt) {
        return None;
    }
    let text: String = text?.chars().filter(|c| !c.is_control()).collect();
    (!text.is_empty()).then_some(TextEvent::Commit(text))
}

/// An [`App`] of one window, for [`run`].
struct OneWindow<A> {
    title: String,
    app: A,
    /// Whether the window is open, until the user closes it.
    open: bool,
}

/// The key of the one window of [`OneWindow`].
const ONLY: WindowKey = WindowKey(0);

impl<A: App> MultiWindowApp for OneWindow<A> {
    fn before_step(&mut self, host: &mut Host, now: Timestamp) -> Result<(), DesktopError> {
        self.app.before_step(host, now)
    }

    fn windows(&self) -> Vec<(WindowKey, String)> {
        if self.open && self.app.is_open() {
            vec![(ONLY, self.title.clone())]
        } else {
            Vec::new()
        }
    }

    fn input(
        &mut self,
        host: &mut Host,
        _: WindowKey,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        self.app.input(host, input, size)
    }

    fn delivered(&mut self, _: &mut Host) -> Result<bool, DesktopError> {
        Ok(false)
    }

    fn draw(
        &mut self,
        host: &mut Host,
        _: WindowKey,
        size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        self.app.draw(host, size)
    }

    fn close_requested(&mut self, host: &mut Host, _: WindowKey) -> Result<(), DesktopError> {
        if self.app.close_requested(host)? {
            self.open = false;
        }
        Ok(())
    }

    fn focused(&mut self, _: &mut Host, _: WindowKey, _: bool) -> bool {
        false
    }

    fn file_drop(
        &mut self,
        host: &mut Host,
        _: WindowKey,
        drop: &FileDrop,
    ) -> Result<bool, DesktopError> {
        self.app.file_drop(host, drop)
    }

    fn theme(&self) -> Option<&Theme> {
        self.app.theme()
    }

    fn system_mode_changed(&mut self, mode: Mode) -> bool {
        self.app.system_mode_changed(mode)
    }

    fn folder_chosen(
        &mut self,
        host: &mut Host,
        id: DialogId,
        answer: FolderAnswer,
    ) -> Result<bool, DesktopError> {
        self.app.folder_chosen(host, id, answer)
    }

    fn share_chosen(
        &mut self,
        host: &mut Host,
        id: DialogId,
        answer: ShareAnswer,
    ) -> Result<bool, DesktopError> {
        self.app.share_chosen(host, id, answer)
    }

    fn plugin_loaded(
        &mut self,
        host: &mut Host,
        loaded: PluginLoaded,
    ) -> Result<bool, DesktopError> {
        self.app.plugin_loaded(host, loaded)
    }

    fn developer_tool_prompt(
        &mut self,
        host: &mut Host,
        prompt: PermissionPrompt,
    ) -> Result<bool, DesktopError> {
        self.app.developer_tool_prompt(host, prompt)
    }

    fn step_failed(&mut self, error: DesktopError) -> Result<(), DesktopError> {
        self.app.step_failed(error)
    }

    fn exiting(
        &mut self,
        host: &mut Host,
        failure: Option<&DesktopError>,
    ) -> Result<(), DesktopError> {
        self.app.exiting(host, failure)
    }
}

/// The longest time between the two presses of a double-click on the title bar, which
/// maximizes the window, unless the app gives the platform's with
/// [`MultiWindowApp::double_click`].
pub const DOUBLE_CLICK: Duration = Duration::from_millis(500);

/// A window and what draws into it.
struct Shown {
    window: Arc<Window>,
    renderer: WindowRenderer,
    input: InputTranslator,
    /// The window's scale factor, kept in sync on `ScaleFactorChanged`.
    scale_factor: f64,
    /// The cursor the window was last given.
    cursor: Cursor,
    /// The caret and scale the input method was last placed with, or `None` while it is off.
    caret: Option<SentCaret>,
    /// The presses on the title bar's bare part, for a double-click.
    title_bar_clicks: TitleBarClicks,
    /// Where the window is and how large, as the app was last told.
    frame: WindowFrame,
    /// Whether it opened maximized or full screen and the system hasn't said it is yet, so the
    /// loop doesn't tell the app ([`still_settling`]).
    settling: bool,
    /// The title the window shows: the app's, with the `Dev` mark while the developer channel
    /// is open.
    title: String,
}

/// winit's handler: the host, the app, and the windows that are open.
struct Runner<A> {
    host: Host,
    app: A,
    options: WindowOptions,
    shown: BTreeMap<WindowKey, Shown>,
    /// The parent window kept alive on the main thread while its file dialog is open: rfd
    /// reads raw Wayland and Win32 handles lazily on the worker thread, so dropping the window
    /// early would leave them dangling.
    dialog_parent: Option<(DialogId, Arc<Window>)>,
    /// The GPU the first window opened, which every later window draws with.
    gpu: Option<Gpu>,
    /// Whether a draw returned without error since the renderers were made again on a new
    /// GPU device.
    since_rebuild: SinceRebuild,
    /// The windows the app lists that failed, with their errors. They stay closed until the
    /// app stops listing them.
    failed: BTreeMap<WindowKey, DesktopError>,
    /// Whether the loop may open windows, which it can once winit has resumed it.
    started: bool,
    /// When the next step is due, once the loop has started.
    next_step: Option<Instant>,
    /// When the latest step ended, from which the price feeds count (ADR 0107).
    stepped: Option<Instant>,
    /// What gives each step its time.
    step_clock: StepClock,
    /// What stopped the app. winit's handlers can't return errors, so the first is kept here,
    /// the loop exits, and `run_windows` returns it.
    failure: Option<DesktopError>,
    /// The mode the app was last told the system shows.
    system_mode: Option<Mode>,
    /// The file drops the app gets before the loop waits again.
    drops: PendingDrops,
    /// Whether the windows' titles carry the `Dev` mark, as the last sync left them.
    titled_dev: bool,
    last_call: LastCall,
}

impl<A: MultiWindowApp> Runner<A> {
    /// Serves the developer channel, and gives the windows the `Dev` mark in their titles if it
    /// opened, or takes it away if it closed.
    fn dev_channel_woke(&mut self, event_loop: &ActiveEventLoop) -> Result<(), DesktopError> {
        self.serve_dev_channel()?;
        if self.host.dev_channel_open() == self.titled_dev {
            return Ok(());
        }
        self.sync_windows(event_loop)
    }

    /// Answers the developer channel's requests, with the app's windows for `app.info`,
    /// and hands the app the permission prompt a request opened, if one did.
    fn serve_dev_channel(&mut self) -> Result<(), DesktopError> {
        // An export can arrive after a theme edit but before the next redraw.
        self.follow_fonts();
        let view = AppView {
            windows: self.app.windows(),
            layout: self.app.chart_windows(),
            gpu: self.gpu.as_ref(),
            display: Some(&|key| {
                let shown = self.shown.get(&key)?;
                let theme = self
                    .app
                    .window_theme(key)
                    .or_else(|| self.app.theme())
                    .unwrap_or(&self.options.theme);
                Some((shown.scale_factor, theme))
            }),
        };
        self.host.serve_dev_channel(&view);
        if let Some(prompt) = self.host.take_dev_prompt()
            && self.app.developer_tool_prompt(&mut self.host, prompt)?
        {
            self.redraw_all();
        }
        Ok(())
    }

    /// Opens and closes windows to match the app's list, and stops the loop once it's empty.
    fn sync_windows(&mut self, event_loop: &ActiveEventLoop) -> Result<(), DesktopError> {
        if !self.started {
            return Ok(());
        }
        let wanted = self.app.windows();
        let wanted_keys: Vec<WindowKey> = wanted.iter().map(|&(key, _)| key).collect();
        self.failed.retain(|key, _| wanted_keys.contains(key));
        let shown_keys: Vec<WindowKey> = self.shown.keys().copied().collect();
        let failed_keys: Vec<WindowKey> = self.failed.keys().copied().collect();
        let (open, close) = windows_to_change(&shown_keys, &wanted_keys, &failed_keys);
        for key in close {
            self.shown.remove(&key);
            self.host.presses.forget(key);
        }
        let dev = self.host.dev_channel_open();
        self.titled_dev = dev;
        for (key, title) in wanted {
            let title = window_title(&title, dev);
            if open.contains(&key) {
                let frame = self.app.frame(key);
                match self.open_window(event_loop, title, frame) {
                    Ok(shown) => {
                        self.shown.insert(key, shown);
                        self.report_frame(key);
                    }
                    Err(error) => self.window_failed(key, error)?,
                }
            } else if let Some(shown) = self.shown.get_mut(&key)
                && shown.title != title
            {
                shown.window.set_title(&title);
                shown.title = title;
            }
        }
        self.follow_fonts();
        if self.shown.is_empty() {
            event_loop.exit();
            return ending_failure(&mut self.failed).map_or(Ok(()), Err);
        }
        Ok(())
    }

    fn open_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        title: String,
        frame: WindowFrame,
    ) -> Result<Shown, DesktopError> {
        let attributes = with_frame(attributes(title.clone(), &self.options), frame, event_loop);
        let window = Arc::new(event_loop.create_window(attributes)?);
        let scale_factor = sanitize_scale(window.scale_factor());
        #[cfg(windows)]
        {
            session_end::watch(&window);
            self.fit_icon(&window, scale_factor);
        }
        let renderer =
            Self::open_renderer(event_loop, &mut self.gpu, &window, scale_factor, &self.host)?;
        self.host.use_scale_factor(scale_factor);
        self.system_theme(window.theme());
        Ok(Shown {
            window,
            renderer,
            input: InputTranslator::with_scale_factor(scale_factor),
            scale_factor,
            cursor: Cursor::Arrow,
            caret: None,
            title_bar_clicks: TitleBarClicks::default(),
            frame,
            settling: frame.maximized || frame.full_screen,
            title,
        })
    }

    /// Fits the window `key`'s renderer to its new `size` and draws it again.
    fn resized(&mut self, key: WindowKey, size: PhysicalSize<u32>) {
        if let Some(shown) = self.shown.get_mut(&key) {
            shown.renderer.resize(size.width, size.height);
            shown.window.request_redraw();
        }
        self.report_frame(key);
    }

    /// Tells the app where the window `key` is now and how large, if that changed since it was
    /// last told.
    fn report_frame(&mut self, key: WindowKey) {
        let Some(shown) = self.shown.get_mut(&key) else {
            return;
        };
        let seen = Seen::of(&shown.window);
        shown.settling = still_settling(shown.settling, seen);
        if shown.settling {
            return;
        }
        let frame = next_frame(shown.frame, seen);
        if frame != shown.frame {
            shown.frame = frame;
            self.app.frame_changed(key, frame);
        }
    }

    /// A renderer for `window` on `gpu`, or on a new GPU, which `gpu` then keeps, if it has
    /// none. A new GPU's instance holds the event loop's display, not a window: wgpu keeps it
    /// as long as the GPU lives, and a window it held would stay on screen after it closed.
    fn open_renderer(
        event_loop: &ActiveEventLoop,
        gpu: &mut Option<Gpu>,
        window: &Arc<Window>,
        scale_factor: f64,
        host: &Host,
    ) -> Result<WindowRenderer, RendererError> {
        let size = window.inner_size();
        let mut renderer = match gpu {
            Some(gpu) => {
                WindowRenderer::with_gpu(gpu, Arc::clone(window), size.width, size.height)?
            }
            None => WindowRenderer::new(
                event_loop.owned_display_handle(),
                Arc::clone(window),
                size.width,
                size.height,
            )?,
        };
        renderer.set_scale_factor(scale_factor);
        if let Some(fonts) = host.fonts() {
            renderer.set_fonts(Arc::clone(fonts));
        }
        if gpu.is_none() {
            *gpu = Some(renderer.gpu());
        }
        Ok(renderer)
    }

    /// Closes the window `key`, which failed with `error`, and tells the app. The window stays
    /// closed while the app lists it.
    fn window_failed(&mut self, key: WindowKey, error: DesktopError) -> Result<(), DesktopError> {
        self.shown.remove(&key);
        self.host.presses.forget(key);
        self.app.window_failed(&mut self.host, key, &error)?;
        self.failed.insert(key, error);
        Ok(())
    }

    /// Opens a new GPU device after the old one was lost, and makes every window's renderer
    /// again on it. A window whose renderer can't be made fails alone.
    fn rebuild_renderers(&mut self, event_loop: &ActiveEventLoop) -> Result<(), DesktopError> {
        self.gpu = None;
        self.since_rebuild = SinceRebuild::NothingDrawn;
        let keys: Vec<WindowKey> = self.shown.keys().copied().collect();
        for key in keys {
            let Some(Shown {
                window,
                renderer,
                input,
                scale_factor,
                cursor,
                caret,
                title_bar_clicks,
                frame,
                settling,
                title,
            }) = self.shown.remove(&key)
            else {
                continue;
            };
            // Vulkan and DX12 give a window one swap chain at a time, and configuring a second
            // surface while the old one lives fails, which wgpu turns into a panic. The old
            // renderer's surface goes first.
            drop(renderer);
            match Self::open_renderer(event_loop, &mut self.gpu, &window, scale_factor, &self.host)
            {
                Ok(renderer) => {
                    window.request_redraw();
                    self.shown.insert(
                        key,
                        Shown {
                            window,
                            renderer,
                            input,
                            scale_factor,
                            cursor,
                            caret,
                            title_bar_clicks,
                            frame,
                            settling,
                            title,
                        },
                    );
                }
                Err(error) => self.window_failed(key, error.into())?,
            }
        }
        Ok(())
    }

    /// Gives Windows the icon sizes for `window` at `scale`. At 150% the title bar shows the
    /// small icon 24 pixels across, so the 16-pixel drawing would be scaled up.
    #[cfg(windows)]
    fn fit_icon(&self, window: &Window, scale: f64) {
        use winit::platform::windows::WindowExtWindows as _;
        if let Some(icon) = &self.options.icon {
            let (small, large) = icon.windows_sizes(scale);
            window.set_window_icon(small.map(|size| size.icon.clone()));
            window.set_taskbar_icon(large.map(|size| size.icon.clone()));
        }
    }

    /// Runs one step if it's due, and sets when the loop wakes for the next.
    fn step_if_due(&mut self, event_loop: &ActiveEventLoop) -> Result<(), DesktopError> {
        let now = monotonic_now();
        if let Some(sources) = due_step(now, self.next_step, feeds_due(&self.host, self.stepped)) {
            self.step(sources)?;
            self.delivered()?;
            self.redraw_all();
            let waiting = self.host.graph().feedback_waiting();
            // A step for the feeds leaves the timer where it was, as one that the network woke.
            if sources == WakeSources::Yes || waiting {
                self.next_step = Some(next_step_at(now, self.options.step_every, waiting));
            }
            // The app may open or close windows as it steps, with no window event to follow.
            self.sync_windows(event_loop)?;
        }
        self.wait_for_next(event_loop);
        Ok(())
    }

    /// Sets when the loop wakes if nothing else happens.
    fn wait_for_next(&self, event_loop: &ActiveEventLoop) {
        if let Some(next) = next_wake(self.next_step, feeds_due(&self.host, self.stepped)) {
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }

    /// Steps the graph at the time [`StepClock`] gives. A step on the timer runs the app's
    /// `before_step` first, so its sources wake at their own pace; a step the network woke
    /// doesn't, or a timed source would wake as often as a feed sends.
    fn step(&mut self, sources: WakeSources) -> Result<(), DesktopError> {
        let now = self.step_clock.step(wall_clock_nanos(), monotonic_now());
        if sources == WakeSources::Yes {
            self.app.before_step(&mut self.host, now)?;
        }
        let stepped = self.host.step(now);
        self.stepped = Some(monotonic_now());
        match stepped {
            Ok(()) => Ok(()),
            Err(error) => self.app.step_failed(error),
        }
    }

    /// Lets the app read what the bus delivered, and draws again if that changed a window.
    fn delivered(&mut self) -> Result<(), DesktopError> {
        if self.app.delivered(&mut self.host)? {
            self.redraw_all();
        }
        Ok(())
    }

    fn input(&mut self, key: WindowKey, input: &Input) -> Result<(), DesktopError> {
        let Some(shown) = self.shown.get(&key) else {
            return Ok(());
        };
        let scale_factor = shown.scale_factor;
        let size = logical_size(shown.window.inner_size(), scale_factor);
        self.host.use_scale_factor(scale_factor);
        let _fonts = self.host.enter_theme(self.window_theme(key));
        let app = &mut self.app;
        let handle = |host: &mut Host| app.input(host, key, input, size);
        if self.host.with_input(key, input, handle)? {
            self.redraw_all();
        }
        let on_title_bar = self.app.take_title_bar_press(key);
        let pressed = matches!(
            input,
            Input::Pointer(PointerEvent {
                action: PointerAction::Pressed(_),
                ..
            })
        );
        if on_title_bar || pressed {
            self.title_bar_press(key, on_title_bar, monotonic_now());
        }
        self.pointer_and_caret(key);
        // What the input published, such as a crosshair, reaches the other windows now
        // instead of after the next step.
        self.host.deliver();
        self.delivered()
    }

    /// Moves the window `key` with the pointer after a press at `now` on its title bar's bare
    /// part, `on_title_bar`, or maximizes it or puts it back if that press is the second of a
    /// double-click. A press elsewhere ends the double-click.
    fn title_bar_press(&mut self, key: WindowKey, on_title_bar: bool, now: Instant) {
        let interval = self.app.double_click();
        let Some(shown) = self.shown.get_mut(&key) else {
            return;
        };
        match shown.title_bar_clicks.press(on_title_bar, now, interval) {
            Some(TitleBarAction::Drag) => {
                // A platform that can't move windows this way leaves it where it is.
                let _moved = shown.window.drag_window();
            }
            Some(TitleBarAction::Maximize) => {
                shown.window.set_maximized(!shown.window.is_maximized());
            }
            None => {}
        }
    }

    /// Hands the app what the input method composed or committed in the window `key`.
    fn text(&mut self, key: WindowKey, event: TextEvent) -> Result<(), DesktopError> {
        if let Some(shown) = self.shown.get(&key) {
            self.host.use_scale_factor(shown.scale_factor);
        }
        let _fonts = self.host.enter_theme(self.window_theme(key));
        if self.app.text(&mut self.host, key, event)? {
            self.redraw_all();
        }
        self.pointer_and_caret(key);
        self.host.deliver();
        self.delivered()
    }

    /// Shows the cursor the app asks for over the window `key`, and turns the input method on
    /// by the caret the app gives, or off without one, when either changed (or the window's scale
    /// changed so Win32/X11 re-convert the logical caret to physical coordinates).
    fn pointer_and_caret(&mut self, key: WindowKey) {
        let cursor = self.app.cursor(key);
        let caret = self
            .app
            .text_area(&self.host, key)
            .and_then(|area| ImeArea::of(area.caret));
        let Some(shown) = self.shown.get_mut(&key) else {
            return;
        };
        if shown.cursor != cursor {
            shown.cursor = cursor;
            shown.window.set_cursor(cursor_icon(cursor));
        }
        let update = ime_update(shown.caret, caret, shown.scale_factor);
        if let Some(allowed) = update.allowed {
            shown.window.set_ime_allowed(allowed);
        }
        if let Some(area) = update.cursor_area {
            shown
                .window
                .set_ime_cursor_area(area.position(), area.size());
        }
        shown.caret = update.next;
    }

    /// Moves the host's measurer on if the fonts or weights of the app's theme or a window's
    /// changed since the last frame, so native screens measure their text again.
    fn follow_fonts(&mut self) {
        let app = self.app.theme().unwrap_or(&self.options.theme);
        let windows = self
            .shown
            .keys()
            .map(|&key| self.app.window_theme(key).unwrap_or(app));
        let charts = self
            .app
            .chart_windows()
            .into_iter()
            .flat_map(crate::Windows::chart_themes);
        let themes = core::iter::once(app).chain(windows).chain(charts);
        if let Some(fonts) = self.host.follow_fonts(themes) {
            for shown in self.shown.values_mut() {
                shown.renderer.set_fonts(Arc::clone(fonts));
            }
        }
    }

    fn window_theme(&self, key: WindowKey) -> &Theme {
        self.app
            .window_theme(key)
            .or_else(|| self.app.theme())
            .unwrap_or(&self.options.theme)
    }

    /// Hands the app the file drops winit reported, and delivers what it published.
    fn file_drops(&mut self) -> Result<(), DesktopError> {
        for (key, drop) in self.drops.take() {
            if self.app.file_drop(&mut self.host, key, &drop)? {
                self.redraw_all();
            }
            self.host.deliver();
            self.delivered()?;
        }
        Ok(())
    }

    /// Tells the app the system shows `theme`, if that's news, and draws again if the app asks.
    fn system_theme(&mut self, theme: Option<SystemTheme>) {
        if let Some(mode) = system_mode_change(self.system_mode, theme) {
            self.system_mode = Some(mode);
            if self.app.system_mode_changed(mode) {
                self.redraw_all();
            }
        }
    }

    /// Asks every window to draw again. A linked crosshair can change any of them, and an app
    /// has a few windows, so the loop doesn't track which.
    fn redraw_all(&self) {
        for shown in self.shown.values() {
            shown.window.request_redraw();
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop, key: WindowKey) -> Result<(), DesktopError> {
        self.follow_fonts();
        let Some(shown) = self.shown.get_mut(&key) else {
            return Ok(());
        };
        let scale_factor = shown.scale_factor;
        let size = logical_size(shown.window.inner_size(), scale_factor);
        self.host.use_scale_factor(scale_factor);
        let _fonts = self.host.enter_theme(self.window_theme(key));
        let shell_before = self.host.running_shell();
        let commands = self.app.draw(&mut self.host, key, size)?;
        if self.host.running_shell() != shell_before {
            self.redraw_all();
        }
        self.pointer_and_caret(key);
        let Some(shown) = self.shown.get_mut(&key) else {
            return Ok(());
        };
        let theme = self
            .app
            .window_theme(key)
            .or_else(|| self.app.theme())
            .unwrap_or(&self.options.theme);
        let Err(error) = shown.renderer.draw(theme, &commands) else {
            self.since_rebuild = SinceRebuild::Drawn;
            return Ok(());
        };
        match draw_failure(&error, self.since_rebuild) {
            DrawFailure::Rebuild => self.rebuild_renderers(event_loop),
            DrawFailure::CloseWindow => self.window_failed(key, error.into()),
            DrawFailure::Stop => Err(error.into()),
        }
    }

    fn key_of(&self, id: WindowId) -> Option<WindowKey> {
        self.shown
            .iter()
            .find(|(_, shown)| shown.window.id() == id)
            .map(|(&key, _)| key)
    }

    /// Sends committed text for a plain key press when the window `key` had a focused text field
    /// both before and after [`input`](Self::input) ran, so a key that just opened, revealed or
    /// closed a field never also types into it (ADR 0009).
    fn typed_text(
        &mut self,
        key: WindowKey,
        event: &WindowEvent,
        input: Option<&Input>,
        had_caret: bool,
    ) -> Result<(), DesktopError> {
        let WindowEvent::KeyboardInput {
            event: key_event, ..
        } = event
        else {
            return Ok(());
        };
        let Some(Input::Key(translated)) = input else {
            return Ok(());
        };
        let caret_now = self
            .shown
            .get(&key)
            .is_some_and(|shown| shown.caret.is_some());
        if had_caret
            && caret_now
            && let Some(text) = typed(
                key_event.state.is_pressed(),
                translated.modifiers,
                key_event.text.as_deref(),
            )
        {
            self.text(key, text)?;
        }
        Ok(())
    }

    /// Notes that the window `key` is no longer active if `event` says so before winit does.
    fn note_lost_focus(&mut self, key: WindowKey, event: &WindowEvent) {
        if let WindowEvent::KeyboardInput {
            event: key_event,
            is_synthetic,
            ..
        } = event
            && loses_focus(key_event.state, *is_synthetic)
        {
            self.host.note_window_active(key, false);
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the host acts on a few of winit's window events; input goes through the translator"
    )]
    fn on_window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        key: WindowKey,
        event: &WindowEvent,
    ) -> Result<(), DesktopError> {
        let had_caret = self
            .shown
            .get(&key)
            .is_some_and(|shown| shown.caret.is_some());
        let input = self
            .shown
            .get_mut(&key)
            .and_then(|shown| shown.input.translate(event));
        self.note_lost_focus(key, event);
        if let Some(input) = &input {
            self.input(key, input)?;
        }
        self.typed_text(key, event, input.as_ref(), had_caret)?;
        self.drops.add(key, event);
        // Outside the match: clippy doesn't check the wildcard of a match with a `cfg` arm.
        #[cfg(windows)]
        if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = *event
            && let Some(shown) = self.shown.get(&key)
        {
            self.fit_icon(&shown.window, sanitize_scale(scale_factor));
        }
        match *event {
            WindowEvent::CloseRequested => {
                self.app.close_requested(&mut self.host, key)?;
                // A window the app kept open may show why.
                self.redraw_all();
            }
            WindowEvent::Focused(focused) => {
                self.host.note_window_active(key, focused);
                if self.app.focused(&mut self.host, key, focused) {
                    self.redraw_all();
                }
            }
            WindowEvent::Resized(size) => self.resized(key, size),
            WindowEvent::Moved(_) => self.report_frame(key),
            WindowEvent::RedrawRequested => self.redraw(event_loop, key)?,
            WindowEvent::Ime(ref ime) => {
                if let Some(text) = text_event(ime) {
                    self.text(key, text)?;
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(shown) = self.shown.get_mut(&key) {
                    let scale = apply_scale_change(
                        &mut shown.scale_factor,
                        &mut shown.input,
                        &self.host,
                        scale_factor,
                    );
                    shown.renderer.set_scale_factor(scale);
                    shown.window.request_redraw();
                }
                // The `Resized` that follows reports the frame: `inner_size` may still be the
                // size at the old scale here.
                self.pointer_and_caret(key);
            }
            WindowEvent::ThemeChanged(theme) => self.system_theme(Some(theme)),
            _ => {}
        }
        Ok(())
    }

    /// Steps the graph once a plugin's network result waits for its node.
    fn network_woke(&mut self, event_loop: &ActiveEventLoop) {
        // The step passes the network's reports on and wakes their nodes. The next tick stays
        // where it was, unless a feedback edge holds changes or a node asked to update again,
        // such as a broker's fills or a chunked load, which runs at once (ADR 0042).
        let stepped = self.step(WakeSources::No).and_then(|()| self.delivered());
        self.redraw_all();
        if self.host.graph().feedback_waiting() {
            self.next_step = Some(monotonic_now());
        }
        if let Err(failure) = stepped.and_then(|()| self.sync_windows(event_loop)) {
            self.fail(event_loop, failure);
        }
    }

    /// Shows the folder or share dialog the app asked for, if it asked for one, over its window.
    fn show_file_dialog(&mut self, event_loop: &ActiveEventLoop) {
        if !self.started || event_loop.exiting() {
            return;
        }
        let Some(dialog) = self.host.file_dialogs.take_queued() else {
            return;
        };
        let parent = dialog
            .parent
            .and_then(|key| self.shown.get(&key))
            .map(|shown| Arc::clone(&shown.window));
        let id = dialog.id;
        self.host
            .file_dialogs
            .show(dialog, &NativePicker, parent.as_deref());
        self.dialog_parent = parent.map(|window| (id, window));
    }

    /// Gives the app the dialog's answer, releases its retained parent window, and lets
    /// the bus deliver what the app published.
    fn file_answers(&mut self) -> Result<(), DesktopError> {
        if deliver_file_answers(&mut self.app, &mut self.host, &mut self.dialog_parent)? {
            self.redraw_all();
        }
        Ok(())
    }

    fn finish_plugin_loads(&mut self) -> Result<(), DesktopError> {
        if deliver_plugin_loads(&mut self.app, &mut self.host)? {
            self.redraw_all();
        }
        Ok(())
    }

    fn give_last_call(&mut self) {
        self.last_call
            .give(&mut self.app, &mut self.host, &mut self.failure);
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, failure: DesktopError) {
        if self.failure.is_none() {
            self.failure = Some(failure);
        }
        event_loop.exit();
    }
}

impl<A: MultiWindowApp> ApplicationHandler<Woke> for Runner<A> {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.host.presses.turn(Loop::Works);
        // A step is due on the first wake and when the timer ran out. Input wakes the loop too,
        // and doesn't step it.
        let timer = matches!(
            cause,
            StartCause::Init | StartCause::ResumeTimeReached { .. }
        );
        // After the last call the graph mustn't step again.
        if timer
            && !self.last_call.given
            && let Err(failure) = self.step_if_due(event_loop)
        {
            self.fail(event_loop, failure);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Woke) {
        if self.last_call.given {
            return;
        }
        match event {
            Woke::Network => self.network_woke(event_loop),
            Woke::DevChannel => {
                if let Err(failure) = self.dev_channel_woke(event_loop) {
                    self.fail(event_loop, failure);
                }
            }
            Woke::FileDialog => {
                let answered = self.file_answers();
                if let Err(failure) = answered.and_then(|()| self.sync_windows(event_loop)) {
                    self.fail(event_loop, failure);
                }
            }
            Woke::PluginCompiled => {
                let loaded = self.finish_plugin_loads();
                if let Err(failure) = loaded.and_then(|()| self.sync_windows(event_loop)) {
                    self.fail(event_loop, failure);
                }
            }
            #[cfg(unix)]
            Woke::Terminated => event_loop.exit(),
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.started = true;
        // A module that arrived before the loop set its wake rang nothing, and its wake stays
        // pending until a finish clears it, so the loop finishes such loads here.
        let loaded = self.finish_plugin_loads();
        if let Err(failure) = loaded.and_then(|()| self.sync_windows(event_loop)) {
            self.fail(event_loop, failure);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        #[cfg(windows)]
        if session_end::has_ended() {
            // `session_end` sends each window's end of the session here as a `CloseRequested`.
            // The first gives the last call, before Windows may end the process, and no later
            // event matters.
            self.give_last_call();
            event_loop.exit();
            return;
        }
        let Some(key) = self.key_of(window_id) else {
            return;
        };
        let handled = self.on_window_event(event_loop, key, &event);
        if let Err(failure) = handled.and_then(|()| self.sync_windows(event_loop)) {
            self.fail(event_loop, failure);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.last_call.given {
            return;
        }
        // Every window that redraws in this pass of the loop has drawn, so the frame ends here
        // for the series' budget.
        self.host.series_mut().end_frame();
        // winit has sent every file of a drag by now, so the app gets them as one group.
        if !self.drops.0.is_empty() {
            let handled = self.file_drops();
            if let Err(failure) = handled.and_then(|()| self.sync_windows(event_loop)) {
                self.fail(event_loop, failure);
            }
        }
        // The app asks for a dialog from its calls, so it shows once they and window sync ran.
        self.show_file_dialog(event_loop);
        // An event, such as a load that finished, may have made a price feed due.
        self.wait_for_next(event_loop);
        self.host.presses.turn(Loop::Waits);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.give_last_call();
    }
}

/// Gives `app` the folder or share dialog answer that has arrived on `host`, releases
/// `dialog_parent` if it was kept for that dialog, lets the bus deliver, and returns whether the
/// windows should draw again.
fn deliver_file_answers<A: MultiWindowApp, P>(
    app: &mut A,
    host: &mut Host,
    dialog_parent: &mut Option<(DialogId, P)>,
) -> Result<bool, DesktopError> {
    let Some((id, answer)) = host.file_dialogs.take_answer() else {
        return Ok(false);
    };
    if dialog_parent.as_ref().is_some_and(|&(kept, _)| kept == id) {
        *dialog_parent = None;
    }
    let mut redraw = match answer {
        DialogAnswer::Folder(answer) => app.folder_chosen(host, id, answer)?,
        DialogAnswer::Share(answer) => app.share_chosen(host, id, answer)?,
    };
    host.deliver();
    redraw |= app.delivered(host)?;
    Ok(redraw)
}

/// Loads the plugins whose modules arrived on `host`, gives `app` how each load ended, lets
/// the bus deliver, and returns whether the windows should draw again.
fn deliver_plugin_loads<A: MultiWindowApp>(
    app: &mut A,
    host: &mut Host,
) -> Result<bool, DesktopError> {
    let finished = host.finish_loads();
    if finished.is_empty() {
        return Ok(false);
    }
    let mut redraw = false;
    for loaded in finished {
        redraw |= app.plugin_loaded(host, loaded)?;
    }
    host.deliver();
    redraw |= app.delivered(host)?;
    Ok(redraw)
}

/// Whether the app has had its last call with the host, which it gets once however the loop
/// ends.
#[derive(Debug, Default)]
struct LastCall {
    given: bool,
}

impl LastCall {
    /// Gives `app` its last call, as [`last_call`] does, unless it had it.
    fn give<A: MultiWindowApp>(
        &mut self,
        app: &mut A,
        host: &mut Host,
        failure: &mut Option<DesktopError>,
    ) {
        if !std::mem::replace(&mut self.given, true) {
            last_call(app, host, failure);
        }
    }
}

/// Gives `app` its last call with `host` if it still lists windows as the loop ends (see
/// [`App::exiting`]). A failed save becomes the failure, or joins it as [`DesktopError::Exit`].
fn last_call<A: MultiWindowApp>(app: &mut A, host: &mut Host, failure: &mut Option<DesktopError>) {
    if app.windows().is_empty() {
        return;
    }
    if let Err(save) = app.exiting(host, failure.as_ref()) {
        *failure = Some(match failure.take() {
            Some(failure) => DesktopError::Exit {
                failure: Box::new(failure),
                save: Box::new(save),
            },
            None => save,
        });
    }
}

/// The wall clock, in nanoseconds since the Unix epoch, saturating at the ends of `i64`.
#[expect(
    clippy::disallowed_methods,
    reason = "the host gives the graph and the log their time from the wall clock (DESIGN §7); the \
              journal records the graph's"
)]
pub(crate) fn wall_clock_nanos() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |nanos| -nanos),
    }
}

/// A clock in nanoseconds since its first read, which never goes back, for an app to time
/// what it measures with: each series' Draw ([`SeriesInstances::set_clock`] with
/// [`DRAW_BUDGET_NANOS`]) and each node's update (`Meter::set_clock`), sharing one clock. No
/// node or draw list sees it.
///
/// [`SeriesInstances::set_clock`]: achart_chart::SeriesInstances::set_clock
/// [`DRAW_BUDGET_NANOS`]: achart_chart::DRAW_BUDGET_NANOS
#[must_use]
pub fn monotonic_clock() -> achart_chart::Clock {
    let start = monotonic_now();
    std::rc::Rc::new(move || {
        u64::try_from(monotonic_now().duration_since(start).as_nanos()).unwrap_or(u64::MAX)
    })
}

/// What a press on a title bar's bare part does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TitleBarAction {
    /// Moves the window with the pointer.
    Drag,
    /// Maximizes the window, or puts it back.
    Maximize,
}

/// The presses on a window's title bar that may make a double-click.
#[derive(Clone, Copy, Debug, Default)]
struct TitleBarClicks {
    /// When the last press on the title bar's bare part was, if no press came after it.
    last: Option<Instant>,
}

impl TitleBarClicks {
    /// What a press at `now` does, on the title bar's bare part if `on_title_bar`: the second of
    /// two there within `interval` maximizes, any other there drags, and one elsewhere does
    /// nothing and ends the double-click.
    fn press(
        &mut self,
        on_title_bar: bool,
        now: Instant,
        interval: Duration,
    ) -> Option<TitleBarAction> {
        let last = self.last.take();
        if !on_title_bar {
            return None;
        }
        match last {
            Some(last) if now.saturating_duration_since(last) <= interval => {
                Some(TitleBarAction::Maximize)
            }
            Some(_) | None => {
                self.last = Some(now);
                Some(TitleBarAction::Drag)
            }
        }
    }
}

/// A clock that never goes back, for when the next step is due.
#[expect(
    clippy::disallowed_methods,
    reason = "the event loop's timer needs a clock, and so do its steps while the wall clock is \
              behind; the journal records their times"
)]
fn monotonic_now() -> Instant {
    Instant::now()
}

#[cfg(test)]
mod tests;
