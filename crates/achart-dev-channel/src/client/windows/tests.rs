//! The pipe and user check against a pipe this test process serves.

use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use super::*;

fn pipe_name(case: &str) -> String {
    format!(
        r"\\.\pipe\achart-dev-channel-test-{}-{case}",
        std::process::id()
    )
}

/// Creates a pipe instance served by this process; dropping the handle removes it.
#[expect(unsafe_code, reason = "a Win32 call to serve a pipe in a test")]
fn serve_pipe(name: &str) -> OwnedHandle {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 name that outlives the call, and the null
    // security attributes give the default access list.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            std::ptr::null(),
        )
    };
    assert_ne!(
        handle,
        INVALID_HANDLE_VALUE,
        "CreateNamedPipeW: {}",
        io::Error::last_os_error()
    );
    // SAFETY: `handle` is a new pipe handle that nothing else owns or closes.
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

fn discovery(address: &str, pid: u32) -> Discovery {
    Discovery {
        protocol: crate::PROTOCOL,
        pid,
        app: "AChart 0.3.0".to_owned(),
        engine: "0.1.0".to_owned(),
        address: address.to_owned(),
        token: "ab".repeat(32),
    }
}

#[test]
fn the_server_of_our_own_pipe_is_this_process_and_user() {
    let name = pipe_name("own");
    let _server = serve_pipe(&name);
    let stream = open(&name).unwrap();
    assert_eq!(
        server_process_id(stream.as_raw_handle()).unwrap(),
        std::process::id(),
        "the pipe's server process"
    );
    let me = current_user().unwrap();
    let server = server_user(&stream, &discovery(&name, std::process::id())).unwrap();
    assert_eq!(server, me, "the server runs as this user");
}

#[test]
fn a_pipe_served_by_another_pid_than_channel_json_is_refused() {
    let name = pipe_name("pid");
    let _server = serve_pipe(&name);
    let stream = open(&name).unwrap();
    let other = std::process::id() + 4;
    let result = server_user(&stream, &discovery(&name, other));
    assert!(
        matches!(result, Err(ClientError::WrongProcess { expected, actual })
            if expected == other && actual == std::process::id()),
        "refused: {result:?}"
    );
}

#[test]
fn the_current_user_is_a_security_identifier() {
    let me = current_user().unwrap();
    // A SID starts with revision 1 and its count of sub-authorities, and is 8 bytes plus 4 per
    // sub-authority.
    assert_eq!(me.first(), Some(&1), "revision of {me:?}");
    let sub_authorities = usize::from(me[1]);
    assert_eq!(me.len(), 8 + 4 * sub_authorities, "length of {me:?}");
    assert_eq!(
        process_user(std::process::id()).unwrap(),
        me,
        "the same user read by pid"
    );
}

#[test]
fn a_process_that_doesnt_exist_has_no_user() {
    // Process ids are multiples of 4, so this one never exists.
    assert!(process_user(u32::MAX).is_err(), "no such process");
}

#[test]
fn only_local_pipes_are_opened() {
    for address in [
        "channel.sock",
        r"\\server\pipe\achart-dev-x",
        "/tmp/channel.sock",
    ] {
        assert!(
            matches!(open(address), Err(ClientError::BadAddress(_))),
            "{address} refused"
        );
    }
    assert!(
        matches!(
            open(&pipe_name("missing")),
            Err(ClientError::Unreachable(_))
        ),
        "a pipe nobody serves"
    );
}
