//! Win32 side of Reka, shared by `reka.exe` (the window manager) and
//! `rekactl.exe` (its command line).

#![cfg(windows)]

pub mod app;
pub mod appearance;
pub mod autostart;
pub mod files;
pub mod ipc;
pub mod keyboard;
pub mod launch;
pub mod listener;
pub mod logger;
pub mod monitors;
pub mod mouse;
pub mod power;
pub mod programs;
pub mod session;
pub mod shell;
pub mod taskbar;
pub mod ui;
pub mod wallpaper;
pub mod window;

use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

use reka_core::bar::Errand;
use reka_core::keys::KeyCombo;
use reka_core::launcher::Launch;
use reka_core::theme::Theme;
use reka_core::tints::Tints;
use reka_core::{Action, Point, Size, WindowId};

/// Everything the window manager thread reacts to.
#[derive(Debug)]
pub enum Event {
    Window(WindowEvent, WindowId),
    /// Resolution, monitors or work area changed.
    DisplaysChanged,
    /// The taskbar was recreated, so Explorer restarted.
    ExplorerRestarted,
    Action(Action),
    /// The same, clicked in the interface.
    Clicked(Action),
    /// Something was chosen in the launcher.
    Launch(Launch),
    CloseWindow(WindowId),
    /// About all the windows of a program.
    Program(Arc<str>, Errand),
    /// Keys to press in the window that has the focus.
    Type(KeyCombo),
    /// To a workspace, without following it.
    SendWindow(WindowId, u8),
    /// An action, with a button or the wheel of the mouse, there.
    Mouse {
        action: Action,
        at: Point,
        wheel: bool,
    },
    /// The button that holds a window was released, or the user changed their mind.
    Release {
        canceled: bool,
    },
    /// A key was pressed while the switcher of applications is open, or its own ones are
    /// released.
    Switch(Option<u8>),
    /// Something was done with the title bar of a window.
    Title(WindowId, TitleAction),
    /// The bar comes over the window that covers a monitor, or goes away again.
    Reveal {
        monitor: String,
        on: bool,
    },
    /// The size of the buttons that an application draws itself, in its corner.
    Buttons(WindowId, Size),
    /// The mouse entered another window.
    MouseOver(WindowId),
    /// A panel of ours has no use for the focus anymore.
    PanelClosed,
    /// Shows everything with another theme, or with the one of the configuration.
    TryTheme(Option<Theme>),
    /// The colors of the wallpaper.
    Wallpaper(Tints),
    Request(ipc::Request, Sender<ipc::Response>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleAction {
    Close,
    Minimize,
    FullScreen,
    /// As large as possible, or back.
    Zoom,
    /// The mouse takes the window from this point of the screen, until [`Event::Release`].
    Hold(Point),
    /// The same with its edges.
    Resize(Point),
    /// Opens its menu there.
    Menu(Point),
}

/// Hints only: they are delivered late, so the handler always checks the actual
/// state of the window before acting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    Foreground,
    /// Shown, uncloaked, restored or renamed: it may have become manageable.
    Appeared,
    /// Hidden or destroyed.
    Vanished,
    Cloaked,
    Minimized,
    Moved,
    DragStart,
    DragEnd,
}

static EVENTS: OnceLock<Sender<Event>> = OnceLock::new();

/// Sets where [`send`] delivers events. Later calls are ignored.
pub fn set_event_sink(sender: Sender<Event>) {
    let _ = EVENTS.set(sender);
}

/// Queues an event for the window manager. Callable from any hook or thread.
pub fn send(event: Event) {
    if let Some(sender) = EVENTS.get() {
        // Fails only while exiting, when nobody cares anymore.
        let _ = sender.send(event);
    }
}
