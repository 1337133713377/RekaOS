//! Receives notifications from the system: window events and display changes.

use std::sync::OnceLock;

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use reka_core::Action;

use crate::ui::borders;
use crate::{send, window, Event, WindowEvent};

/// Broadcast when the taskbar is created.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

/// Thread running [`listen`], for [`stop`].
static LISTENER: OnceLock<u32> = OnceLock::new();

/// Subscribes the current thread to notifications. It must then call
/// [`pump_messages`].
pub fn listen() -> Result<()> {
    // SAFETY: no preconditions.
    let _ = LISTENER.set(unsafe { GetCurrentThreadId() });
    create_window()?;
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_REORDER),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    for (first, last) in ranges {
        // SAFETY: `on_event` stays valid for the whole program, and is called on this
        // thread while it pumps messages.
        let hook = unsafe {
            SetWinEventHook(
                first,
                last,
                None,
                Some(on_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            return Err(window::last_error());
        }
    }
    Ok(())
}

/// Runs until the thread is asked to quit.
pub fn pump_messages() {
    let mut message = MSG::default();
    // SAFETY: `message` is writable. The result is 0 on WM_QUIT and -1 on error.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
}

/// Ends the listening thread.
pub fn stop() {
    if let Some(thread) = LISTENER.get() {
        // SAFETY: no pointers involved.
        let _ = unsafe { PostThreadMessageW(*thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    event: u32,
    h: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // Windows changed places in front of each other, according to their parent.
    if event == EVENT_OBJECT_REORDER {
        // SAFETY: no preconditions.
        if h == unsafe { GetDesktopWindow() } {
            borders::restack();
        }
        return;
    }
    // Controls, cursors and carets send the same events as windows.
    if h.is_invalid() || object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    let event = match event {
        EVENT_SYSTEM_FOREGROUND => {
            borders::restack();
            WindowEvent::Foreground
        }
        EVENT_SYSTEM_MOVESIZESTART => WindowEvent::DragStart,
        EVENT_SYSTEM_MOVESIZEEND => WindowEvent::DragEnd,
        EVENT_SYSTEM_MINIMIZESTART => WindowEvent::Minimized,
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE => WindowEvent::Vanished,
        EVENT_OBJECT_CLOAKED => WindowEvent::Cloaked,
        EVENT_OBJECT_LOCATIONCHANGE => WindowEvent::Moved,
        EVENT_SYSTEM_MINIMIZEEND
        | EVENT_OBJECT_SHOW
        | EVENT_OBJECT_UNCLOAKED
        | EVENT_OBJECT_NAMECHANGE => WindowEvent::Appeared,
        _ => return,
    };
    // Child windows are never managed. A destroyed window has no ancestor anymore, so
    // let those through; they are cheap to look up.
    // SAFETY: plain query on a handle that may be stale, which the API allows.
    if event != WindowEvent::Vanished && unsafe { GetAncestor(h, GA_ROOT) } != h {
        return;
    }
    send(Event::Window(event, window::id(h)));
}

/// A hidden top-level window. Message-only windows do not receive broadcasts.
fn create_window() -> Result<()> {
    let class = w!("RekaListener");
    // SAFETY: the class and the procedure live as long as the program.
    unsafe {
        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let instance = GetModuleHandleW(None)?.into();
        let description = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&description) == 0 {
            return Err(window::last_error());
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Reka"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
    }
    Ok(())
}

unsafe extern "system" fn on_message(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_DISPLAYCHANGE | WM_DPICHANGED => send(Event::DisplaysChanged),
        WM_SETTINGCHANGE if w.0 as u32 == SPI_SETWORKAREA.0 => send(Event::DisplaysChanged),
        // `taskkill` without /F asks nicely.
        WM_CLOSE => {
            send(Event::Action(Action::Quit));
            return LRESULT(0);
        }
        m if Some(&m) == TASKBAR_CREATED.get() => send(Event::ExplorerRestarted),
        _ => {}
    }
    // SAFETY: the arguments are the ones we received.
    unsafe { DefWindowProcW(h, message, w, l) }
}
