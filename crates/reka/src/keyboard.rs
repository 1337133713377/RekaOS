//! Global key bindings, through a low-level keyboard hook.
//!
//! `RegisterHotKey` cannot be used: most `Win+…` shortcuts are already taken by the
//! shell. The hook sees keys first and hides the ones that are bound.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};

use reka_core::keys::{is_modifier, Binds, Grabber, KeyCombo, KeyEvent, Mods, Verdict};
use reka_core::Action;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use crate::{mouse, send, ui, Event};

static BINDS: RwLock<Option<Arc<Binds>>> = RwLock::new(None);
static SUSPENDED: AtomicBool = AtomicBool::new(false);

/// When the system was last given a combination of Alt or Super, on its own clock. This is
/// how one chooses a window from the keyboard, with Alt+Tab for example.
static LAST_CHORD: AtomicU32 = AtomicU32::new(0);
/// The same for any other key, pressed or released.
static LAST_KEY: AtomicU32 = AtomicU32::new(0);

/// Marks the input we inject, to recognize it in the hook. Spells "REKA".
const SIGNATURE: usize = 0x5245_4B41;

/// An unassigned virtual key, which no application reacts to.
pub const VK_NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

thread_local! {
    static GRABBER: RefCell<Grabber> = RefCell::default();
    /// The modifiers that hold the switcher of applications, while it is open.
    static SWITCHING: Cell<Option<Mods>> = const { Cell::new(None) };
}

/// Told by the switcher when it closes by itself.
static SWITCHED: AtomicBool = AtomicBool::new(false);

/// The switcher is not there anymore: keys go to applications again.
pub fn stop_switching() {
    SWITCHED.store(true, Ordering::Relaxed);
}

pub fn set_binds(binds: Binds) {
    // The lock cannot be poisoned: nothing panics while holding it.
    if let Ok(mut current) = BINDS.write() {
        *current = Some(Arc::new(binds));
    }
}

/// Gives the current bindings, and whether they are suspended.
pub fn with_binds<T>(f: impl FnOnce(&Binds, bool) -> T) -> Option<T> {
    let binds = BINDS.read().ok().and_then(|b| b.clone())?;
    Some(f(&binds, is_suspended()))
}

/// What a combination does right now.
pub fn action_of(combo: &KeyCombo) -> Option<Action> {
    with_binds(|binds, suspended| {
        binds.get(combo).filter(|a| !suspended || **a == Action::ToggleBinds).cloned()
    })?
}

/// Whether some binding of the mouse needs these modifiers, and maybe others.
pub fn may_use_mouse(mods: Mods) -> bool {
    let fits = |combo: &KeyCombo| combo.is_mouse() && mods.contains(combo.mods);
    with_binds(|binds, _| binds.keys().any(fits)).unwrap_or(false)
}

/// Starts the hook on its own thread. Windows silently removes hooks that are too
/// slow to answer, so this thread only has this one and the one of the mouse.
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
        let mut message = MSG::default();
        // SAFETY: `message` is writable. Hooks are called from there. This thread has no
        // window: messages are only there to wake it up.
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            mouse::refresh();
        }
    };
    std::thread::Builder::new().name("keyboard".into()).spawn(run).map(drop)
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code, the system guarantees a valid structure.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if key.dwExtraInfo != SIGNATURE {
            if on_key(key.vkCode, down, key.time) {
                LAST_KEY.store(key.time, Ordering::Relaxed);
                return LRESULT(1);
            }
            let mods = mods();
            let is_chord = down
                && (mods.alt || mods.logo)
                && u8::try_from(key.vkCode).is_ok_and(|vk| !is_modifier(vk));
            let last = if is_chord { &LAST_CHORD } else { &LAST_KEY };
            last.store(key.time, Ordering::Relaxed);
        }
    }
    // SAFETY: the arguments are the ones we received.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Returns whether to hide the event.
fn on_key(vk: u32, down: bool, time: u32) -> bool {
    let Ok(vk) = u8::try_from(vk) else { return false };
    let mods = mods();
    if is_modifier(vk) {
        mouse::expect(may_use_mouse(mods.after(vk, down)));
    } else if vk == VK_ESCAPE.0 as u8 && down && mouse::cancel() {
        return true;
    }
    if SWITCHED.swap(false, Ordering::Relaxed) {
        SWITCHING.set(None);
    }
    if let Some(held) = SWITCHING.get() {
        if is_modifier(vk) && !mods.after(vk, down).contains(held) {
            SWITCHING.set(None);
            send(Event::Switch(None));
        }
    }
    let event = KeyEvent {
        vk,
        down,
        time,
        mods,
        // AltGr is right Alt plus a left Ctrl that the keyboard layout makes up.
        alt_gr: is_down(VK_RMENU) && is_down(VK_LCONTROL),
    };
    let verdict = with_binds(|binds, suspended| {
        GRABBER.with_borrow_mut(|grabber| grabber.on_key(event, binds, suspended))
    });
    match verdict {
        // The switcher does not have the keyboard, but the other keys are for it.
        None | Some(Verdict::Pass) if SWITCHING.get().is_some() && !is_modifier(vk) => {
            if down {
                send(Event::Switch(Some(vk)));
            }
            true
        }
        None | Some(Verdict::Pass) => false,
        Some(Verdict::Swallow(action)) => {
            if down && (mods.logo || mods.alt) {
                mask_modifiers();
            }
            match action {
                Some(Action::ToggleBinds) => toggle_suspended(),
                Some(action) => {
                    if matches!(action, Action::SwitchApp | Action::SwitchAppBack) {
                        SWITCHING.set(Some(Mods { shift: false, ..mods }));
                    }
                    send(Event::Action(action));
                }
                None => {}
            }
            true
        }
    }
}

/// The times of the last keys that chose a window, or did not, on the clock of the system.
pub fn last_times() -> (u32, u32) {
    (LAST_CHORD.load(Ordering::Relaxed), LAST_KEY.load(Ordering::Relaxed))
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

/// The modifiers held, not counting the event that a hook is about.
pub fn mods() -> Mods {
    Mods {
        logo: is_down(VK_LWIN) || is_down(VK_RWIN),
        alt: is_down(VK_MENU),
        ctrl: is_down(VK_CONTROL),
        shift: is_down(VK_SHIFT),
    }
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: no preconditions. The sign bit tells whether the key is down.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// Presses a combination, and releases it.
pub fn press(combo: KeyCombo) {
    let Mods { ctrl, alt, shift, logo } = combo.mods;
    let held = [(ctrl, VK_CONTROL), (alt, VK_MENU), (shift, VK_SHIFT), (logo, VK_LWIN)];
    let mut keys: Vec<VIRTUAL_KEY> =
        held.into_iter().filter(|(on, _)| *on).map(|(_, key)| key).collect();
    keys.push(VIRTUAL_KEY(combo.vk.into()));
    let input = |key: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                // SAFETY: no preconditions. Some programs only look at this one.
                wScan: unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                dwExtraInfo: SIGNATURE,
                ..Default::default()
            },
        },
    };
    let down = keys.iter().map(|key| input(*key, false));
    let up = keys.iter().rev().map(|key| input(*key, true));
    let inputs: Vec<INPUT> = down.chain(up).collect();
    // SAFETY: the inputs are fully initialized and their size is given.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        log::warn!("could not press {combo}");
    }
}

/// Windows opens the Start menu, or activates the menu bar, when Super or Alt is
/// pressed and released alone, which is how it looks once we hide the other key.
/// Pressing a meaningless key in between prevents that.
pub fn mask_modifiers() {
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
