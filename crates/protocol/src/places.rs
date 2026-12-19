//! The user's home, the folders and files only the user may open, and how the system names, opens and finds files.

#[cfg_attr(unix, path = "places/unix.rs")]
#[cfg_attr(windows, path = "places/windows.rs")]
mod platform;

pub(crate) use platform::{HOME, private_home};
pub use platform::{
    canonical, home, make_private, os_string, private_file, private_folder, program_in, program_named, unfollowed,
    unwaited,
};
