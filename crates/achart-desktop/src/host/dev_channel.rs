//! Opening the developer control channel and answering its requests on the event loop
//! (ADR 0074).

use std::path::Path;

use achart_dev_channel::{ErrorAnswer, ErrorKind, Json, Request};

use super::Host;
use crate::dev_channel::{self, DevChannel, DevChannelError, HELLO_WITHIN, Options};
use crate::net::Wake;

impl Host {
    /// Opens the developer control channel in `folder`, for an app named `app`, such as
    /// `AChart 0.3.0`, and returns it; dropping the [`DevChannel`] closes it.
    ///
    /// The app passes a folder of its own, such as `dev` in its data folder; the host reads no
    /// environment variable or platform folder. The folder is made with only the user's access
    /// if it's missing, but its parent must exist. On macOS and Linux the socket goes in it as `channel.sock`, or, when that
    /// path is longer than a Unix socket takes, in `socket_folder` under a random name: the app
    /// passes `$XDG_RUNTIME_DIR` on Linux and the per-user temporary folder on macOS. Windows
    /// uses a named pipe and ignores `socket_folder`.
    ///
    /// While the channel is open, the event loop answers its requests between steps, and the
    /// folder holds `channel.lock`, `channel.json`, the socket and an `out` folder emptied
    /// each time the channel opens.
    ///
    /// # Errors
    ///
    /// A [`DevChannelError`]: this host or another instance has the channel open, the socket's
    /// path doesn't fit, a folder fails the checks, or a file, the token or the socket can't be
    /// made.
    pub fn open_dev_channel(
        &mut self,
        folder: &Path,
        socket_folder: Option<&Path>,
        app: &str,
    ) -> Result<DevChannel, DevChannelError> {
        self.open_dev_channel_with(&Options {
            folder,
            socket_folder,
            app,
            hello_within: HELLO_WITHIN,
        })
    }

    /// Whether the developer channel is open.
    #[must_use]
    pub fn dev_channel_open(&self) -> bool {
        self.dev_inbox
            .as_ref()
            .is_some_and(|inbox| !inbox.is_closed())
    }

    /// [`open_dev_channel`](Self::open_dev_channel) with every option given, as tests do.
    pub(crate) fn open_dev_channel_with(
        &mut self,
        options: &Options<'_>,
    ) -> Result<DevChannel, DevChannelError> {
        if self.dev_channel_open() {
            return Err(DevChannelError::AlreadyOpen);
        }
        let (channel, inbox) = dev_channel::open(options, self.dev_wake.clone())?;
        self.dev_inbox = Some(inbox);
        Ok(channel)
    }

    /// What the channel's connections ring when they have requests. The event loop sets it to
    /// wake itself.
    pub(crate) fn dev_wake(&self) -> &Wake {
        &self.dev_wake
    }

    /// Answers every request the channel's connections handed the loop since the last call, in
    /// the order they came, and forgets the channel once it has closed. The event loop calls it
    /// whenever [`dev_wake`](Self::dev_wake) rings.
    pub(crate) fn serve_dev_channel(&mut self) {
        self.dev_wake.clear();
        let Some(inbox) = &self.dev_inbox else {
            return;
        };
        let Some(requests) = inbox.take() else {
            self.dev_inbox = None;
            return;
        };
        for pending in requests {
            let result = self.answer_dev_request(&pending.request);
            pending.answer(result);
        }
    }

    /// The answer to one request. The operations of ADR 0074's table come with #516's second
    /// part; until then each is unknown.
    #[expect(
        clippy::unused_self,
        reason = "the operations read the host once they land"
    )]
    fn answer_dev_request(&mut self, request: &Request) -> Result<Json, ErrorAnswer> {
        Err(ErrorAnswer {
            kind: ErrorKind::UnknownOp,
            message: format!("no operation is named {:?}", request.op),
        })
    }
}
