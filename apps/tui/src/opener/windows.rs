use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

pub(super) const OPENER: &str = "explorer.exe";

pub(super) const DEFAULT_EDITOR: &str = "notepad";

/// How cmd exits when it finds no such command.
pub(super) const NOT_FOUND: i32 = 9009;

/// Notepad takes no line, and would take one for part of the file's name.
pub(super) fn editing(editor: &str, line: u32, path: &Path) -> Command {
    let line = if editor == DEFAULT_EDITOR { String::new() } else { format!(" +{line}") };
    let mut command = Command::new("cmd");
    command.arg("/d").arg("/c").raw_arg(format!("{editor}{line} \"{}\"", path.display()));
    command
}
