//! Focus follows mouse.
//!
//! Polling the cursor costs next to nothing and, unlike a mouse hook, cannot slow
//! down input for the whole system.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};

use crate::{send, window, Event};

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn start() -> std::io::Result<()> {
    std::thread::Builder::new().name("mouse".into()).spawn(run).map(drop)
}

fn run() {
    let mut position = window::cursor();
    let mut hovered = None;
    loop {
        if !ENABLED.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        std::thread::sleep(Duration::from_millis(30));

        // Only react to actual mouse movement: windows also slide under a still
        // cursor when the focus changes from the keyboard.
        let now = window::cursor();
        if now == position || button_down() {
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

fn button_down() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .into_iter()
        // SAFETY: no preconditions. The sign bit tells whether the button is down.
        .any(|button| unsafe { GetAsyncKeyState(i32::from(button.0)) } < 0)
}
