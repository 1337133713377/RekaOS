//! The mouse: bindings of its buttons and of its wheel, focus follows mouse, and the other
//! way around.
//!
//! Neither slows the pointer down for the whole system. Bindings need a hook, which sees
//! every movement: it only exists while the modifiers of one of them are held. And
//! focus follows mouse just looks at the position from time to time.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reka_core::keys::{KeyCombo, Verdict, Wheel, WHEEL_DOWN, WHEEL_LEFT, WHEEL_RIGHT, WHEEL_UP};
use reka_core::{Action, Point};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{keyboard, send, window, Event};

// ----- Bindings -----

/// A button is holding a window.
static HOLDING: AtomicBool = AtomicBool::new(false);

// All of them belong to the thread of the keyboard hook, which has the other one too.
thread_local! {
    static HOOK: Cell<Option<HHOOK>> = const { Cell::new(None) };
    /// The modifiers of a binding are held.
    static NEEDED: Cell<bool> = const { Cell::new(false) };
    /// Buttons pressed without applications knowing, one bit for each virtual key.
    static HIDDEN: Cell<u8> = const { Cell::new(0) };
    /// The one that holds a window.
    static HOLDER: Cell<Option<u8>> = const { Cell::new(None) };
    static WHEEL: RefCell<Wheel> = RefCell::default();
}

/// Tells whether the modifiers of a binding are held. To call from the thread of the
/// keyboard hook, like [`refresh`].
pub fn expect(needed: bool) {
    NEEDED.set(needed);
    refresh();
}

/// Installs or removes the hook. To call outside of it.
pub fn refresh() {
    // Whoever sees a button pressed must also see it released.
    let needed = NEEDED.get() || HIDDEN.get() != 0;
    match HOOK.get() {
        // SAFETY: `hook` stays valid for the whole program, and the thread pumps
        // messages for as long.
        None if needed => match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook), None, 0) } {
            Ok(handle) => HOOK.set(Some(handle)),
            Err(e) => log::error!("mouse bindings are not available: {e}"),
        },
        Some(handle) if !needed => {
            HOOK.set(None);
            // SAFETY: installed by this thread, and removed once.
            let _ = unsafe { UnhookWindowsHookEx(handle) };
        }
        _ => {}
    }
}

/// Puts back the window that a button holds, if any. Returns false if there was none.
pub fn cancel() -> bool {
    let holding = HOLDING.swap(false, Ordering::Relaxed);
    if holding {
        send(Event::Release { canceled: true });
    }
    holding
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code, the system guarantees a valid structure.
        let event = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if on_event(wparam.0 as u32, event) {
            return LRESULT(1);
        }
    }
    // SAFETY: the arguments are the ones we received.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Returns whether to hide the event.
fn on_event(message: u32, event: &MSLLHOOKSTRUCT) -> bool {
    let at = Point { x: event.pt.x, y: event.pt.y };
    // Which of the two additional buttons, or how much the wheel turned.
    let detail = (event.mouseData >> 16) as u16 as i16;
    let extra = if detail == 2 { 0x06 } else { 0x05 };
    match message {
        WM_LBUTTONDOWN => on_press(0x01, at),
        WM_RBUTTONDOWN => on_press(0x02, at),
        WM_MBUTTONDOWN => on_press(0x04, at),
        WM_XBUTTONDOWN => on_press(extra, at),
        WM_LBUTTONUP => on_release(0x01),
        WM_RBUTTONUP => on_release(0x02),
        WM_MBUTTONUP => on_release(0x04),
        WM_XBUTTONUP => on_release(extra),
        WM_MOUSEWHEEL => {
            on_wheel(if detail > 0 { WHEEL_UP } else { WHEEL_DOWN }, detail, event.time, at)
        }
        WM_MOUSEHWHEEL => {
            on_wheel(if detail > 0 { WHEEL_RIGHT } else { WHEEL_LEFT }, detail, event.time, at)
        }
        _ => {
            // Released without us knowing, on the lock screen for example.
            if NEEDED.get() && !keyboard::may_use_mouse(keyboard::mods()) {
                NEEDED.set(false);
                refresh_later();
            }
            false
        }
    }
}

fn refresh_later() {
    // SAFETY: no pointers involved. Any message makes this thread call `refresh`.
    let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) };
}

fn on_press(vk: u8, at: Point) -> bool {
    // It cannot be pressed twice in a row: we missed something.
    on_release(vk);
    let combo = KeyCombo { mods: keyboard::mods(), vk };
    let Some(action) = keyboard::action_of(&combo) else { return false };
    HIDDEN.set(HIDDEN.get() | 1 << vk);
    keyboard::mask_modifiers();
    if HOLDER.get().is_some() {
        return true; // One thing at a time.
    }
    if action.needs_mouse() {
        HOLDER.set(Some(vk));
        HOLDING.store(true, Ordering::Relaxed);
    }
    if action == Action::ToggleBinds {
        keyboard::toggle_suspended();
    } else {
        send(Event::Mouse { action, at, wheel: false });
    }
    true
}

fn on_release(vk: u8) -> bool {
    let bit = 1 << vk;
    if HIDDEN.get() & bit == 0 {
        return false;
    }
    HIDDEN.set(HIDDEN.get() & !bit);
    if HOLDER.get() == Some(vk) {
        HOLDER.set(None);
        // Unless it was canceled in the meantime.
        if HOLDING.swap(false, Ordering::Relaxed) {
            send(Event::Release { canceled: false });
        }
    }
    refresh_later();
    true
}

fn on_wheel(vk: u8, amount: i16, time: u32, at: Point) -> bool {
    let combo = KeyCombo { mods: keyboard::mods(), vk };
    let amount = i32::from(amount).abs();
    let turn = |binds: &_, suspended| {
        WHEEL.with_borrow_mut(|wheel| wheel.on_turn(combo, amount, time, binds, suspended))
    };
    match keyboard::with_binds(turn) {
        None | Some(Verdict::Pass) => false,
        Some(Verdict::Swallow(action)) => {
            keyboard::mask_modifiers();
            match action {
                Some(Action::ToggleBinds) => keyboard::toggle_suspended(),
                Some(action) => send(Event::Mouse { action, at, wheel: true }),
                None => {}
            }
            true
        }
    }
}

// ----- Focus follows mouse -----

static FOLLOWED: AtomicBool = AtomicBool::new(false);
/// Until when the mouse gives the focus to nothing.
static QUIET: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether the focus goes to the window under the mouse.
pub fn set_followed(followed: bool) {
    FOLLOWED.store(followed, Ordering::Relaxed);
}

/// Takes the mouse there. Windows may slide under it for this time: they do not get the focus,
/// even if a hand is on the mouse.
pub fn lead(to: Point, slide: Duration) {
    *QUIET.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + slide);
    // Twice if needed: it can miss, the first time, between monitors of different scales.
    for _ in 0..2 {
        // SAFETY: no pointers involved.
        if let Err(e) = unsafe { SetCursorPos(to.x, to.y) } {
            // Another desktop is there, such as the lock screen.
            log::debug!("could not move the mouse: {e}");
        }
        if window::cursor() == to {
            break;
        }
    }
}

pub fn start() -> std::io::Result<()> {
    std::thread::Builder::new().name("mouse".into()).spawn(watch).map(drop)
}

fn watch() {
    let mut position = window::cursor();
    let mut hovered = None;
    loop {
        if !FOLLOWED.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        std::thread::sleep(Duration::from_millis(30));

        // Only react to actual mouse movement: windows also slide under a still
        // cursor when the focus changes from the keyboard.
        let now = window::cursor();
        let quiet = *QUIET.lock().unwrap_or_else(|e| e.into_inner());
        if quiet.is_some_and(|until| Instant::now() < until) {
            (position, hovered) = (now, None);
        }
        if now == position || window::mouse_button_down() {
            continue;
        }
        position = now;
        let under = window::at(now);
        if under != hovered {
            hovered = under;
            if let Some(id) = under {
                send(Event::MouseOver(id));
            }
        }
    }
}
