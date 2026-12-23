//! Hides the taskbar of Windows, and brings it back whatever happens.
//!
//! Without its windows, the system would still keep their room free, unless the taskbar
//! hides itself automatically. This is an option of the user, which outlives Reka: it must
//! be put back, by the watchdog if nothing else is left to do it (see `session`).

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reka_core::WindowId;
use serde::{Deserialize, Serialize};
use windows::core::w;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, IsWindowVisible, ShowWindowAsync, SHOW_WINDOW_CMD, SW_HIDE,
    SW_SHOWNA,
};

use crate::{session, window};

/// Explorer may show it again on its own, for example with the Start menu.
const CHECK: Duration = Duration::from_secs(1);
/// It does things in its own time: for how long to make sure that the taskbar is back, and
/// how often.
const RETURN: Duration = Duration::from_secs(2);
const RETURN_CHECK: Duration = Duration::from_millis(100);

/// Set when Windows is about to end the program.
static OVER: AtomicBool = AtomicBool::new(false);

/// What there was before we hid it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Original {
    /// Options of the user, as the system writes them.
    state: u32,
    /// What we hid: there is one window for each monitor.
    windows: Vec<WindowId>,
}

#[derive(Default)]
pub struct Taskbar {
    /// Set while it is hidden, and until it is back for sure.
    original: Option<Original>,
    is_hidden: bool,
    /// Until when to make sure that it is back.
    returning: Option<Instant>,
    /// When to look at it again.
    pub due: Option<Instant>,
}

impl Taskbar {
    /// Hides it or shows it. To call again when it is due.
    pub fn refresh(&mut self, hide: bool) {
        let hide = hide && !OVER.load(Ordering::Acquire);
        let now = Instant::now();
        if hide == self.is_hidden && self.due.is_none_or(|when| now < when) {
            return;
        }
        self.is_hidden = hide;
        if hide {
            self.hide(now);
        } else {
            self.bring_back(now);
        }
    }

    /// Whoever ends the program before the last check leaves the rest to the watchdog.
    fn bring_back(&mut self, now: Instant) {
        self.due = None;
        let Some(original) = &self.original else { return };
        if !is_back(original) {
            restore(original);
        }
        if now < *self.returning.get_or_insert(now + RETURN) {
            self.due = Some(now + RETURN_CHECK);
        } else {
            (self.original, self.returning) = (None, None);
            let _ = session::save_taskbar(None);
        }
    }

    fn hide(&mut self, now: Instant) {
        self.returning = None;
        self.due = Some(now + CHECK);
        // It comes with the Start menu, and goes away with it.
        if window::foreground().is_some_and(|id| window::is_shell(id) && !window::is_desktop(id)) {
            return;
        }
        let visible: Vec<WindowId> = windows().into_iter().filter(is_visible).collect();
        if visible.is_empty() {
            return;
        }
        let mut original =
            self.original.clone().unwrap_or_else(|| Original { state: state(), windows: vec![] });
        original.windows.retain(|id| window::exists(*id));
        for id in &visible {
            if !original.windows.contains(id) {
                original.windows.push(*id);
            }
        }
        // First, in case we do not live long enough to put it back.
        if self.original.as_ref() != Some(&original) {
            if let Err(e) = session::save_taskbar(Some(&original)) {
                log::error!("the taskbar stays there, it could not be recovered: {e}");
                return;
            }
            self.original = Some(original);
        }
        if state() & ABS_AUTOHIDE == 0 {
            set_state(state() | ABS_AUTOHIDE);
        }
        visible.into_iter().for_each(|id| show(id, SW_HIDE));
    }
}

/// The session of the user ends: there may be no time left for anything else.
pub fn on_session_end() {
    OVER.store(true, Ordering::Release);
    session::recover_taskbar();
}

/// Puts everything back.
pub fn restore(original: &Original) {
    set_state(original.state);
    ours(original).for_each(|id| show(id, SW_SHOWNA));
}

fn is_back(original: &Original) -> bool {
    state() == original.state && ours(original).all(|id| is_visible(&id))
}

/// The taskbars that we hid. Explorer may have restarted: others are none of our business.
fn ours(original: &Original) -> impl Iterator<Item = WindowId> + '_ {
    windows().into_iter().filter(|id| original.windows.contains(id))
}

/// The taskbars of all monitors.
fn windows() -> Vec<WindowId> {
    let mut found = Vec::new();
    // SAFETY: the names are null-terminated, and windows are only checked by the system.
    unsafe {
        found.extend(FindWindowW(w!("Shell_TrayWnd"), None));
        let mut last = None;
        while let Ok(next) = FindWindowExW(None, last, w!("Shell_SecondaryTrayWnd"), None) {
            found.push(next);
            last = Some(next);
        }
    }
    found.into_iter().map(window::id).collect()
}

fn is_visible(id: &WindowId) -> bool {
    // SAFETY: plain query.
    unsafe { IsWindowVisible(window::hwnd(*id)) }.as_bool()
}

fn show(id: WindowId, how: SHOW_WINDOW_CMD) {
    // SAFETY: plain request, that does not wait for Explorer.
    let _ = unsafe { ShowWindowAsync(window::hwnd(id), how) };
}

fn state() -> u32 {
    message(ABM_GETSTATE, 0) as u32
}

fn set_state(state: u32) {
    message(ABM_SETSTATE, state);
}

fn message(message: u32, value: u32) -> usize {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        lParam: LPARAM(value as isize),
        ..Default::default()
    };
    // SAFETY: `data` is writable and its size is set.
    unsafe { SHAppBarMessage(message, &mut data) }
}
