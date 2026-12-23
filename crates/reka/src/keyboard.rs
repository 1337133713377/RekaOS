//! Global key bindings, through a low-level keyboard hook.
//!
//! `RegisterHotKey` cannot be used: most `Win+…` shortcuts are already taken by the
//! shell. The hook sees keys first and hides the ones that are bound.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use reka_core::keys::{Binds, Grabber, KeyEvent, Mods, Verdict};
use reka_core::Action;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_SYSKEYDOWN,
};

use crate::{listener, send, ui, Event};

static BINDS: RwLock<Option<Arc<Binds>>> = RwLock::new(None);
static SUSPENDED: AtomicBool = AtomicBool::new(false);

/// Marks the input we inject, to recognize it in the hook. Spells "REKA".
const SIGNATURE: usize = 0x5245_4B41;

/// An unassigned virtual key, which no application reacts to.
pub const VK_NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

thread_local! {
    static GRABBER: RefCell<Grabber> = RefCell::default();
}

pub fn set_binds(binds: Binds) {
    // The lock cannot be poisoned: nothing panics while holding it.
    if let Ok(mut current) = BINDS.write() {
        *current = Some(Arc::new(binds));
    }
}

/// Starts the hook on its own thread. Windows silently removes hooks that are too
/// slow to answer, so this thread does nothing else.
pub fn start() -> std::io::Result<()> {
    let run = || {
        // SAFETY: `hook` stays valid for the whole program, and this thread pumps
        // messages for as long, which low-level hooks require.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
                log::error!("key bindings are not available: {e}");
                return;
            }
        }
        listener::pump_messages();
    };
    std::thread::Builder::new().name("keyboard".into()).spawn(run).map(drop)
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code, the system guarantees a valid structure.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if key.dwExtraInfo != SIGNATURE && on_key(key.vkCode, down, key.time) {
            return LRESULT(1);
        }
    }
    // SAFETY: the arguments are the ones we received.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Returns whether to hide the event.
fn on_key(vk: u32, down: bool, time: u32) -> bool {
    let Ok(vk) = u8::try_from(vk) else { return false };
    let Some(binds) = BINDS.read().ok().and_then(|b| b.clone()) else { return false };

    let mods = Mods {
        logo: is_down(VK_LWIN) || is_down(VK_RWIN),
        alt: is_down(VK_MENU),
        ctrl: is_down(VK_CONTROL),
        shift: is_down(VK_SHIFT),
    };
    let event = KeyEvent {
        vk,
        down,
        time,
        mods,
        // AltGr is right Alt plus a left Ctrl that the keyboard layout makes up.
        alt_gr: is_down(VK_RMENU) && is_down(VK_LCONTROL),
    };
    let suspended = SUSPENDED.load(Ordering::Relaxed);
    match GRABBER.with_borrow_mut(|g| g.on_key(event, &binds, suspended)) {
        Verdict::Pass => false,
        Verdict::Swallow(action) => {
            if down && (mods.logo || mods.alt) {
                mask_modifiers();
            }
            match action {
                Some(Action::ToggleBinds) => {
                    toggle_suspended();
                }
                Some(action) => send(Event::Action(action)),
                None => {}
            }
            true
        }
    }
}

pub fn toggle_suspended() {
    let suspended = !SUSPENDED.fetch_xor(true, Ordering::Relaxed);
    log::info!("key bindings {}", if suspended { "suspended" } else { "resumed" });
    ui::wake();
}

/// Whether every key goes to applications.
pub fn is_suspended() -> bool {
    SUSPENDED.load(Ordering::Relaxed)
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: no preconditions. The sign bit tells whether the key is down.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// Windows opens the Start menu, or activates the menu bar, when Super or Alt is
/// pressed and released alone, which is how it looks once we hide the other key.
/// Pressing a meaningless key in between prevents that.
fn mask_modifiers() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_NOTHING,
                dwFlags: flags,
                dwExtraInfo: SIGNATURE,
                ..Default::default()
            },
        },
    };
    let press = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    // SAFETY: the inputs are fully initialized and their size is given.
    unsafe { SendInput(&press, size_of::<INPUT>() as i32) };
}
