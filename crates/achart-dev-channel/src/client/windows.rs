//! The client's pipe and user check on Windows: a named pipe, its server's process id, and that
//! process's user.
//!
//! A pipe opened through `File` has no timeouts, so the client opens it for overlapped I/O and
//! waits for each read or write on an event, for at most the time left (ADR 0074).

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
    ERROR_PIPE_NOT_CONNECTED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OVERLAPPED, ReadFile, SECURITY_IDENTIFICATION, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    WaitForSingleObject,
};
use windows_sys::core::BOOL;

use super::ClientError;
use crate::discovery::Discovery;

/// The pipe, opened for overlapped I/O: read and write it only through [`read`] and [`write`],
/// since `File`'s own reads and writes don't wait for overlapped I/O to finish.
pub(super) type Stream = File;

/// A user's security identifier, as its bytes.
pub(super) type User = Vec<u8>;

/// Opens the pipe at `address`, which must be a pipe on this computer (`\\.\pipe\...`).
///
/// The client allows only identification, so a server can learn who the client is but can't
/// act as the client's user (impersonation).
pub(super) fn open(address: &str) -> Result<Stream, ClientError> {
    if !address.starts_with(r"\\.\pipe\") {
        return Err(ClientError::BadAddress(address.to_owned()));
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .open(address)
        .map_err(ClientError::Unreachable)
}

/// Reads what has arrived, waiting at most `timeout` for something to, or without a limit for
/// `None`. A wait that runs out fails with [`io::ErrorKind::TimedOut`].
#[expect(
    unsafe_code,
    reason = "an overlapped Win32 read, so the client can give up on a silent host (ADR 0074)"
)]
pub(super) fn read(
    stream: &mut Stream,
    buf: &mut [u8],
    timeout: Option<Duration>,
) -> io::Result<usize> {
    let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let buffer = buf.as_mut_ptr();
    let start = |pipe, op| {
        // SAFETY: `pipe` is the open pipe, `op` is live until the read finishes, and `buffer`
        // holds `len` bytes.
        unsafe { ReadFile(pipe, buffer, len, std::ptr::null_mut(), op) }
    };
    // SAFETY: the read writes into `buf`, which this function borrows mutably until
    // `run_overlapped` returns, by when the read has finished or been cancelled.
    let result = unsafe { run_overlapped(stream, timeout, start) };
    match result {
        // The server closed its end, which `File::read` reports as the end of the stream too.
        Err(error) if has_win32_code(&error, ERROR_BROKEN_PIPE) => Ok(0),
        result => result,
    }
}

/// Writes what fits, waiting at most `timeout` for room, or without a limit for `None`. A wait
/// that runs out fails with [`io::ErrorKind::TimedOut`].
#[expect(
    unsafe_code,
    reason = "an overlapped Win32 write, so the client can give up on a host that stopped reading (ADR 0074)"
)]
pub(super) fn write(
    stream: &mut Stream,
    buf: &[u8],
    timeout: Option<Duration>,
) -> io::Result<usize> {
    let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let buffer = buf.as_ptr();
    let start = |pipe, op| {
        // SAFETY: `pipe` is the open pipe, `op` is live until the write finishes, and `buffer`
        // holds `len` bytes.
        unsafe { WriteFile(pipe, buffer, len, std::ptr::null_mut(), op) }
    };
    // SAFETY: the write reads from `buf`, which this function borrows until `run_overlapped`
    // returns, by when the write has finished or been cancelled.
    unsafe { run_overlapped(stream, timeout, start) }
}

/// Starts one overlapped read or write with `start`, waits for it as [`wait_or_cancel`] does,
/// and returns how many bytes it moved. It returns only once the read or write has finished or
/// been cancelled, so nothing touches the buffer afterwards.
///
/// # Safety
///
/// `start` must start one read or write on the pipe it is given, with the `OVERLAPPED` it is
/// given, on a buffer that stays live until this function returns.
#[expect(
    unsafe_code,
    reason = "overlapped Win32 I/O, so the client can give up on a silent host (ADR 0074)"
)]
unsafe fn run_overlapped(
    stream: &Stream,
    timeout: Option<Duration>,
    start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> BOOL,
) -> io::Result<usize> {
    let event = create_event()?;
    let pipe = stream.as_raw_handle();
    // SAFETY: OVERLAPPED is plain data, and all zeros is how a read or write starts it.
    let mut op: OVERLAPPED = unsafe { std::mem::zeroed() };
    op.hEvent = event.as_raw_handle();
    let mut cancelled_because = None;
    if start(pipe, &raw mut op) == 0 {
        let error = io::Error::last_os_error();
        if !has_win32_code(&error, ERROR_IO_PENDING) {
            return Err(error);
        }
        // SAFETY: `pipe` is live, and `op` is the pending read's or write's, with its event.
        cancelled_because = unsafe { wait_or_cancel(pipe, &op, timeout) };
    }
    let mut moved = 0;
    // SAFETY: `pipe`, `op` and its event are live. Waiting (`1`) returns only once the read or
    // write has finished or its cancel has, so the buffer is free afterwards.
    let ok = unsafe { GetOverlappedResult(pipe, &raw const op, &raw mut moved, 1) };
    if ok == 0 {
        let error = io::Error::last_os_error();
        return Err(match cancelled_because {
            Some(why) if has_win32_code(&error, ERROR_OPERATION_ABORTED) => why,
            Some(_) | None => error,
        });
    }
    // A read or write that finished just as the wait ran out keeps its bytes.
    Ok(usize::try_from(moved).unwrap_or(usize::MAX))
}

/// Waits up to `timeout` for the pending read or write `op` to set its event. If the wait ends
/// first, cancels the read or write and returns the error to report should the cancel take:
/// [`io::ErrorKind::TimedOut`], or why the wait failed.
///
/// # Safety
///
/// `pipe` must be live, and `op` the `OVERLAPPED` of a read or write pending on it, with an
/// event.
#[expect(
    unsafe_code,
    reason = "Win32 calls on a pending overlapped read or write (ADR 0074)"
)]
unsafe fn wait_or_cancel(
    pipe: HANDLE,
    op: &OVERLAPPED,
    timeout: Option<Duration>,
) -> Option<io::Error> {
    // SAFETY: the caller guarantees `op.hEvent` is a live event handle.
    let waited = unsafe { WaitForSingleObject(op.hEvent, millis(timeout)) };
    if waited == WAIT_OBJECT_0 {
        return None;
    }
    let why = if waited == WAIT_TIMEOUT {
        io::ErrorKind::TimedOut.into()
    } else {
        io::Error::last_os_error()
    };
    // SAFETY: the caller guarantees `pipe` is live and `op` is its pending read's or write's.
    // This fails only when the read or write has finished in the meantime, which the caller's
    // wait on its result then sees, so the result needs no check.
    unsafe {
        CancelIoEx(pipe, op);
    }
    Some(why)
}

/// A manual-reset event that isn't set, for one overlapped read or write to set.
#[expect(
    unsafe_code,
    reason = "a Win32 call and taking ownership of the handle it returns (ADR 0074)"
)]
fn create_event() -> io::Result<OwnedHandle> {
    // SAFETY: null attributes and name ask for a default unnamed event.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `event` is a valid event handle that nothing else owns or closes.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

/// `timeout` in whole milliseconds for a wait, rounded up so the wait never ends early. `None`
/// is `INFINITE`, and a finite timeout stays below it.
fn millis(timeout: Option<Duration>) -> u32 {
    let Some(timeout) = timeout else {
        return INFINITE;
    };
    let ms = timeout.as_nanos().div_ceil(1_000_000);
    u32::try_from(ms).unwrap_or(u32::MAX).min(INFINITE - 1)
}

/// Whether `error` is the Win32 error `code`.
fn has_win32_code(error: &io::Error, code: u32) -> bool {
    error.raw_os_error().and_then(|raw| u32::try_from(raw).ok()) == Some(code)
}

/// Whether a call on the pipe failed because the host closed it.
pub(super) fn is_closed(error: &io::Error) -> bool {
    [ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA, ERROR_BROKEN_PIPE]
        .into_iter()
        .any(|code| has_win32_code(error, code))
}

/// Checks the pipe's server is the process `channel.json` names, then returns that process's
/// user.
pub(super) fn server_user(stream: &Stream, discovery: &Discovery) -> Result<User, ClientError> {
    let pid = server_process_id(stream.as_raw_handle()).map_err(server_process_error)?;
    if pid != discovery.pid {
        return Err(ClientError::WrongProcess {
            expected: discovery.pid,
            actual: pid,
        });
    }
    process_user(pid).map_err(ClientError::PeerCheck)
}

/// A pipe the server has already closed, such as a host refusing a connection over its limit,
/// is the app closing the connection, as a Unix client sees it when its read ends. Any other
/// failure to read the server's process is a failed check.
fn server_process_error(error: io::Error) -> ClientError {
    if is_closed(&error) {
        ClientError::Closed
    } else {
        ClientError::PeerCheck(error)
    }
}

/// The user this process runs as.
pub(super) fn current_user() -> Result<User, ClientError> {
    process_user(std::process::id()).map_err(ClientError::PeerCheck)
}

fn process_user(pid: u32) -> io::Result<User> {
    let process = open_process(pid)?;
    let token = open_process_token(&process)?;
    token_user(&token)
}

#[expect(
    unsafe_code,
    reason = "a Win32 call; ADR 0074 requires the client to check the pipe server's process"
)]
fn server_process_id(pipe: RawHandle) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: `pipe` is the open pipe handle the caller borrows, and `pid` is a live local.
    let ok = unsafe { GetNamedPipeServerProcessId(pipe, &raw mut pid) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

#[expect(
    unsafe_code,
    reason = "a Win32 call and taking ownership of the handle it returns (ADR 0074)"
)]
fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: OpenProcess takes plain values and returns a new handle or null.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `handle` is a valid process handle that nothing else owns or closes.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[expect(
    unsafe_code,
    reason = "a Win32 call and taking ownership of the handle it returns (ADR 0074)"
)]
fn open_process_token(process: &OwnedHandle) -> io::Result<OwnedHandle> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `process` is a live process handle, and `token` is a live local that receives the
    // new handle.
    let ok = unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &raw mut token) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `token` is a valid token handle that nothing else owns or closes.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The bytes of the user's security identifier in an access token.
#[expect(
    unsafe_code,
    reason = "Win32 calls and reading the identifier they return; ADR 0074 compares users"
)]
fn token_user(token: &OwnedHandle) -> io::Result<User> {
    // A TOKEN_USER holds a pointer to the identifier, which follows it in the same buffer. 32
    // u64s (256 bytes) is room for the largest identifier, 68 bytes, after the 16-byte header,
    // and u64 keeps the header's pointer aligned.
    let mut buffer = [0_u64; 32];
    let mut length = 0;
    // SAFETY: `token` is a live token handle with query access, and `buffer` is a live local
    // whose size in bytes is the length given.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            u32::try_from(size_of_val(&buffer)).unwrap_or(u32::MAX),
            &raw mut length,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTokenInformation succeeded, so `buffer` starts with an aligned TOKEN_USER.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // SAFETY: `sid` points at a valid identifier inside `buffer`, which is still live.
    let sid_length = unsafe { GetLengthSid(sid) };
    let sid_length = usize::try_from(sid_length).unwrap_or(usize::MAX);
    // SAFETY: GetLengthSid gives the length of the valid identifier at `sid`, which
    // GetTokenInformation wrote into `buffer`, still live.
    let bytes = unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), sid_length) };
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests;
