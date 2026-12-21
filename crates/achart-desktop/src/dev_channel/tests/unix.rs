//! The channel against raw clients on a real Unix socket, and the checks of its folders.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use achart_dev_channel::{Answer, Discovery, ErrorKind, PROTOCOL};

use super::super::{
    DISCOVERY_FILE, DISCOVERY_TEMP, DevChannelError, LOCK_FILE, OUT_FOLDER, Options,
};
use super::{APP, Open, PATIENCE, TEST_HELLO_WITHIN, connect, host, open, scratch, with_loop};

/// How long a raw client waits for a read. A host that never answers or never closes fails the
/// test after this instead of hanging it. It is [`PATIENCE`], so a busy machine can't make the
/// client give up on an answer or a close that a passing run would get (#712, #726).
const READ_TIMEOUT: Duration = PATIENCE;

/// A connection with no hello said, which times out its reads.
fn raw(discovery: &Discovery) -> UnixStream {
    let stream = UnixStream::connect(&discovery.address).unwrap();
    stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    stream
}

/// Writes `line` and reads one answer, or `None` if the host closed the connection.
fn exchange(stream: &mut UnixStream, line: &str) -> Option<Answer> {
    stream.write_all(line.as_bytes()).unwrap();
    read_answer(stream)
}

fn read_answer(stream: &UnixStream) -> Option<Answer> {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    (!line.is_empty()).then(|| Answer::from_line(&line).unwrap())
}

/// Waits for the host to close `stream` and says whether it did: the read gives the end of the
/// stream. More bytes, an error, or [`READ_TIMEOUT`] passing all mean it didn't.
fn closed(stream: &mut UnixStream) -> bool {
    loop {
        match stream.read(&mut [0; 1]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            read => return matches!(read, Ok(0)),
        }
    }
}

fn hello_line(token: &str, protocol: u32) -> String {
    achart_dev_channel::Hello {
        id: 7,
        token: token.to_owned(),
        protocol,
        client: "test".to_owned(),
    }
    .to_line()
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o777
}

#[test]
fn the_folder_the_socket_and_channel_json_are_the_users_alone() {
    let scratch = scratch("modes");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    for (path, expected) in [
        (folder.clone(), 0o700),
        (folder.join("channel.sock"), 0o600),
        (folder.join("channel.json"), 0o600),
        (folder.join("channel.lock"), 0o600),
        (folder.join(OUT_FOLDER), 0o700),
    ] {
        assert_eq!(mode(&path), expected, "mode of {}", path.display());
    }
    assert!(
        !folder.join(DISCOVERY_TEMP).exists(),
        "the temporary file was renamed"
    );
}

#[test]
fn a_hello_with_another_protocol_names_the_hosts() {
    let scratch = scratch("protocol");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();

    let mut stream = raw(&discovery);
    let answer = exchange(&mut stream, &hello_line(&discovery.token, PROTOCOL + 1)).unwrap();
    let error = answer.result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadRequest, "{error}");
    assert!(
        error.message.contains(&format!("protocol {PROTOCOL}")),
        "names the host's protocol: {error}"
    );
    assert!(closed(&mut stream), "the connection closes");
}

#[test]
fn the_first_message_must_be_a_hello() {
    let scratch = scratch("not-hello");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();

    let mut stream = raw(&discovery);
    let answer = exchange(&mut stream, "{\"id\":3,\"op\":\"app.info\"}\n").unwrap();
    assert_eq!(answer.id, 0, "the answer to a line that isn't a hello");
    assert_eq!(
        answer.result.unwrap_err().kind,
        ErrorKind::BadRequest,
        "not a hello"
    );
    assert!(closed(&mut stream), "the connection closes");
}

#[test]
fn after_the_hello_a_bad_line_or_a_second_hello_is_a_bad_request() {
    let scratch = scratch("bad-line");
    let folder = scratch.join("dev");
    let (mut host, rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();

    let answers = with_loop(&mut host, &rings, move || {
        let mut stream = raw(&discovery);
        let hello = exchange(&mut stream, &hello_line(&discovery.token, PROTOCOL)).unwrap();
        assert!(hello.result.is_ok(), "the hello is accepted");
        [
            exchange(&mut stream, "not json\n"),
            exchange(&mut stream, &hello_line(&discovery.token, PROTOCOL)),
            exchange(&mut stream, "{\"id\":9,\"op\":\"nope\"}\n"),
        ]
    });
    let [not_json, second_hello, unknown] = answers.map(Option::unwrap);
    assert_eq!(not_json.id, 0, "a line that isn't JSON has no id");
    assert_eq!(
        not_json.result.unwrap_err().kind,
        ErrorKind::BadRequest,
        "a line that isn't JSON"
    );
    assert_eq!(second_hello.id, 7, "a second hello's id");
    assert_eq!(
        second_hello.result.unwrap_err().kind,
        ErrorKind::BadRequest,
        "a second hello"
    );
    assert_eq!(unknown.id, 9, "the connection still answers after both");
    assert_eq!(
        unknown.result.unwrap_err().kind,
        ErrorKind::UnknownOp,
        "the request after them reaches the loop"
    );
}

#[test]
fn a_connection_without_a_hello_in_time_is_closed() {
    let scratch = scratch("late");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, Duration::from_millis(100));
    let discovery = Discovery::read(&folder).unwrap();

    let mut silent = raw(&discovery);
    assert!(
        closed(&mut silent),
        "closed before the read timed out, at {READ_TIMEOUT:?}"
    );
}

#[test]
fn opening_replaces_what_a_crash_left_and_empties_out() {
    let scratch = scratch("crash");
    let folder = scratch.join("dev");
    let elsewhere = scratch.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep.png"), "kept").unwrap();
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["channel.sock", DISCOVERY_FILE, DISCOVERY_TEMP] {
        fs::write(folder.join(name), "stale").unwrap();
    }
    symlink(&elsewhere, folder.join(OUT_FOLDER)).unwrap();
    let (mut host, _rings) = host(&scratch);
    let channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    assert!(
        Discovery::read(&folder).is_ok(),
        "channel.json is the new one"
    );
    assert!(
        fs::symlink_metadata(folder.join(OUT_FOLDER))
            .unwrap()
            .is_dir(),
        "out is a folder of its own"
    );
    assert!(
        elsewhere.join("keep.png").exists(),
        "the folder the link pointed to is untouched"
    );
    channel.close();

    fs::write(folder.join(OUT_FOLDER).join("render.png"), "old").unwrap();
    let channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    assert_eq!(
        fs::read_dir(folder.join(OUT_FOLDER)).unwrap().count(),
        0,
        "out is emptied on open"
    );
    channel.close();

    fs::remove_dir(folder.join(OUT_FOLDER)).unwrap();
    fs::write(folder.join(OUT_FOLDER), "a file").unwrap();
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    assert!(
        fs::symlink_metadata(folder.join(OUT_FOLDER))
            .unwrap()
            .is_dir(),
        "a file named out is replaced by the folder"
    );
}

#[test]
fn a_leftover_that_cant_be_removed_fails_the_open() {
    let scratch = scratch("leftover");
    let folder = scratch.join("dev");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(folder.join(DISCOVERY_TEMP)).unwrap();
    let (mut host, _rings) = host(&scratch);
    let opened = host
        .open_dev_channel(&folder, None, APP)
        .map(|channel| Open(Some(channel)));
    assert!(
        matches!(opened, Err(DevChannelError::Io(_))),
        "a folder where the temporary file goes: {:?}",
        opened.as_ref().err()
    );
}

#[test]
fn a_missing_socket_folder_is_refused_and_not_made() {
    let scratch = scratch("no-sockets");
    let (mut host, _rings) = host(&scratch);
    let folder = scratch.join("d".repeat(120));
    let missing = PathBuf::from(format!("/tmp/adc-{}-missing", std::process::id()));
    drop(fs::remove_dir_all(&missing));
    let opened = host
        .open_dev_channel(&folder, Some(&missing), APP)
        .map(|channel| Open(Some(channel)));
    assert!(
        matches!(opened, Err(DevChannelError::Io(_))),
        "the socket folder must exist: {:?}",
        opened.as_ref().err()
    );
    assert!(!missing.exists(), "the host doesn't make a socket folder");
}

#[test]
fn closing_ends_a_connection_that_sends_nothing() {
    let scratch = scratch("idle");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();
    let mut idle = raw(&discovery);
    let hello = exchange(&mut idle, &hello_line(&discovery.token, PROTOCOL)).unwrap();
    assert!(hello.result.is_ok(), "the hello is accepted");
    channel.close();
    assert!(closed(&mut idle), "closing shut the idle connection down");
}

#[test]
fn a_folder_that_others_may_open_or_isnt_a_folder_is_refused() {
    let scratch = scratch("checks");
    let (mut host, _rings) = host(&scratch);
    let shared = scratch.join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o750)).unwrap();
    let file = scratch.join("file");
    fs::write(&file, "").unwrap();
    let real = scratch.join("real");
    fs::create_dir(&real).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    let link = scratch.join("link");
    symlink(&real, &link).unwrap();

    let mut refused = |folder: &Path| host.open_dev_channel(folder, None, APP).unwrap_err();
    assert!(
        matches!(refused(&shared), DevChannelError::OpenToOthers(_)),
        "a folder with mode 0750"
    );
    assert_eq!(mode(&shared), 0o750, "the host leaves its mode alone");
    assert!(
        matches!(refused(&file), DevChannelError::NotAFolder(_)),
        "a file"
    );
    assert!(
        matches!(refused(&link), DevChannelError::Symlink(_)),
        "a symbolic link to a good folder"
    );
    assert!(
        !real.join(LOCK_FILE).exists(),
        "nothing is written through the link"
    );
}

#[test]
fn a_long_folder_puts_the_socket_in_the_socket_folder() {
    let scratch = scratch("long");
    let (mut host, rings) = host(&scratch);
    let folder = scratch.join("d".repeat(120));
    let too_long = host.open_dev_channel(&folder, None, APP);
    assert!(
        matches!(too_long, Err(DevChannelError::PathTooLong)),
        "no socket folder: {too_long:?}"
    );
    let long_socket_folder = host.open_dev_channel(&folder, Some(&folder), APP);
    assert!(
        matches!(long_socket_folder, Err(DevChannelError::PathTooLong)),
        "a socket folder as long: {long_socket_folder:?}"
    );

    // The temporary folder's path is too long for a socket on macOS, so this one is in `/tmp`.
    let sockets = PathBuf::from(format!("/tmp/adc-{}", std::process::id()));
    drop(fs::remove_dir_all(&sockets));
    fs::create_dir(&sockets).unwrap();
    fs::set_permissions(&sockets, fs::Permissions::from_mode(0o700)).unwrap();
    let channel = Open(Some(
        host.open_dev_channel_with(&Options {
            folder: &folder,
            socket_folder: Some(&sockets),
            app: APP,
            hello_within: TEST_HELLO_WITHIN,
        })
        .unwrap(),
    ));
    let discovery = Discovery::read(&folder).unwrap();
    let socket = PathBuf::from(&discovery.address);
    assert_eq!(
        socket.parent(),
        Some(sockets.as_path()),
        "in the socket folder"
    );
    let name = socket.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("achart-dev-")
            && Path::new(name).extension() == Some("sock".as_ref())
            && name.len() == "achart-dev-".len() + 32 + ".sock".len(),
        "a random name: {name}"
    );
    assert_eq!(mode(&socket), 0o600, "the socket's mode");
    open_and_close_neighbor(&scratch, &sockets, &socket);
    let answer = with_loop(&mut host, &rings, move || {
        connect(&discovery)
            .unwrap()
            .request("app.info", None)
            .unwrap()
    });
    assert!(answer.is_ok(), "the first socket still accepts requests");
    channel.close();
    assert!(!socket.exists(), "the socket is removed on close");

    fs::set_permissions(&sockets, fs::Permissions::from_mode(0o755)).unwrap();
    let shared = host.open_dev_channel(&folder, Some(&sockets), APP);
    assert!(
        matches!(shared, Err(DevChannelError::OpenToOthers(_))),
        "the socket folder gets the same checks: {shared:?}"
    );
}

#[test]
fn a_refused_hello_closes_the_connection() {
    let scratch = scratch("refused");
    let folder = scratch.join("dev");
    let (mut host, _rings) = host(&scratch);
    let _channel = open(&mut host, &folder, TEST_HELLO_WITHIN);
    let discovery = Discovery::read(&folder).unwrap();

    let mut stream = raw(&discovery);
    let answer = exchange(&mut stream, &hello_line(&"0".repeat(64), PROTOCOL)).unwrap();
    assert_eq!(answer.id, 7, "the answer repeats the hello's id");
    assert_eq!(
        answer.result.unwrap_err().kind,
        ErrorKind::Refused,
        "a wrong token"
    );
    assert!(closed(&mut stream), "the connection closes after a refusal");
}

fn open_and_close_neighbor(scratch: &Path, sockets: &Path, socket: &Path) {
    let second_folder = scratch.join("e".repeat(120));
    let (mut second, _rings) = host(scratch);
    let other = Open(Some(
        second
            .open_dev_channel(&second_folder, Some(sockets), APP)
            .unwrap(),
    ));
    let other_socket = PathBuf::from(Discovery::read(&second_folder).unwrap().address);
    assert_ne!(socket, other_socket.as_path());
    assert!(socket.exists() && other_socket.exists());
    other.close();
    assert!(!other_socket.exists());
}
