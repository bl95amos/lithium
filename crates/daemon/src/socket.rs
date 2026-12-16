use lithium_protocol::LocalUser;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
#[cfg(unix)]
use {
    std::fs::DirBuilder,
    std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
    tokio::net::{UnixListener, UnixStream},
};

/// The socket file is removed when this is dropped.
#[cfg(unix)]
pub struct LocalSocket {
    listener: UnixListener,
    path: PathBuf,
}

#[cfg(unix)]
impl LocalSocket {
    /// A socket file left by a daemon that died is replaced; one a running daemon still answers on, or any other kind
    /// of file at `path`, is an `AddrInUse` error. Must be called inside a Tokio runtime.
    pub fn bind(path: &Path) -> io::Result<Self> {
        let directory = path.parent().filter(|directory| !directory.as_os_str().is_empty()).unwrap_or(Path::new("."));
        DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
        let listener = match UnixListener::bind(path) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && is_abandoned_socket(path) => {
                std::fs::remove_file(path)?;
                UnixListener::bind(path)?
            }
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "in use by another daemon, or by a file that is not a socket",
                ));
            }
            result => result?,
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self { listener, path: path.to_owned() })
    }

    /// Whoever is accepted is sent the thread, so a connection from any other account is closed unread, and the wait
    /// goes on.
    pub async fn accept(&self) -> io::Result<UnixStream> {
        self.accept_from(LocalUser::current()).await
    }

    pub(crate) async fn accept_from(&self, user: LocalUser) -> io::Result<UnixStream> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            match stream.peer_cred().and_then(|peer| user.check_peer(peer.uid())) {
                Ok(()) => return Ok(stream),
                Err(error) => eprintln!("lithiumd: refused a client: {error}"),
            }
        }
    }
}

#[cfg(unix)]
impl Drop for LocalSocket {
    fn drop(&mut self) {
        // Already gone is fine, and there is no one to tell of any other failure.
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
fn is_abandoned_socket(path: &Path) -> bool {
    let is_socket = std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket());
    is_socket
        && std::os::unix::net::UnixStream::connect(path)
            .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused)
}

#[cfg(windows)]
pub struct LocalSocket {
    next: tokio::sync::Mutex<NamedPipeServer>,
    path: PathBuf,
}

#[cfg(windows)]
impl LocalSocket {
    /// A pipe another daemon still serves at `path` is an `AddrInUse` error. Must be called inside a Tokio runtime.
    pub fn bind(path: &Path) -> io::Result<Self> {
        let first = pipe(path, true).map_err(|error| match error.kind() {
            io::ErrorKind::PermissionDenied => io::Error::new(io::ErrorKind::AddrInUse, "in use by another daemon"),
            _ => error,
        })?;
        Ok(Self { next: tokio::sync::Mutex::new(first), path: path.to_owned() })
    }

    /// No other account may open the pipe, so whoever connects is accepted.
    pub async fn accept(&self) -> io::Result<NamedPipeServer> {
        let mut next = self.next.lock().await;
        next.connect().await?;
        Ok(std::mem::replace(&mut *next, pipe(&self.path, false)?))
    }
}

/// Owned by this account, which alone may open it, even where the daemon runs elevated.
#[cfg(windows)]
pub(crate) fn pipe(path: &Path, first: bool) -> io::Result<NamedPipeServer> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    let user = LocalUser::current().0;
    let sddl: Vec<u16> = format!("O:{user}D:P(A;;GA;;;{user})").encode_utf16().chain([0]).collect();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the string ends in a zero, and the descriptor is written only on success.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if made == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first).reject_remote_clients(true);
    // SAFETY: the attributes and their descriptor outlive the call, which copies them into the pipe.
    let created = unsafe { options.create_with_security_attributes_raw(path, (&raw mut attributes).cast()) };
    // SAFETY: the descriptor came from the conversion above and is freed once.
    unsafe { LocalFree(descriptor) };
    created
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_of_another_account_is_closed_unread_and_the_next_rightful_client_is_accepted() {
        let directory = crate::store::tests::TestDirectory::new();
        let path = directory.socket("lithiumd.sock");
        let socket = LocalSocket::bind(&path).unwrap();
        // Expecting another account makes this process, which runs the client, the stranger.
        let expected = LocalUser(LocalUser::current().0.wrapping_add(1));

        let mut stranger = UnixStream::connect(&path).await.unwrap();
        let mut received = Vec::new();
        let outcome = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                accepted = socket.accept_from(expected) => Err(accepted),
                closed = stranger.read_to_end(&mut received) => Ok(closed),
            }
        })
        .await;
        let mut rightful = UnixStream::connect(&path).await.unwrap();
        let accepted = tokio::time::timeout(Duration::from_secs(5), socket.accept()).await;
        drop(socket);

        assert!(matches!(outcome, Ok(Ok(Ok(_)))), "the stranger was accepted, or not closed: {outcome:?}");
        assert!(received.is_empty(), "the stranger was sent {:?}", String::from_utf8_lossy(&received));
        let mut accepted = accepted.expect("the next client was accepted within five seconds").unwrap();
        rightful.write_all(b"me").await.unwrap();
        let mut greeting = [0; 2];
        accepted.read_exact(&mut greeting).await.unwrap();
        assert_eq!(&greeting, b"me", "the accepted connection is not the rightful client's");
    }
}
