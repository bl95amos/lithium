use std::io;
use std::path::{Path, PathBuf};

/// The interface checks the same place the daemon writes, including a service that is currently off.
pub struct LoginService {
    pub name: String,
    pub home: PathBuf,
    pub file: PathBuf,
}

impl LoginService {
    pub fn of_this_user() -> Result<Self, String> {
        let name = match std::env::var("LITHIUM_SERVICE") {
            Ok(name) if !name.is_empty() => name,
            Err(std::env::VarError::NotUnicode(_)) => return Err("LITHIUM_SERVICE is not UTF-8".to_owned()),
            _ => "lithiumd".to_owned(),
        };
        if !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)) {
            return Err(format!(
                "LITHIUM_SERVICE holds {name:?}, where a name of letters, digits, '.', '-', and '_' is due"
            ));
        }
        let user_home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::env::var_os(user_home).filter(|home| !home.is_empty()).map(PathBuf::from);
        let home = home.ok_or(format!("{user_home} is not set, so the user's own folders are not known"))?;
        let file = if cfg!(windows) {
            home.join(r"AppData\Local\Lithium").join(format!("{name}.xml"))
        } else if cfg!(target_os = "macos") {
            home.join("Library/LaunchAgents").join(format!("{name}.plist"))
        } else {
            let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|config| config.is_absolute());
            config.unwrap_or_else(|| home.join(".config")).join("systemd/user").join(format!("{name}.service"))
        };
        Ok(Self { name, home, file })
    }
}

/// macOS allows 104 bytes with the terminating zero, and Linux 108.
pub const LONGEST_SOCKET_PATH: usize = 104 - 1;

/// Falls back to `/tmp` where the temporary directory leaves no room for a socket path up to `room` bytes longer,
/// whatever `TMPDIR` is. Links are resolved, and nothing is made at the path.
pub fn temporary_path_for_sockets(name: &str, room: usize) -> io::Result<PathBuf> {
    first_with_room([std::env::temp_dir(), PathBuf::from("/tmp")], name, room)
}

fn first_with_room(places: [PathBuf; 2], name: &str, room: usize) -> io::Result<PathBuf> {
    let fits = |path: &Path| path.as_os_str().len() + room <= LONGEST_SOCKET_PATH;
    for place in places {
        let path = canonical(place)?.join(name);
        if fits(&path) {
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "in no place does {name} leave room for a socket {room} bytes inside it, in at most {LONGEST_SOCKET_PATH} bytes"
        ),
    ))
}

/// The daemon and every local client must agree on this path and on [`LocalUser::check_peer`], which is why they live
/// with the protocol. The `<uid>` is there because other accounts may share the temporary directory. Where that path
/// is too long to bind, the socket is in the home, which no other account can write to; a shorter place in a shared
/// `/tmp` is one another account could take first.
#[cfg(windows)]
pub fn local_socket_path() -> PathBuf {
    match std::env::var_os("LITHIUM_SOCKET").filter(|value| !value.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(format!(r"\\.\pipe\lithium-{}", LocalUser::current().0)),
    }
}

#[cfg(unix)]
pub fn local_socket_path() -> PathBuf {
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(path) = variable("LITHIUM_SOCKET") {
        return PathBuf::from(path);
    }
    let usual = match variable("XDG_RUNTIME_DIR") {
        Some(runtime) => PathBuf::from(runtime).join("lithium"),
        None => std::env::temp_dir().join(format!("lithium-{}", LocalUser::current().0)),
    }
    .join("lithiumd.sock");
    let in_home = || Home::of_this_user().ok().map(|home| home.path().join("lithiumd.sock"));
    if can_be_bound(&usual) { usual } else { in_home().filter(|path| can_be_bound(path)).unwrap_or(usual) }
}

/// Unlike [`LONGEST_SOCKET_PATH`], this is the limit of the system the program runs on.
#[cfg(unix)]
fn can_be_bound(path: &Path) -> bool {
    let with_zero = std::mem::size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path);
    path.as_os_str().len() < with_zero
}

/// The daemon and the interface must agree on it as on the socket, which is why it lives with the protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home(PathBuf);

impl Home {
    pub fn of_this_user() -> io::Result<Self> {
        let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        let user_home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = variable("LITHIUM_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(variable(user_home)?).join(".lithium")))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("neither LITHIUM_HOME nor {user_home} is set"))
            })?;
        Ok(Self(std::path::absolute(home)?))
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn userdata(&self) -> PathBuf {
        self.0.join("userdata")
    }

    pub fn worktrees(&self) -> PathBuf {
        self.0.join("worktrees")
    }

    pub fn scratch(&self) -> PathBuf {
        self.0.join("scratch")
    }
}

/// Left in the state directory by `lithium update`, holding the installed version, before it asks the daemon to
/// restart. The daemon removes it as it starts, unless it names a version newer than its own.
pub const RESTART_PENDING: &str = "restart-pending";

/// `LITHIUM_STATE_DIR` is no longer read. A run that sets it to stay off the user's own state would otherwise land on
/// the user's own home.
pub fn refuse_unread_settings() -> Result<(), String> {
    match std::env::var_os("LITHIUM_STATE_DIR").filter(|value| !value.is_empty()) {
        None => Ok(()),
        Some(_) => Err("LITHIUM_STATE_DIR is set, and is no longer read. Lithium keeps everything in its home, with \
                        its state in userdata there: unset it, and set LITHIUM_HOME to keep the home elsewhere."
            .to_owned()),
    }
}

/// The path as the shell found it, links and all, while it still leads to this program. Once an upgrade moves a link in
/// it, as mise does for a version, this program's own path is returned instead.
pub fn started_as() -> io::Result<PathBuf> {
    let this = std::env::current_exe()?.canonicalize()?;
    let given = std::env::args_os().next().map(PathBuf::from).and_then(|given| {
        if given.parent().is_some_and(|folder| !folder.as_os_str().is_empty()) {
            std::path::absolute(given).ok()
        } else {
            let name = given.to_str()?;
            std::env::split_paths(&std::env::var_os("PATH")?).find_map(|folder| program_in(&folder, name))
        }
    });
    Ok(given.filter(|given| given.canonicalize().is_ok_and(|given| given == this)).unwrap_or(this))
}

#[cfg(unix)]
type UserId = u32;
#[cfg(windows)]
type UserId = String;

/// On Windows, the user's SID, as `S-1-5-21-…`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(unix, derive(Copy))]
pub struct LocalUser(pub UserId);

impl LocalUser {
    #[cfg(unix)]
    pub fn current() -> Self {
        // SAFETY: geteuid takes no arguments, touches no memory, and cannot fail.
        Self(unsafe { libc::geteuid() })
    }

    #[cfg(windows)]
    pub fn current() -> Self {
        Self(sid::of_this_process().expect("a process can read its own token"))
    }

    /// Whoever made the pipe, which for a client is whoever serves it.
    #[cfg(windows)]
    pub fn owning(pipe: &impl std::os::windows::io::AsRawHandle) -> io::Result<UserId> {
        sid::owner_of(pipe.as_raw_handle())
    }

    /// Each side checks its own connection before sending or reading anything: a socket's path proves nothing about who
    /// answers at it.
    pub fn check_peer(self, peer: UserId) -> io::Result<()> {
        if peer == self.0 {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("the other end belongs to user {peer}, and only user {} is trusted", self.0),
        ))
    }
}

/// The path with every link resolved. Windows resolves it to one that begins `\\?\`, which Git takes for no path, so
/// one on a drive is named as a drive's paths are written.
pub fn canonical(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    if let Some(plain) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"))
        && plain.as_bytes().get(1) == Some(&b':')
    {
        return Ok(PathBuf::from(plain));
    }
    Ok(path)
}

/// A folder only this user may enter. On Windows, one in the user's own profile already is.
pub fn private_folder() -> std::fs::DirBuilder {
    #[cfg_attr(windows, expect(unused_mut, reason = "only Unix sets a mode"))]
    let mut folder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder
}

/// A file only this user may read. On Windows, one in the user's own profile already is.
pub fn private_file() -> std::fs::OpenOptions {
    #[cfg_attr(windows, expect(unused_mut, reason = "only Unix sets a mode"))]
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Refuses a link at the path itself. Windows has no such refusal, and lets only those allowed to make links.
pub fn unfollowed(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(options, libc::O_NOFOLLOW);
    options
}

/// Opens a pipe at the path without waiting for a writer. Windows has no pipes at paths.
pub fn unwaited(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(options, libc::O_NONBLOCK);
    options
}

/// The program `name` names in `folder`, as the system runs one from `PATH`.
#[cfg(unix)]
pub fn program_in(folder: &Path, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join(name);
    std::fs::metadata(&path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0).then_some(path)
}

/// Windows runs a program by its name with each extension in `PATHEXT`, as `claude.cmd`.
#[cfg(windows)]
pub fn program_in(folder: &Path, name: &str) -> Option<PathBuf> {
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    extensions
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(|extension| folder.join(format!("{name}{extension}")))
        .find(|path| path.is_file())
}

/// The daemon can change the channel while an interface saves its panes. Lock the directory
/// across read and rename, since a lock on the replaced file stays with the old inode.
pub fn edit_interface<T>(state: &Path, change: impl FnOnce(&mut T)) -> io::Result<()>
where
    T: Default + serde::de::DeserializeOwned + serde::Serialize,
{
    use std::io::Write;

    private_folder().recursive(true).create(state)?;
    #[cfg(unix)]
    let guard = std::fs::File::open(state)?;
    #[cfg(windows)]
    let guard = private_file().create(true).truncate(false).write(true).open(state.join("interface.lock"))?;
    guard.lock()?;
    let path = state.join("interface.json");
    let mut settings = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => T::default(),
        Err(error) => return Err(error),
    };
    change(&mut settings);
    let incoming = state.join(format!(".incoming-interface-{}", std::process::id()));
    let mut file = private_file().create(true).truncate(true).write(true).open(&incoming)?;
    let mut text = serde_json::to_vec_pretty(&settings)?;
    text.push(b'\n');
    file.write_all(&text)?;
    std::fs::rename(incoming, path)
}

#[cfg(windows)]
mod sid {
    use std::io;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    pub(super) fn of_this_process() -> io::Result<String> {
        let mut token: HANDLE = null_mut();
        // SAFETY: the current process's pseudo-handle needs no closing, and the token is written only on success.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut length = 0;
        // SAFETY: given no buffer, it writes only the length it needs.
        unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut length) };
        let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
        // SAFETY: the buffer holds `length` bytes, aligned for a TOKEN_USER.
        let read = unsafe { GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), length, &mut length) };
        let read = if read == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
        // SAFETY: the token was opened above and is closed once.
        unsafe { CloseHandle(token) };
        read?;
        // SAFETY: the buffer begins with the TOKEN_USER just read, whose SID points into the buffer.
        text(unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid })
    }

    pub(super) fn owner_of(handle: HANDLE) -> io::Result<String> {
        let (mut owner, mut descriptor) = (null_mut(), null_mut());
        let (group, dacl, sacl) = (null_mut(), null_mut(), null_mut());
        // SAFETY: the owner points into the descriptor, which is freed once the owner is read.
        let failed = unsafe {
            GetSecurityInfo(
                handle,
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                group,
                dacl,
                sacl,
                &mut descriptor,
            )
        };
        if failed != 0 {
            return Err(io::Error::from_raw_os_error(failed as i32));
        }
        let owner = text(owner);
        // SAFETY: the descriptor came from GetSecurityInfo and is freed once.
        unsafe { LocalFree(descriptor) };
        owner
    }

    fn text(sid: PSID) -> io::Result<String> {
        let mut wide = null_mut();
        // SAFETY: the string is written only on success.
        if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the string ends at its first zero, and is freed once read.
        let text = unsafe {
            let length = (0..).take_while(|&at| *wide.add(at) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(wide, length))
        };
        // SAFETY: the string came from ConvertSidToStringSidW and is freed once.
        unsafe { LocalFree(wide.cast()) };
        Ok(text)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Own(PathBuf);

    impl Drop for Own {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_path_for_sockets_is_in_the_first_place_that_leaves_room_for_them() {
        let own = Own(Path::new("/tmp").join(format!("lithium-protocol-test-{}", std::process::id())));
        let long = own.0.join("a-directory-only-a-short-socket-fits-in");
        std::fs::create_dir_all(&long).unwrap();
        std::os::unix::fs::symlink(&long, own.0.join("link")).unwrap();
        let places = || [own.0.join("link"), PathBuf::from("/")];
        let in_long = std::fs::canonicalize(&long).unwrap().join("sockets");
        let room = LONGEST_SOCKET_PATH - in_long.as_os_str().len();

        assert_eq!(first_with_room(places(), "sockets", room).unwrap(), in_long);
        assert_eq!(first_with_room(places(), "sockets", room + 1).unwrap(), Path::new("/sockets"));
        let none = first_with_room(places(), "sockets", LONGEST_SOCKET_PATH - "/sockets".len() + 1).unwrap_err();
        assert_eq!(none.kind(), io::ErrorKind::InvalidInput);
    }
}
