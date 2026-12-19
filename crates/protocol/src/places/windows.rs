use std::ffi::{OsStr, OsString};
use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// The variable that names the user's home.
pub(crate) const HOME: &str = "USERPROFILE";

/// The user's profile folder, `None` where `USERPROFILE` is unset or empty.
pub fn home() -> Option<PathBuf> {
    std::env::var_os(HOME).filter(|home| !home.is_empty()).map(PathBuf::from)
}

/// A folder in the user's own profile is one only this user may enter already.
pub fn private_folder() -> DirBuilder {
    DirBuilder::new()
}

/// A file in the user's own profile is one only this user may read already.
pub fn private_file() -> OpenOptions {
    OpenOptions::new()
}

/// A folder in the user's own profile is private already.
pub fn make_private(_: &Path) -> io::Result<()> {
    Ok(())
}

/// The path with every link resolved. Windows resolves it to one that begins `\\?\`, which Git takes for no path, so
/// one on a drive is named as a drive's paths are written.
pub fn canonical(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    if let Some(plain) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"))
        && plain.as_bytes().get(1) == Some(&b':')
    {
        return Ok(PathBuf::from(plain));
    }
    Ok(path)
}

/// Windows runs a program by its name with each extension in `PATHEXT`, as `claude.cmd`.
pub fn program_in(folder: &Path, name: impl AsRef<OsStr>) -> Option<PathBuf> {
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    extensions.split(';').filter(|extension| !extension.is_empty()).find_map(|extension| {
        let mut file = name.as_ref().to_owned();
        file.push(extension);
        Some(folder.join(file)).filter(|path| path.is_file())
    })
}

/// Windows starts a bare name only as an `.exe`, and npm installs `claude` and `codex` as `.cmd`, so the program is
/// found on `path`, else on this program's own `PATH`.
pub fn program_named(name: &str, path: Option<&OsStr>) -> PathBuf {
    let path = path.map(OsStr::to_owned).or_else(|| std::env::var_os("PATH"));
    let found = path.and_then(|path| std::env::split_paths(&path).find_map(|folder| program_in(&folder, name)));
    found.unwrap_or_else(|| name.into())
}

/// Windows has no such refusal, and lets only those allowed to make links.
pub fn unfollowed(options: &mut OpenOptions) -> &mut OpenOptions {
    options
}

/// Windows has no pipes at paths.
pub fn unwaited(options: &mut OpenOptions) -> &mut OpenOptions {
    options
}

/// A name in the bytes a program such as Git prints it in, which on Windows are UTF-8.
pub fn os_string(bytes: Vec<u8>) -> OsString {
    String::from_utf8_lossy(&bytes).into_owned().into()
}
