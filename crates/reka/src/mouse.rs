//! Focus follows mouse.
//!
//! Polling the cursor costs next to nothing and, unlike a mouse hook, cannot slow
//! down input for the whole system.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
