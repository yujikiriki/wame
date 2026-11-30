//! One-shot launch mode.
//!
//! [`launch_mode`] classifies the process arguments. [`sync_once`] runs the
//! Sync job and returns that process's exit code. It builds no event loop,
//! tray icon, menu, or window, and it writes no files.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::runner::Job;

/// How this process was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    /// Menu-bar icon, menu, and the five jobs.
    Menu,
    /// Run `wame sync` once and exit.
    SyncOnce,
}

/// `SyncOnce` when any argument equals `--sync-once`. Anything else is `Menu`.
///
/// Unknown arguments are ignored. Callers pass the arguments after the program
/// name.
pub fn launch_mode<I: IntoIterator<Item = String>>(args: I) -> LaunchMode {
    if args.into_iter().any(|arg| arg == "--sync-once") {
        LaunchMode::SyncOnce
    } else {
        LaunchMode::Menu
    }
}

/// Run the Sync job and return the child's exit code.
///
/// `None`, or a binary that cannot be spawned, returns 1. Stdin is null.
/// Stdout and stderr are captured and dropped. The working directory and
/// environment are left as inherited.
///
/// [`crate::runner::run`] maps the child onto an [`crate::runner::Outcome`] and
/// does not keep the numeric status. This function spawns [`Job::Sync`] with
/// the same argv and stdio so the child's exit code can be returned.
pub fn sync_once(bin: Option<&Path>) -> i32 {
    let Some(bin) = bin else {
        return 1;
    };
    match Command::new(bin)
        .args(Job::Sync.args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) => output.status.code().unwrap_or(1),
        Err(_) => 1,
    }
}
