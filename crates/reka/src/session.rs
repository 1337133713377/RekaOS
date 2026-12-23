//! Crash recovery.
//!
//! Reka hides and moves other applications' windows, so dying must never lose any.
//! Before touching a window, its original position goes to `session.json`. A small
//! watchdog process waits for the window manager to end: if the file is still there,
//! the exit was not clean, and it puts everything back.
//!
//! The same goes for the room taken by the status bar, in `bars.json`: Explorer does not
//! always notice that the owner of a bar died. And for the taskbar, in `taskbar.json`, if
//! it is hidden.

use std::io;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};

use reka_core::{Rect, WindowId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW, INFINITE, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_REMOVE, APPBARDATA};

use crate::shell::Shell;
use crate::{files, taskbar, window};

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

/// A file that is there as long as there is something to put back.
struct Record(&'static str);

const WINDOWS: Record = Record("session.json");
const BARS: Record = Record("bars.json");
const TASKBAR: Record = Record("taskbar.json");

#[derive(Serialize, Deserialize)]
struct Content<T> {
    owner_pid: u32,
    windows: T,
}

impl Record {
    fn path(&self) -> io::Result<PathBuf> {
        Ok(files::data_dir()?.join(self.0))
    }

    fn write<T: Serialize>(&self, windows: T) -> io::Result<()> {
        let content = Content { owner_pid: std::process::id(), windows };
        files::write_atomically(&self.path()?, &serde_json::to_vec(&content)?)
    }

    fn read<T: DeserializeOwned>(&self) -> Option<Content<T>> {
        let text = std::fs::read(self.path().ok()?).ok()?;
        serde_json::from_slice(&text).ok()
    }

    fn remove(&self) -> io::Result<()> {
        std::fs::remove_file(self.path()?)
    }

    /// Whether this process is the one that wrote it.
    fn is_from(&self, pid: u32) -> bool {
        self.read::<serde::de::IgnoredAny>().is_some_and(|content| content.owner_pid == pid)
    }
}

pub fn save(windows: Vec<Original>) -> io::Result<()> {
    WINDOWS.write(windows)
}

/// Marks the exit as clean.
pub fn clear() {
    let _ = WINDOWS.remove();
}

/// Remembers the bars that Explorer keeps room for. None means a clean exit.
pub fn save_bars(windows: Vec<WindowId>) -> io::Result<()> {
    if windows.is_empty() {
        return BARS.remove();
    }
    BARS.write(windows)
}

/// Remembers the taskbar as it was before it is hidden, until it is back.
pub fn save_taskbar(original: Option<&taskbar::Original>) -> io::Result<()> {
    original.map_or_else(|| TASKBAR.remove(), |original| TASKBAR.write(original))
}

/// Repairs what a session that did not end properly left behind. Returns how many
/// windows it had.
pub fn recover(shell: &Shell) -> usize {
    recover_bars();
    recover_taskbar();
    recover_windows(shell)
}

pub fn recover_taskbar() {
    if let Some(original) = TASKBAR.read() {
        taskbar::restore(&original.windows);
        let _ = TASKBAR.remove();
    }
}

fn recover_bars() {
    let Some(bars) = BARS.read::<Vec<WindowId>>() else { return };
    // The handle may belong to another window by now.
    for id in bars.windows.into_iter().filter(|id| !window::exists(*id)) {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: window::hwnd(id),
            ..Default::default()
        };
        // SAFETY: `data` is writable and its size is set. The window only serves as an
        // identifier. An unknown one is ignored.
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
    }
    let _ = BARS.remove();
}

fn recover_windows(shell: &Shell) -> usize {
    let Some(session) = WINDOWS.read::<Vec<Original>>() else { return 0 };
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
        let _ = window::set_square(w.id, false);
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
    // Another instance may have taken over already: all this is its business.
    // The windows are the last, so that maximized ones get the right place.
    if BARS.is_from(pid) {
        recover_bars();
    }
    if TASKBAR.is_from(pid) {
        recover_taskbar();
    }
    if WINDOWS.is_from(pid) {
        recover_windows(&Shell::connect());
    }
}
