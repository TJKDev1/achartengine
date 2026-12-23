//! Ends the event loop on SIGTERM, so the app gets its last call when a Linux session or a
//! service manager ends it, or a `kill` on macOS (ADR 0099).

use std::io::{self, Read as _};
use std::os::fd::IntoRawFd as _;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;

/// The pipe the signal handler writes to, which [`SigtermWatch::watch`] sets before the handler. It
/// is never closed, since a handler may be about to write to it on any thread.
static PIPE: AtomicI32 = AtomicI32::new(0);

/// While it lives, a first SIGTERM is passed on instead of ending the process.
#[derive(Debug)]
pub(super) struct SigtermWatch;

impl SigtermWatch {
    /// Calls `terminated` on a thread of its own at the first SIGTERM. A second one ends the
    /// process, so a save that hangs can still be stopped.
    ///
    /// Returns `None` if the process doesn't leave SIGTERM at its default, because the app
    /// handles it itself or whatever started it had it ignored.
    ///
    /// # Errors
    ///
    /// Any error of making the pipe or the thread, or of setting the handler. SIGTERM then ends
    /// the process as before.
    pub(super) fn watch(terminated: impl FnOnce() + Send + 'static) -> io::Result<Option<Self>> {
        if sigterm_action()? != libc::SIG_DFL {
            return Ok(None);
        }
        let (mut reader, writer) = io::pipe()?;
        thread::Builder::new()
            .name("achart-sigterm".into())
            .spawn(move || {
                if reader.read_exact(&mut [0]).is_ok() {
                    terminated();
                }
            })?;
        PIPE.store(writer.into_raw_fd(), Ordering::SeqCst);
        set_sigterm_action(passing_on())?;
        Ok(Some(Self))
    }
}

impl Drop for SigtermWatch {
    /// Lets SIGTERM end the process again, since no loop is left to end, unless the app has set
    /// a handler of its own by now.
    fn drop(&mut self) {
        if sigterm_action().is_ok_and(|action| action == passing_on()) {
            let _failed = set_sigterm_action(libc::SIG_DFL);
        }
    }
}

/// The signal handler: tells the thread. A handler may interrupt any code, so it does only what
/// is safe there, which leaves an atomic load and `write`.
#[expect(
    unsafe_code,
    reason = "a signal handler may only make async-signal-safe calls such as write (ADR 0099)"
)]
extern "C" fn pass_on(_signal: libc::c_int) {
    let byte = 1_u8;
    // SAFETY: the pipe stays open for the life of the process, and `byte` is one readable byte.
    unsafe {
        libc::write(PIPE.load(Ordering::SeqCst), (&raw const byte).cast(), 1);
    }
}

/// What SIGTERM does now.
fn sigterm_action() -> io::Result<libc::sighandler_t> {
    sigaction(None)
}

/// Makes SIGTERM do `action`. If that is a handler, it runs once, and the next SIGTERM does the
/// default.
fn set_sigterm_action(action: libc::sighandler_t) -> io::Result<()> {
    sigaction(Some(action)).map(drop)
}

/// Sets what SIGTERM does to `new`, or leaves it alone for `None`, and returns what it did
/// before.
#[expect(
    unsafe_code,
    reason = "std has no way to handle a signal, and sigaction is a C call (ADR 0099)"
)]
fn sigaction(new: Option<libc::sighandler_t>) -> io::Result<libc::sighandler_t> {
    // SAFETY: `sigaction` is a C struct of integers, for which zeros are valid: no flags, an
    // empty mask and the default action.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = new.unwrap_or(libc::SIG_DFL);
    action.sa_flags = libc::SA_RESETHAND | libc::SA_RESTART;
    let action = new.map_or(std::ptr::null(), |_| &raw const action);
    // SAFETY: both pointers are null or point to a `sigaction` that outlives the call, and a
    // handler set here is `pass_on`, which is safe to run in a signal.
    if unsafe { libc::sigaction(libc::SIGTERM, action, &raw mut old) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(old.sa_sigaction)
}

/// [`pass_on`] as `sigaction` takes it.
fn passing_on() -> libc::sighandler_t {
    let handler: extern "C" fn(libc::c_int) = pass_on;
    handler as libc::sighandler_t
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// One test, since a signal's handler belongs to the whole process.
    #[test]
    #[expect(unsafe_code, reason = "the test sends its own process a SIGTERM")]
    fn the_first_sigterm_is_passed_on_and_the_next_isnt() {
        let watch = || {
            let (sent, terminated) = mpsc::channel();
            let guard = SigtermWatch::watch(move || sent.send(()).unwrap()).unwrap();
            (guard, terminated)
        };

        set_sigterm_action(libc::SIG_IGN).unwrap();
        assert!(watch().0.is_none(), "an ignored SIGTERM stays ignored");
        assert_eq!(sigterm_action().unwrap(), libc::SIG_IGN, "unchanged");
        set_sigterm_action(libc::SIG_DFL).unwrap();

        let (guard, _terminated) = watch();
        assert!(guard.is_some(), "the default is replaced");
        assert_ne!(sigterm_action().unwrap(), libc::SIG_DFL, "while it lives");
        drop(guard);
        assert_eq!(sigterm_action().unwrap(), libc::SIG_DFL, "and put back");

        let (guard, _terminated) = watch();
        set_sigterm_action(libc::SIG_IGN).unwrap();
        drop(guard);
        assert_eq!(
            sigterm_action().unwrap(),
            libc::SIG_IGN,
            "what the app set meanwhile stays"
        );
        set_sigterm_action(libc::SIG_DFL).unwrap();

        let (guard, terminated) = watch();
        assert!(guard.is_some(), "it can be watched again");
        // SAFETY: a handler is set, so the signal doesn't end the test.
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0, "sent");
        assert_eq!(
            terminated.recv_timeout(Duration::from_secs(10)),
            Ok(()),
            "the signal is passed on"
        );
        assert_eq!(
            sigterm_action().unwrap(),
            libc::SIG_DFL,
            "a second one ends the process"
        );
    }
}
