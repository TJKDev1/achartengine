//! The channel's pipe and checks on Windows: a named pipe whose access list names only the user,
//! closed to other computers, and each client's user from its process's token.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{
    ERROR_PIPE_CONNECTED, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetLengthSid,
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::IO::CancelIoEx;
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::{Create, DevChannelError, random_hex};

pub(super) type Stream = File;

/// A user's security identifier, as its bytes.
pub(super) type User = Vec<u8>;

/// The pipe's name, `\\.\pipe\achart-dev-` and 32 random hex digits.
pub(super) struct Address(String);

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The users besides the user who may have access to the dev folder: `SYSTEM` and
/// `Administrators`, which play root's part (ADR 0074).
const ALSO_ALLOWED: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];

/// `ACCESS_ALLOWED_ACE_TYPE` and `ACCESS_DENIED_ACE_TYPE`, from `SystemServices`, which the crate
/// doesn't otherwise need.
const ALLOWED_ACE: u8 = 0;
const DENIED_ACE: u8 = 1;

/// The user this process runs as.
pub(super) fn current_user() -> io::Result<User> {
    process_user(std::process::id())
}

/// Checks `folder` is a folder, not a symbolic link, that the user owns and whose access list
/// gives no one but the user, `SYSTEM` and `Administrators` access, making it with an access
/// list naming only the user if it's missing and `create` allows.
pub(super) fn prepare_folder(folder: &Path, create: Create) -> Result<(), DevChannelError> {
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound && create == Create::Yes => {
            return Ok(create_private_folder(folder)?);
        }
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        return Err(DevChannelError::Symlink(folder.to_owned()));
    }
    if !metadata.is_dir() {
        return Err(DevChannelError::NotAFolder(folder.to_owned()));
    }
    let user = sid_text(&current_user()?);
    let access = FolderAccess::read(folder)?;
    if access.owner != user {
        return Err(DevChannelError::NotOwned(folder.to_owned()));
    }
    let others = access
        .allowed
        .iter()
        .flatten()
        .any(|sid| *sid != user && !ALSO_ALLOWED.contains(&sid.as_str()));
    // An access list holding an entry this check can't read is refused too, and so is no list
    // at all, which lets everyone in.
    let unreadable_entry = access.allowed.iter().any(Option::is_none);
    if others || unreadable_entry || !access.has_list {
        return Err(DevChannelError::OpenToOthers(folder.to_owned()));
    }
    Ok(())
}

/// Makes `folder` with an access list naming only the user, as its owner.
#[expect(
    unsafe_code,
    reason = "a Win32 call; ADR 0074 makes the dev folder with the user's access alone"
)]
pub(super) fn create_private_folder(folder: &Path) -> io::Result<()> {
    let user = sid_text(&current_user()?);
    let descriptor = Descriptor::from_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user})"))?;
    let attributes = descriptor.attributes();
    let path = wide(folder.as_os_str());
    // SAFETY: `path` is a nul-ended UTF-16 string and `attributes` points at a live
    // descriptor; both outlive the call.
    let ok = unsafe { CreateDirectoryW(path.as_ptr(), &raw const attributes) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Options for files in the dev folder, which inherit its access list.
pub(super) fn private_options() -> OpenOptions {
    OpenOptions::new()
}

/// Makes a new file at `path` with an access list naming only the user, since a rename keeps a
/// file's own list rather than the folder's.
#[expect(
    unsafe_code,
    reason = "a Win32 call and taking ownership of the handle it returns (ADR 0074)"
)]
pub(super) fn create_private_file(path: &Path) -> io::Result<File> {
    let descriptor = Descriptor::only_user()?;
    let attributes = descriptor.attributes();
    let path = wide(path.as_os_str());
    // SAFETY: `path` is a nul-ended UTF-16 string and `attributes` points at a live
    // descriptor; both outlive the call, which returns a new handle or an invalid one.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_WRITE,
            0,
            &raw const attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `handle` is a valid file handle that nothing else owns or closes.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Makes the pipe's first instance under a new random name. `FILE_FLAG_FIRST_PIPE_INSTANCE`
/// makes this fail if another process made a pipe of that name first. The socket folder is a
/// Unix matter.
pub(super) fn bind(
    _folder: &Path,
    _socket_folder: Option<&Path>,
) -> Result<(Listener, Address), DevChannelError> {
    let address = Address(format!(r"\\.\pipe\achart-dev-{}", random_hex(16)?));
    let first = create_instance(&address, FILE_FLAG_FIRST_PIPE_INSTANCE)?;
    let name = address.0.clone();
    Ok((
        Listener {
            name,
            next: Some(first),
        },
        address,
    ))
}

/// The pipe the listener serves, and the instance the next client connects to.
pub(super) struct Listener {
    name: String,
    next: Option<OwnedHandle>,
}

impl Listener {
    /// Waits for the next client on a free instance of the pipe.
    #[expect(
        unsafe_code,
        reason = "a Win32 call that waits for a client on the pipe (ADR 0074)"
    )]
    pub(super) fn accept(&mut self) -> io::Result<Stream> {
        let instance = match self.next.take() {
            Some(instance) => instance,
            None => create_instance(&Address(self.name.clone()), 0)?,
        };
        // SAFETY: `instance` is a live pipe handle opened without overlapped I/O, so a null
        // OVERLAPPED makes the call block until a client connects.
        let ok = unsafe { ConnectNamedPipe(instance.as_raw_handle(), std::ptr::null_mut()) };
        // A client that connected between the pipe's creation and the call is connected too.
        if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_PIPE_CONNECTED.cast_signed()) {
                return Err(error);
            }
        }
        // The next client finds an instance waiting before this one's hello is answered. Only
        // one waits at a time, so a client never connects to one the listener isn't waiting
        // on; if this fails, the next accept tries again.
        self.next = create_instance(&Address(self.name.clone()), 0).ok();
        Ok(File::from(instance))
    }
}

/// Opens the pipe and lets go, which wakes a listener blocked in [`Listener::accept`].
pub(super) fn wake(address: &Address) -> io::Result<()> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&address.0)
        .map(drop)
}

/// The user the client at the other end of `stream` runs as, from its process's token.
pub(super) fn peer_user(stream: &Stream) -> io::Result<User> {
    process_user(client_process_id(stream.as_raw_handle())?)
}

/// Ends a read another thread is blocked in on the pipe. It only cancels: on a handle without
/// overlapped I/O, `DisconnectNamedPipe` would wait behind that read. The connection's thread
/// then disconnects with [`shut_down`].
#[expect(
    unsafe_code,
    reason = "a Win32 call that ends the blocked read of a connection's thread (ADR 0074)"
)]
pub(super) fn interrupt(stream: &Stream) {
    // SAFETY: the handle is the live pipe handle `stream` owns. The call fails if no read is
    // pending, and then there is nothing to end.
    unsafe {
        CancelIoEx(stream.as_raw_handle(), std::ptr::null());
    }
}

/// Disconnects the client, which then sees the pipe close. Called where no read on the pipe is
/// pending: by the connection's own thread, or before it starts.
#[expect(
    unsafe_code,
    reason = "a Win32 call that closes a connection's pipe for its client (ADR 0074)"
)]
pub(super) fn shut_down(stream: &Stream) {
    // SAFETY: the handle is the live pipe handle `stream` owns. The call fails if the client
    // went already, and then there is nothing to close.
    unsafe {
        DisconnectNamedPipe(stream.as_raw_handle());
    }
}

/// A pipe has no name in the file system to remove.
pub(super) fn remove(_address: &Address) {}

/// Makes an instance of the pipe for one client: bytes both ways, blocking, closed to clients on
/// other computers, with an access list naming only the user.
#[expect(
    unsafe_code,
    reason = "a Win32 call and taking ownership of the handle it returns (ADR 0074)"
)]
fn create_instance(address: &Address, first: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<OwnedHandle> {
    let descriptor = Descriptor::only_user()?;
    let name = wide(OsStr::new(&address.0));
    let attributes = descriptor.attributes();
    // SAFETY: `name` is a nul-ended UTF-16 string and `attributes` points at a live descriptor;
    // both outlive the call, which returns a new handle or an invalid one.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | first,
            PIPE_MODE,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER,
            PIPE_BUFFER,
            0,
            &raw const attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `handle` is a valid pipe handle that nothing else owns or closes.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

const PIPE_MODE: windows_sys::Win32::System::Pipes::NAMED_PIPE_MODE =
    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;

/// The pipe's buffer each way, a hint to the system: 64 KiB.
const PIPE_BUFFER: u32 = 64 * 1024;

/// A security descriptor made from SDDL text, freed when dropped.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    /// An access list naming only the user, with full access.
    fn only_user() -> io::Result<Self> {
        let user = sid_text(&current_user()?);
        Self::from_sddl(&format!("D:P(A;;GA;;;{user})"))
    }

    #[expect(
        unsafe_code,
        reason = "a Win32 call that allocates the descriptor this type frees (ADR 0074)"
    )]
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let text = wide(OsStr::new(sddl));
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `text` is a nul-ended UTF-16 string and `descriptor` a live local that
        // receives a pointer the system allocated, which `Drop` frees.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    /// Attributes that give a new object this descriptor. They point into `self`, so they must
    /// not outlive it.
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Descriptor {
    #[expect(
        unsafe_code,
        reason = "frees the descriptor ConvertStringSecurityDescriptorToSecurityDescriptorW allocated"
    )]
    fn drop(&mut self) {
        // SAFETY: the pointer came from LocalAlloc inside the conversion and is freed once.
        unsafe {
            LocalFree(self.0);
        }
    }
}

/// A folder's owner and the users its access list allows, each as SDDL text such as
/// `S-1-5-18`, or `None` for an entry of a kind this check doesn't read.
struct FolderAccess {
    owner: String,
    allowed: Vec<Option<String>>,
    /// Whether the folder has an access list at all; without one everyone has access.
    has_list: bool,
}

impl FolderAccess {
    #[expect(
        unsafe_code,
        reason = "Win32 calls and reading the access list they return; ADR 0074 checks the dev folder's"
    )]
    fn read(folder: &Path) -> io::Result<Self> {
        let path = wide(folder.as_os_str());
        let mut owner: PSID = std::ptr::null_mut();
        let mut list: *mut ACL = std::ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `path` is a nul-ended UTF-16 string, and the out-pointers are live locals.
        // `owner` and `list` point into `descriptor`, which the system allocated and which is
        // freed at the end of this function.
        let status = unsafe {
            GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &raw mut owner,
                std::ptr::null_mut(),
                &raw mut list,
                std::ptr::null_mut(),
                &raw mut descriptor,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status.cast_signed()));
        }
        let descriptor = Descriptor(descriptor);
        // SAFETY: `owner` points at a valid identifier inside `descriptor`, still live.
        let owner = sid_text(&unsafe { sid_bytes(owner) });
        let has_list = !list.is_null();
        let allowed = if has_list {
            // SAFETY: `list` points at a valid access list inside `descriptor`, still live.
            unsafe { allowed_users(list) }
        } else {
            Vec::new()
        };
        drop(descriptor);
        Ok(Self {
            owner,
            allowed,
            has_list,
        })
    }
}

/// The users each allowing entry of `list` names; denying entries are skipped.
///
/// # Safety
///
/// `list` must point at a valid access list that stays live during the call.
#[expect(
    unsafe_code,
    reason = "reads an access list's entries through Win32 (ADR 0074)"
)]
unsafe fn allowed_users(list: *mut ACL) -> Vec<Option<String>> {
    // SAFETY: the caller promises `list` is a valid access list.
    let count = unsafe { (*list).AceCount };
    let mut allowed = Vec::new();
    for index in 0..u32::from(count) {
        let mut entry: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `index` is below the list's entry count, and `entry` is a live local that
        // receives a pointer into the list.
        if unsafe { GetAce(list, index, &raw mut entry) } == 0 {
            allowed.push(None);
            continue;
        }
        // SAFETY: GetAce gave a pointer to an entry, which starts with its header.
        let kind = unsafe { (*entry.cast::<ACE_HEADER>()).AceType };
        match kind {
            DENIED_ACE => {}
            ALLOWED_ACE => {
                // SAFETY: an allowing entry is an ACCESS_ALLOWED_ACE, whose identifier starts
                // at `SidStart` and lies inside the list.
                let sid = unsafe { (&raw mut (*entry.cast::<ACCESS_ALLOWED_ACE>()).SidStart) };
                // SAFETY: as above, `sid` points at a valid identifier.
                allowed.push(Some(sid_text(&unsafe { sid_bytes(sid.cast()) })));
            }
            _ => allowed.push(None),
        }
    }
    allowed
}

/// The bytes of the identifier at `sid`.
///
/// # Safety
///
/// `sid` must point at a valid security identifier that stays live during the call.
#[expect(
    unsafe_code,
    reason = "reads an identifier the system wrote (ADR 0074)"
)]
unsafe fn sid_bytes(sid: PSID) -> Vec<u8> {
    // SAFETY: the caller promises `sid` is a valid identifier.
    let length = unsafe { GetLengthSid(sid) };
    let length = usize::try_from(length).unwrap_or(0);
    // SAFETY: GetLengthSid gives the length of the identifier at `sid`, which is live.
    unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), length) }.to_vec()
}

/// An identifier's SDDL text, such as `S-1-5-21-…-1001`, read from its bytes: a revision, a
/// count of sub-authorities, a 48-bit big-endian authority, then that many 32-bit little-endian
/// sub-authorities. Malformed bytes give text no real user has.
fn sid_text(sid: &[u8]) -> String {
    let (Some(revision), Some(count), Some(authority)) = (sid.first(), sid.get(1), sid.get(2..8))
    else {
        return "S-?".to_owned();
    };
    let authority = authority
        .iter()
        .fold(0_u64, |value, byte| (value << 8) | u64::from(*byte));
    let mut text = format!("S-{revision}-{authority}");
    let subs = sid.get(8..).unwrap_or_default().chunks_exact(4);
    for sub in subs.take(usize::from(*count)) {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(sub);
        text.push('-');
        text.push_str(&u32::from_le_bytes(bytes).to_string());
    }
    text
}

/// `text` as a nul-ended UTF-16 string, as the wide Win32 calls take it.
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The user of the process `pid`, from its token.
fn process_user(pid: u32) -> io::Result<User> {
    let process = open_process(pid)?;
    let token = open_process_token(&process)?;
    token_user(&token)
}

#[expect(
    unsafe_code,
    reason = "a Win32 call; ADR 0074 requires the host to check each client's process"
)]
fn client_process_id(pipe: RawHandle) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: `pipe` is the open pipe handle the caller borrows, and `pid` is a live local.
    let ok = unsafe { GetNamedPipeClientProcessId(pipe, &raw mut pid) };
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
    reason = "a Win32 call and reading the identifier it returns; ADR 0074 compares users"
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
    // SAFETY: GetTokenInformation succeeded, so `buffer` starts with an aligned TOKEN_USER
    // whose identifier lies inside `buffer`, still live.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // SAFETY: `sid` points at the identifier inside `buffer`, still live.
    Ok(unsafe { sid_bytes(sid) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};

    #[test]
    #[expect(
        unsafe_code,
        reason = "read the actual pipe's access list through Win32"
    )]
    fn the_pipe_only_allows_the_local_user() {
        assert_ne!(PIPE_MODE & PIPE_REJECT_REMOTE_CLIENTS, 0);
        let (listener, _address) = bind(Path::new("."), None).unwrap();
        let pipe = listener.next.unwrap();
        let mut list = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the pipe stays open and both outputs point at live locals.
        let status = unsafe {
            GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut list,
                std::ptr::null_mut(),
                &raw mut descriptor,
            )
        };
        assert_eq!(status, 0);
        let _descriptor = Descriptor(descriptor);
        assert!(!list.is_null());
        // SAFETY: the descriptor owns this list and lives through the read.
        let users = unsafe { allowed_users(list) };
        assert_eq!(users, [Some(sid_text(&current_user().unwrap()))]);
    }

    #[test]
    #[expect(
        unsafe_code,
        reason = "make folders with known access lists through Win32"
    )]
    fn only_system_and_administrators_may_share_the_users_folder() {
        let user = sid_text(&current_user().unwrap());
        for (case, extra) in [
            ("admin", "(A;;FA;;;SY)(A;;FA;;;S-1-5-32-544)"),
            ("everyone", "(A;;FR;;;WD)"),
        ] {
            let folder = crate::tests::empty_folder(&format!("dev-{case}"));
            let path = wide(folder.as_os_str());
            let descriptor =
                Descriptor::from_sddl(&format!("O:{user}D:P(A;;FA;;;{user}){extra}")).unwrap();
            let attributes = descriptor.attributes();
            // SAFETY: the terminated path and the descriptor outlive the call.
            let ok = unsafe { CreateDirectoryW(path.as_ptr(), &raw const attributes) };
            assert_ne!(ok, 0, "{case}: {}", io::Error::last_os_error());
            let result = prepare_folder(&folder, Create::Yes);
            fs::remove_dir(&folder).unwrap();
            if case == "admin" {
                result.unwrap();
            } else {
                assert!(
                    matches!(result, Err(DevChannelError::OpenToOthers(_))),
                    "{result:?}"
                );
            }
        }
    }
}
