//! The bridge holds no logic of its own: it passes every byte between its standard input and output and the connection,
//! unchanged. It reads nothing but [`SOCKET`] and [`TOKEN`], and says nothing of either.

use super::{SOCKET, TOKEN};
use lithium_protocol::tools::{ToolsAnswer, ToolsHello};
use lithium_protocol::{LocalUser, decode, encode};
#[cfg(unix)]
use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::net::Shutdown;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

const UNREACHED: &str = "lithiumd tools: cannot reach the daemon";
const REFUSED: &str = "lithiumd tools: the daemon refused this tool server";

#[cfg(unix)]
pub fn bridge() -> ExitCode {
    let Some(socket) = std::env::var_os(SOCKET).filter(|socket| !socket.is_empty()) else {
        return failed(UNREACHED);
    };
    // A token that is no token is sent as none, which the daemon refuses as it does any wrong one.
    let token = std::env::var(TOKEN).ok().and_then(|token| token.parse().ok());
    let Ok(stream) = UnixStream::connect(socket).and_then(|stream| own(&stream).map(|()| stream)) else {
        return failed(UNREACHED);
    };
    let Ok(mut reading) = stream.try_clone().map(BufReader::new) else { return failed(UNREACHED) };
    let mut line = String::new();
    // The daemon's hello, which is of the thread protocol, and so not read.
    if !matches!(reading.read_line(&mut line), Ok(read) if read > 0) {
        return failed(UNREACHED);
    }
    if (&stream).write_all(&encode(&ToolsHello::current(token))).is_err() {
        return failed(UNREACHED);
    }
    line.clear();
    let answered = reading.read_line(&mut line).ok().and_then(|_| decode::<ToolsAnswer>(&line).ok());
    if !answered.is_some_and(|answer| answer.accepts()) {
        return failed(REFUSED);
    }
    let writing = stream.try_clone();
    // The program's input, once it ends, ends what the daemon reads, and the daemon then closes the connection.
    std::thread::spawn(move || {
        if let Ok(mut writing) = writing {
            let _ = copy_flushed(&mut io::stdin().lock(), &mut writing);
            let _ = writing.shutdown(Shutdown::Write);
        }
    });
    // What the daemon wrote past its answer is already in the reader's buffer, which the copy reads first.
    let _ = copy_flushed(&mut reading, &mut io::stdout().lock());
    ExitCode::SUCCESS
}

/// A pipe opened to wait as it is read takes no write while a read waits, so Windows reads and writes it without
/// waiting, on a runtime of its own.
#[cfg(windows)]
pub fn bridge() -> ExitCode {
    match tokio::runtime::Builder::new_current_thread().enable_io().build() {
        Ok(runtime) => runtime.block_on(bridged()),
        Err(_) => failed(UNREACHED),
    }
}

#[cfg(windows)]
async fn bridged() -> ExitCode {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let Some(socket) = std::env::var_os(SOCKET).filter(|socket| !socket.is_empty()) else {
        return failed(UNREACHED);
    };
    let token = std::env::var(TOKEN).ok().and_then(|token| token.parse().ok());
    let opened = loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(&socket) {
            // 231 is ERROR_PIPE_BUSY. Every instance is taken until the daemon makes the next one.
            Err(error) if error.raw_os_error() == Some(231) => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            opened => break opened,
        }
    };
    let Ok(pipe) = opened.and_then(|pipe| LocalUser::current().check_peer(LocalUser::owning(&pipe)?).map(|()| pipe))
    else {
        return failed(UNREACHED);
    };
    let (reading, mut writing) = tokio::io::split(pipe);
    let mut reading = BufReader::new(reading);
    let mut line = String::new();
    if !matches!(reading.read_line(&mut line).await, Ok(read) if read > 0) {
        return failed(UNREACHED);
    }
    if writing.write_all(&encode(&ToolsHello::current(token))).await.is_err() {
        return failed(UNREACHED);
    }
    line.clear();
    let answered = reading.read_line(&mut line).await.ok().and_then(|_| decode::<ToolsAnswer>(&line).ok());
    if !answered.is_some_and(|answer| answer.accepts()) {
        return failed(REFUSED);
    }
    // A pipe has no half to close, so the bridge ends as either side does.
    let (mut input, mut output) = (tokio::io::stdin(), tokio::io::stdout());
    tokio::select! {
        _ = relayed(&mut input, &mut writing) => {}
        _ = relayed(&mut reading, &mut output) => {}
    }
    ExitCode::SUCCESS
}

/// Flushes after each read, so that no message waits in `to`.
#[cfg(windows)]
async fn relayed(
    from: &mut (impl tokio::io::AsyncRead + Unpin),
    to: &mut (impl tokio::io::AsyncWrite + Unpin),
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buffer = [0; 8192];
    loop {
        let read = from.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..read]).await?;
        to.flush().await?;
    }
}

/// Flushes after each read, so that no message waits in `to`. Not `io::copy`, which between a pipe and a socket has the
/// kernel splice them, a call the bridge need not make.
#[cfg(unix)]
fn copy_flushed(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        let read = from.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..read])?;
        to.flush()?;
    }
}

fn failed(why: &str) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}

/// Checked before anything is sent: what answers at a socket's path is not known to be the daemon until then, and it
/// would read the token.
#[cfg(unix)]
fn own(stream: &UnixStream) -> io::Result<()> {
    LocalUser::current().check_peer(peer_user(stream.as_raw_fd())?)
}

#[cfg(target_os = "linux")]
fn peer_user(socket: libc::c_int) -> io::Result<u32> {
    let mut credentials = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the kernel writes at most `length` bytes, the size of `credentials`, and says in `length` how many.
    let got = unsafe {
        libc::getsockopt(socket, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut credentials).cast(), &mut length)
    };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn peer_user(socket: libc::c_int) -> io::Result<u32> {
    let (mut user, mut group) = (0, 0);
    // SAFETY: getpeereid writes only the two ids it is given.
    if unsafe { libc::getpeereid(socket, &mut user, &mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(user)
}
