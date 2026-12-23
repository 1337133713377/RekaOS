//! Crash recovery.
//!
//! Reka hides and moves other applications' windows, so dying must never lose any.
//! Before touching a window, its original position goes to `session.json`. A small
//! watchdog process waits for the window manager to end: if the file is still there,
//! the exit was not clean, and it puts everything back.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};

use reka_core::{Rect, WindowId};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW, INFINITE, PROCESS_SYNCHRONIZE,
};

use crate::shell::Shell;
use crate::{files, window};

/// A window as it was before we managed it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Original {
    pub id: WindowId,
    pub pid: u32,
    /// With `pid`, guards against handles reused by another application, including
    /// after a reboot.
    pub process_start: Option<u64>,
    pub rect: Rect,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize)]
struct Session {
    owner_pid: u32,
    windows: Vec<Original>,
}

fn path() -> io::Result<PathBuf> {
    Ok(files::data_dir()?.join("session.json"))
}

pub fn save(windows: Vec<Original>) -> io::Result<()> {
    let session = Session { owner_pid: std::process::id(), windows };
    files::write_atomically(&path()?, &serde_json::to_vec(&session)?)
}

/// Marks the exit as clean.
pub fn clear() {
    let _ = path().and_then(std::fs::remove_file);
}

fn load() -> Option<Session> {
    let text = std::fs::read(path().ok()?).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Puts back the windows left by a session that did not end properly. Returns how
/// many there were.
pub fn recover(shell: &Shell) -> usize {
    let Some(session) = load() else { return 0 };
    let count = restore(shell, &session.windows);
    clear();
    count
}

/// Makes every window visible again, where it was before we managed it.
pub fn restore(shell: &Shell, windows: &[Original]) -> usize {
    let same = |w: &&Original| {
        window::exists(w.id)
            && window::pid(w.id) == w.pid
            && window::process_start(w.id) == w.process_start
    };
    let alive: Vec<&Original> = windows.iter().filter(same).collect();
    for w in &alive {
        if window::is_cloaked(w.id) {
            if let Err(e) = shell.set_cloaked(w.id, false) {
                log::warn!("could not uncloak {:?}: {e}", w.id);
            }
        }
        let _ = window::set_border(w.id, window::DEFAULT_BORDER);
        // The rectangle of a minimized window is not its real position.
        if window::is_minimized(w.id) {
            continue;
        }
        if let Err(e) = window::set_outer_rect(w.id, w.rect) {
            log::warn!("could not move {:?} back: {e}", w.id);
        }
        if w.maximized {
            window::maximize(w.id);
        }
    }
    alive.len()
}

pub fn spawn_watchdog() -> io::Result<Child> {
    Command::new(std::env::current_exe()?)
        .args(["--watchdog", &std::process::id().to_string()])
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
}

/// Body of the watchdog process.
pub fn watch(pid: u32) {
    // SAFETY: the handle is closed once, after its last use. Failing to open it means
    // that the process is already gone.
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
    }
    // Another instance may have taken over already: those windows are its business.
    if load().is_some_and(|s| s.owner_pid == pid) {
        recover(&Shell::connect());
    }
}
