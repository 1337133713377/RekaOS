//! Safe wrappers around the Win32 calls that inspect and control other
//! applications' windows. None of them waits on the target application, except for
//! [`min_size`], which has a short timeout.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use reka_core::{Point, Rect, Size, WindowId};
use windows::core::{Error, Result, PWSTR};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
    DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CAPTION_COLOR, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_TEXT_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND,
    DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::SystemInformation::{GetTickCount, OSVERSIONINFOW};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, IsWindowEnabled, SendInput, INPUT, INPUT_MOUSE,
    LASTINPUTINFO, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::keyboard;

pub fn hwnd(id: WindowId) -> HWND {
    HWND(id.0 as usize as *mut c_void)
}

pub fn id(hwnd: HWND) -> WindowId {
    WindowId(hwnd.0 as usize as i64)
}

fn from_win32(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// How a window takes part in tiling, judging by its styles alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Invisible, part of the shell, or not a real window: hands off.
    Never,
    /// Tool palettes, overlays and such: only managed when a rule asks for it.
    Unlikely,
    /// Dialogs and windows that cannot be resized.
    Float,
    Tile,
}

/// Windows of the shell that look like normal ones.
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Shell_InputSwitchTopLevelWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Windows.UI.Core.CoreWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "XamlExplorerHostIslandWindow",
    "Windows.Internal.Shell.TabProxyWindow",
    "TaskListThumbnailWnd",
    "EdgeUiInputTopWndClass",
    "ApplicationManager_DesktopShellWindow",
    "Xaml_WindowedPopupClass",
    "tooltips_class32",
    // Menus, then the desktop itself.
    "#32768",
    "#32769",
];

/// Whether the window belongs to the desktop, the taskbar, the Start menu...
pub fn is_shell(id: WindowId) -> bool {
    SHELL_CLASSES.contains(&class_name(id).as_str())
}

/// Whether it is what gets the focus when there is no window: the desktop, or the taskbar.
pub fn is_desktop(id: WindowId) -> bool {
    ["Progman", "WorkerW", "#32769", "Shell_TrayWnd"].contains(&class_name(id).as_str())
}

/// Whether Reka itself created the window.
pub fn is_ours(id: WindowId) -> bool {
    pid(id) == own_pid()
}

/// Whether it is a part of our interface: message boxes of the system are not.
pub fn is_interface(id: WindowId) -> bool {
    is_ours(id) && class_name(id).starts_with("Reka")
}

pub fn classify(id: WindowId) -> Class {
    let h = hwnd(id);
    let style = style(id);
    let ex = ex_style(id);
    let rect = outer_rect(id).unwrap_or_default();
    // SAFETY: plain query on a handle that may be stale, which the API allows.
    let is_root = unsafe { GetAncestor(h, GA_ROOT) } == h;

    if !is_root
        || !is_visible(id)
        || is_minimized(id)
        || is_cloaked(id)
        || style & WS_CHILD.0 != 0
        || rect.w <= 0
        || rect.h <= 0
        || is_ours(id)
        || title(id).is_empty()
        || is_shell(id)
    {
        return Class::Never;
    }

    // Same criteria as the taskbar: unowned windows, unless they opt out.
    let app = ex & WS_EX_APPWINDOW.0 != 0;
    if !app && ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
        return Class::Unlikely;
    }
    let owned = owner(id).is_some();
    let has_caption = style & WS_CAPTION.0 == WS_CAPTION.0;
    if owned {
        return if app || has_caption { Class::Float } else { Class::Unlikely };
    }
    let resizable = style & WS_THICKFRAME.0 != 0;
    if resizable && ex & (WS_EX_TOPMOST.0 | WS_EX_DLGMODALFRAME.0) == 0 {
        Class::Tile
    } else {
        Class::Float
    }
}

// ----- Queries -----

fn style(id: WindowId) -> u32 {
    // SAFETY: plain query; returns 0 on a stale handle.
    unsafe { GetWindowLongW(hwnd(id), GWL_STYLE) as u32 }
}

fn ex_style(id: WindowId) -> u32 {
    // SAFETY: plain query; returns 0 on a stale handle.
    unsafe { GetWindowLongW(hwnd(id), GWL_EXSTYLE) as u32 }
}

pub fn is_topmost(id: WindowId) -> bool {
    ex_style(id) & WS_EX_TOPMOST.0 != 0
}

fn owner(id: WindowId) -> Option<WindowId> {
    // SAFETY: plain query; fails on a stale handle.
    let owner = unsafe { GetWindow(hwnd(id), GW_OWNER) }.ok()?;
    (!owner.is_invalid()).then(|| self::id(owner))
}

pub fn exists(id: WindowId) -> bool {
    // SAFETY: plain query.
    unsafe { IsWindow(Some(hwnd(id))) }.as_bool()
}

pub fn is_visible(id: WindowId) -> bool {
    // SAFETY: plain query.
    unsafe { IsWindowVisible(hwnd(id)) }.as_bool()
}

pub fn is_minimized(id: WindowId) -> bool {
    // SAFETY: plain query.
    unsafe { IsIconic(hwnd(id)) }.as_bool()
}

pub fn is_maximized(id: WindowId) -> bool {
    // SAFETY: plain query.
    unsafe { IsZoomed(hwnd(id)) }.as_bool()
}

/// Whether the system considers that the application stopped responding.
pub fn is_hung(id: WindowId) -> bool {
    // SAFETY: plain query.
    unsafe { IsHungAppWindow(hwnd(id)) }.as_bool()
}

/// Whether the user is moving or resizing the window, with the mouse or not.
pub fn is_being_dragged(id: WindowId) -> bool {
    let mut info =
        GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: `info` is writable and its size is set.
    let in_loop = unsafe {
        let thread = GetWindowThreadProcessId(hwnd(id), None);
        thread != 0
            && GetGUIThreadInfo(thread, &mut info).is_ok()
            && info.flags.contains(GUI_INMOVESIZE)
    };
    // Some applications move their window on their own.
    in_loop || mouse_button_down()
}

pub fn mouse_button_down() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .into_iter()
        // SAFETY: no preconditions. The sign bit tells whether the button is down.
        .any(|button| unsafe { GetAsyncKeyState(i32::from(button.0)) } < 0)
}

fn dwm_attribute<T: Copy + Default>(id: WindowId, attribute: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: `value` is writable and its exact size is given.
    unsafe {
        DwmGetWindowAttribute(hwnd(id), attribute, (&raw mut value).cast(), size_of::<T>() as u32)
    }
    .ok()?;
    Some(value)
}

/// Cloaked windows are composed but not displayed: other virtual desktops,
/// suspended UWP applications, and the windows we hide.
pub fn is_cloaked(id: WindowId) -> bool {
    dwm_attribute::<u32>(id, DWMWA_CLOAKED).is_some_and(|reason| reason != 0)
}

/// Window rectangle including the invisible resize borders.
pub fn outer_rect(id: WindowId) -> Option<Rect> {
    let mut r = RECT::default();
    // SAFETY: `r` is writable.
    unsafe { GetWindowRect(hwnd(id), &mut r) }.ok()?;
    Some(from_win32(r))
}

/// What the user sees of the window.
pub fn frame_rect(id: WindowId) -> Option<Rect> {
    dwm_attribute::<RECT>(id, DWMWA_EXTENDED_FRAME_BOUNDS)
        .map(from_win32)
        .filter(|r| r.w > 0 && r.h > 0)
        .or_else(|| outer_rect(id))
}

/// Thickness of the invisible borders around a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margins {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Margins {
    /// Only meaningful while the window is not moving, since the two rectangles
    /// cannot be read at the same instant.
    pub fn of(id: WindowId) -> Self {
        let (Some(outer), Some(frame)) = (outer_rect(id), frame_rect(id)) else {
            return Self::default();
        };
        let m = Self {
            left: frame.x - outer.x,
            top: frame.y - outer.y,
            right: outer.right() - frame.right(),
            bottom: outer.bottom() - frame.bottom(),
        };
        // About 7 pixels at 100 % scaling. Anything else is a transient state.
        let sane = [m.left, m.top, m.right, m.bottom].iter().all(|v| (0..=64).contains(v));
        if sane {
            m
        } else {
            Self::default()
        }
    }

    /// The same for a window that has something of ours above it, this high, which is a part of
    /// its visible frame.
    pub fn below(&self, height: i32) -> Self {
        Self { top: self.top - height, ..*self }
    }

    /// The whole window, from its visible frame.
    pub fn outer(&self, frame: Rect) -> Rect {
        Rect::new(
            frame.x - self.left,
            frame.y - self.top,
            frame.w + self.left + self.right,
            frame.h + self.top + self.bottom,
        )
    }

    fn visible_size(&self, outer: Size) -> Size {
        Size { w: outer.w - self.left - self.right, h: outer.h - self.top - self.bottom }
    }
}

/// How a window shows its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caption {
    /// It does not: a game for example.
    None,
    /// As the system does, on this many pixels from the top of its visible frame.
    Standard(i32),
    /// In its own way.
    Own,
}

pub fn caption(id: WindowId, scale: f64) -> Caption {
    let style = style(id);
    if style & WS_CAPTION.0 != WS_CAPTION.0 {
        return if style & WS_THICKFRAME.0 != 0 { Caption::Own } else { Caption::None };
    }
    let Some(frame) = frame_rect(id) else { return Caption::None };
    let mut corner = POINT::default();
    let mut info = TITLEBARINFO { cbSize: size_of::<TITLEBARINFO>() as u32, ..Default::default() };
    // SAFETY: both structures are writable, and the size of the second one is set.
    let has_info = unsafe {
        if !ClientToScreen(hwnd(id), &mut corner).as_bool() {
            return Caption::None;
        }
        GetTitleBarInfo(hwnd(id), &mut info).is_ok()
    };
    let least = (14.0 * scale) as i32;
    let top = corner.y - frame.y;
    if top < least {
        return Caption::Own;
    }
    // Old applications have a menu between the two.
    let bottom = info.rcTitleBar.bottom - frame.y;
    let is_sane = has_info && (least..=top).contains(&bottom);
    Caption::Standard(if is_sane { bottom } else { top })
}

/// Whether it can be minimized, and made larger.
pub fn abilities(id: WindowId) -> (bool, bool) {
    let style = style(id);
    let has = |flag: WINDOW_STYLE| style & flag.0 != 0;
    (has(WS_MINIMIZEBOX), has(WS_MAXIMIZEBOX) || has(WS_THICKFRAME))
}

/// Whether its edges can be pulled.
pub fn is_resizable(id: WindowId) -> bool {
    style(id) & WS_THICKFRAME.0 != 0
}

/// The size of the buttons that an application draws itself, in its top right corner, if it
/// says where they are. Asks the application, so this can take some time.
pub fn own_buttons(id: WindowId, scale: f64) -> Option<Size> {
    /// For each question. There are a lot of them.
    const PATIENCE_MS: u32 = 80;
    const MOST: i32 = 70;
    let frame = frame_rect(id)?;
    let step = (4.0 * scale).round().max(1.0) as i32;
    let is_button = |x: i32, y: i32| {
        let at = LPARAM(((y as u16 as u32) << 16 | x as u16 as u32) as i32 as isize);
        let mut result = 0;
        let flags = SMTO_ABORTIFHUNG;
        // SAFETY: `result` is writable, and there is no other pointer.
        let sent = unsafe {
            let result = Some(&raw mut result);
            SendMessageTimeoutW(hwnd(id), WM_NCHITTEST, WPARAM(0), at, flags, PATIENCE_MS, result)
        };
        sent.0 != 0 && matches!(result as u32, HTCLOSE | HTMAXBUTTON | HTMINBUTTON)
    };
    let y = frame.y + (12.0 * scale) as i32;
    let mut left = None;
    for n in 1..MOST {
        let x = frame.right() - n * step;
        if is_button(x, y) {
            left = Some(x);
        } else if left.is_some() || n > 5 {
            break;
        }
    }
    // The last place where there is a button, between one and another without it.
    let last = |mut on: i32, mut off: i32, is_on: &dyn Fn(i32) -> bool| {
        while (on - off).abs() > 1 {
            let middle = (on + off) / 2;
            *(if is_on(middle) { &mut on } else { &mut off }) = middle;
        }
        on
    };
    if let Some(left) = left {
        let below = (1..MOST).map(|n| y + n * step).find(|y| !is_button(left, *y))?;
        let bottom = last(below - step, below, &|y| is_button(left, y));
        let left = last(left, left - step, &|x| is_button(x, y));
        return Some(Size { w: frame.right() - left, h: bottom + 1 - frame.y });
    }
    // Drawn by the system, for an application that has something else next to them.
    let mut area = RECT::default();
    // SAFETY: `area` is writable, and has this size.
    let found = unsafe {
        DwmGetWindowAttribute(
            hwnd(id),
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&raw mut area).cast(),
            size_of::<RECT>() as u32,
        )
    };
    found.ok()?;
    let size = Size { w: area.right - area.left, h: area.bottom };
    let is_sane = |v: i32, least: f64, most: f64| (least..most).contains(&(f64::from(v) / scale));
    (is_sane(size.w, 80.0, 220.0) && is_sane(size.h, 18.0, 64.0)).then_some(size)
}

pub fn title(id: WindowId) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: the buffer length is passed along. For another process' window this
    // reads a copy kept by the system, without sending any message.
    let len = unsafe { GetWindowTextW(hwnd(id), &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

pub fn class_name(id: WindowId) -> String {
    let mut buffer = [0u16; 257];
    // SAFETY: the buffer length is passed along.
    let len = unsafe { GetClassNameW(hwnd(id), &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn own_pid() -> u32 {
    // SAFETY: no preconditions.
    unsafe { GetCurrentProcessId() }
}

/// Zero for a stale handle.
pub fn pid(id: WindowId) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is writable.
    unsafe { GetWindowThreadProcessId(hwnd(id), Some(&mut pid)) };
    pid
}

/// Runs a query on a process.
fn with_process<T>(pid: u32, query: impl FnOnce(HANDLE) -> Result<T>) -> Result<T> {
    // SAFETY: the handle is closed below, whatever the query returns, and the query
    // cannot keep it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let result = query(process);
        let _ = CloseHandle(process);
        result
    }
}

/// File name of the executable owning the window, or an empty string.
pub fn exe_name(id: WindowId) -> String {
    exe_path(id).rsplit(['\\', '/']).next().unwrap_or_default().to_owned()
}

/// Of the program that owns the window. Empty if it cannot be known.
pub fn exe_path(id: WindowId) -> String {
    path_of(pid(id)).unwrap_or_default()
}

/// Of the program that a process runs.
pub fn path_of(pid: u32) -> Option<String> {
    let path = with_process(pid, |process| {
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let text = PWSTR(buffer.as_mut_ptr());
        // SAFETY: `len` holds the capacity of the buffer, then the length written.
        unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, text, &mut len) }?;
        Ok(String::from_utf16_lossy(&buffer[..len as usize]))
    });
    path.ok()
}

/// What the shell gives the icon of the window for: its program, or its application when
/// many of them live in the same program.
pub fn program(id: WindowId) -> String {
    let path = exe_path(id);
    if !path.ends_with(r"\ApplicationFrameHost.exe") {
        return path;
    }
    application(id).map_or(path, |id| format!(r"shell:AppsFolder\{id}"))
}

/// Identifier of the application, for those that come from the store.
fn application(id: WindowId) -> Option<String> {
    // SAFETY: the window is only checked by the system. The text is copied before the
    // memory that it was given with is released.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd(id)).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok()?;
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        copy.filter(|text| !text.is_empty())
    }
}

/// When the process owning the window started. Together with its identifier, which
/// the system reuses, this designates one process forever.
pub fn process_start(id: WindowId) -> Option<u64> {
    let start = with_process(pid(id), |process| {
        let mut times = [FILETIME::default(); 4];
        let [start, exit, kernel, user] = &mut times;
        // SAFETY: every output is writable.
        unsafe { GetProcessTimes(process, start, exit, kernel, user) }?;
        Ok(u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime))
    });
    start.ok()
}

/// Smallest visible size the application accepts for its window.
pub fn min_size(id: WindowId, margins: &Margins) -> Size {
    let mut info = MINMAXINFO::default();
    // SAFETY: the system marshals this message between processes, both ways.
    // SMTO_ABORTIFHUNG and the timeout bound the wait.
    let replied = unsafe {
        SendMessageTimeoutW(
            hwnd(id),
            WM_GETMINMAXINFO,
            WPARAM(0),
            LPARAM(&raw mut info as isize),
            SMTO_ABORTIFHUNG,
            100,
            None,
        )
    };
    let min = info.ptMinTrackSize;
    // Implausible values come from applications that do not fill the structure.
    if replied.0 == 0 || !(0..=10_000).contains(&min.x) || !(0..=10_000).contains(&min.y) {
        return Size { w: 1, h: 1 };
    }
    let size = margins.visible_size(Size { w: min.x, h: min.y });
    Size { w: size.w.max(1), h: size.h.max(1) }
}

/// Whether we may move the window. Windows refuses when it belongs to a program
/// running as administrator and we do not.
pub fn is_controllable(id: WindowId) -> bool {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // SAFETY: changes nothing; only the permission check matters.
    let result = unsafe { SetWindowPos(hwnd(id), None, 0, 0, 0, 0, flags) };
    !matches!(result, Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult())
}

// ----- Commands -----

const MOVE_FLAGS: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(
    SWP_NOZORDER.0 | SWP_NOOWNERZORDER.0 | SWP_NOACTIVATE.0 | SWP_ASYNCWINDOWPOS.0,
);

/// Moves the window so that its visible frame covers `frame`.
pub fn place(id: WindowId, frame: Rect, margins: &Margins) -> Result<()> {
    set_outer_rect(id, margins.outer(frame))
}

/// The same for a window that is higher than the screens, because its top must not be seen.
/// They cannot be that high usually.
pub fn place_whole(id: WindowId, frame: Rect, margins: &Margins) -> Result<()> {
    let r = margins.outer(frame);
    // The limit comes with the message that this avoids.
    let flags = MOVE_FLAGS | SWP_NOSENDCHANGING;
    // SAFETY: no pointers involved; a stale handle is an error.
    unsafe { SetWindowPos(hwnd(id), None, r.x, r.y, r.w, r.h, flags) }
}

pub fn set_outer_rect(id: WindowId, r: Rect) -> Result<()> {
    // SAFETY: no pointers involved; a stale handle is an error.
    unsafe { SetWindowPos(hwnd(id), None, r.x, r.y, r.w, r.h, MOVE_FLAGS) }
}

/// Moves the visible frame without resizing: cheap enough for animations.
pub fn slide(id: WindowId, frame: Rect, margins: &Margins) -> Result<()> {
    let r = margins.outer(frame);
    move_outer_to(id, Point { x: r.x, y: r.y })
}

pub fn move_outer_to(id: WindowId, p: Point) -> Result<()> {
    // SAFETY: no pointers involved; a stale handle is an error.
    unsafe { SetWindowPos(hwnd(id), None, p.x, p.y, 0, 0, MOVE_FLAGS | SWP_NOSIZE) }
}

/// Position the window returns to when it is not maximized or minimized.
pub fn normal_rect(id: WindowId) -> Option<Rect> {
    if !is_maximized(id) && !is_minimized(id) {
        return outer_rect(id);
    }
    let mut placement =
        WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY: `placement` is writable and its length is set.
    unsafe { GetWindowPlacement(hwnd(id), &mut placement) }.ok()?;
    Some(from_win32(placement.rcNormalPosition))
}

/// Brings a minimized window back.
pub fn restore(id: WindowId) {
    // SAFETY: no pointers involved, and does not wait for the application.
    let _ = unsafe { ShowWindowAsync(hwnd(id), SW_RESTORE) };
}

/// Leaves the maximized state without activating the window.
pub fn unmaximize(id: WindowId) {
    // SAFETY: no pointers involved, and does not wait for the application.
    let _ = unsafe { ShowWindowAsync(hwnd(id), SW_SHOWNOACTIVATE) };
}

pub fn minimize(id: WindowId) {
    // SAFETY: no pointers involved, and does not wait for the application.
    let _ = unsafe { ShowWindowAsync(hwnd(id), SW_MINIMIZE) };
}

pub fn maximize(id: WindowId) {
    // SAFETY: no pointers involved, and does not wait for the application.
    let _ = unsafe { ShowWindowAsync(hwnd(id), SW_MAXIMIZE) };
}

/// Asks the window to close, as its close button does.
pub fn close(id: WindowId) -> Result<()> {
    // SAFETY: no pointers involved.
    unsafe { PostMessageW(Some(hwnd(id)), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)) }
}

pub fn foreground() -> Option<WindowId> {
    // SAFETY: no preconditions.
    let h = unsafe { GetForegroundWindow() };
    (!h.is_invalid()).then(|| id(h))
}

/// Gives the keyboard to a window, or to its open modal dialog.
pub fn focus(id: WindowId) -> bool {
    let mut h = hwnd(id);
    // SAFETY: plain queries.
    unsafe {
        if !IsWindowEnabled(h).as_bool() {
            h = GetLastActivePopup(h);
        }
    }
    set_foreground(h)
}

/// Takes the keyboard away from every application.
pub fn focus_desktop() -> bool {
    // SAFETY: no preconditions.
    let shell = unsafe { GetShellWindow() };
    if shell.is_invalid() {
        // SAFETY: no preconditions.
        set_foreground(unsafe { GetDesktopWindow() })
    } else {
        set_foreground(shell)
    }
}

/// Returns at the next refresh of the screen.
pub fn wait_for_frame() {
    let start = Instant::now();
    // SAFETY: no preconditions.
    let synced = unsafe { DwmFlush() }.is_ok();
    if !synced || start.elapsed() < Duration::from_millis(1) {
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// When we last sent an input, on the clock of the system.
static INJECTED: AtomicU32 = AtomicU32::new(0);

/// Whether somebody may have chosen a window since then, from the keyboard for `chord`, and
/// in any way for `any`.
pub struct Chosen {
    pub chord: bool,
    pub any: bool,
}

pub fn chosen_since(when: Instant) -> Chosen {
    /// The clock of the inputs is not precise.
    const TICK: u32 = 32;
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `last` is writable, and its size is given.
    let (known, now) = unsafe { (GetLastInputInfo(&mut last).as_bool(), GetTickCount()) };
    let is_later = |time: u32| {
        let age = now.wrapping_sub(time).saturating_add(TICK);
        when.elapsed() > Duration::from_millis(age.into())
    };
    let (chord, key) = keyboard::last_times();
    let chord = is_later(chord);
    // Ours, or the last key of the shortcut that closed a window.
    let is_harmless = |time: u32| last.dwTime.wrapping_sub(time) <= TICK;
    let harmless = is_harmless(INJECTED.load(Ordering::Relaxed)) || is_harmless(key);
    Chosen { chord, any: chord || !known || !harmless && is_later(last.dwTime) }
}

fn set_foreground(h: HWND) -> bool {
    // Windows only lets the process that received the last input change the foreground
    // window. An empty mouse event makes us that process, and does nothing else, unless a
    // key is pressed or released right after it.
    const ATTEMPTS: usize = 3;
    // SAFETY: the input is fully initialized and its size is given.
    let attempt = || unsafe {
        let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
        INJECTED.store(GetTickCount(), Ordering::Relaxed);
        SendInput(&[nothing], size_of::<INPUT>() as i32);
        SetForegroundWindow(h).as_bool()
    };
    // SAFETY: no preconditions.
    let before = unsafe { GetForegroundWindow() };
    before == h || {
        let done = (0..ATTEMPTS).any(|_| attempt());
        let (h, before) = (id(h), id(before));
        log::debug!("asked for the foreground: {h:?} instead of {before:?}, granted: {done}");
        done
    }
}

/// Puts a window above the other normal ones without giving it the focus.
pub fn raise(id: WindowId) {
    if is_topmost(id) {
        return;
    }
    log::trace!("raising {id:?}");
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    for level in [HWND_TOPMOST, HWND_NOTOPMOST] {
        // SAFETY: no pointers involved. Going through the topmost level and back is
        // the way to raise a window that is not active.
        let _ = unsafe { SetWindowPos(hwnd(id), Some(level), 0, 0, 0, 0, flags) };
    }
}

/// Puts a window in front of all the others, without giving it the focus.
pub fn put_first(id: WindowId) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    // SAFETY: no pointers involved; a stale handle is an error.
    let _ = unsafe { SetWindowPos(hwnd(id), Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
}

/// Puts a window right behind another one, without giving it the focus.
pub fn put_below(id: WindowId, other: WindowId) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    // SAFETY: no pointers involved; a stale handle is an error.
    let _ = unsafe { SetWindowPos(hwnd(id), Some(hwnd(other)), 0, 0, 0, 0, flags) };
}

pub fn cursor() -> Point {
    let mut p = POINT::default();
    // SAFETY: `p` is writable. On failure, it stays at the origin.
    let _ = unsafe { GetCursorPos(&mut p) };
    Point { x: p.x, y: p.y }
}

/// Top-level window under a point.
pub fn at(p: Point) -> Option<WindowId> {
    // SAFETY: plain queries.
    let root = unsafe { GetAncestor(WindowFromPoint(POINT { x: p.x, y: p.y }), GA_ROOT) };
    (!root.is_invalid()).then(|| id(root))
}

fn set_dwm_attribute(id: WindowId, attribute: DWMWINDOWATTRIBUTE, value: u32) -> Result<()> {
    // SAFETY: only for attributes of this size, which is given.
    unsafe {
        DwmSetWindowAttribute(
            hwnd(id),
            attribute,
            (&raw const value).cast(),
            size_of::<u32>() as u32,
        )
    }
}

/// Color of the thin line that the system draws around windows, as `0x00BBGGRR`. Fails
/// before Windows 11.
pub fn set_border(id: WindowId, colorref: u32) -> Result<()> {
    set_dwm_attribute(id, DWMWA_BORDER_COLOR, colorref)
}

/// Color of the title bar that the system draws, and of the text there. The same.
pub fn set_caption(id: WindowId, colorref: u32) -> Result<()> {
    set_dwm_attribute(id, DWMWA_CAPTION_COLOR, colorref)?;
    set_dwm_attribute(id, DWMWA_TEXT_COLOR, colorref)
}

/// Looks like it would without us.
pub fn undress(id: WindowId) {
    let _ = set_border(id, DEFAULT_COLOR);
    let _ = set_caption(id, DEFAULT_COLOR);
    let _ = set_square(id, false);
}

/// `DWMWA_COLOR_DEFAULT`: the color that a window would have without us.
pub const DEFAULT_COLOR: u32 = 0xFFFF_FFFF;
/// `DWMWA_COLOR_NONE`.
pub const NO_BORDER: u32 = 0xFFFF_FFFE;

/// Whether the corners of the window are square, or left to the system. Fails before
/// Windows 11, where they always are.
pub fn set_square(id: WindowId, square: bool) -> Result<()> {
    let preference = if square { DWMWCP_DONOTROUND } else { DWMWCP_DEFAULT };
    set_dwm_attribute(id, DWMWA_WINDOW_CORNER_PREFERENCE, preference.0 as u32)
}

/// Radius of the corners that the system gives to windows, in logical pixels.
pub fn corner_radius() -> u16 {
    static RADIUS: OnceLock<u16> = OnceLock::new();
    *RADIUS.get_or_init(|| {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `version` is writable and its size is set. Always succeeds.
        let _ = unsafe { RtlGetVersion(&mut version) };
        // The first version of Windows 11.
        if version.dwBuildNumber >= 22000 {
            8
        } else {
            0
        }
    })
}

/// Every top-level window, frontmost first.
pub fn all() -> Vec<WindowId> {
    unsafe extern "system" fn visit(h: HWND, list: LPARAM) -> windows::core::BOOL {
        // SAFETY: `list` is the vector given to `EnumWindows` below, which is
        // synchronous, so it is alive and not aliased.
        let list = unsafe { &mut *(list.0 as *mut Vec<WindowId>) };
        list.push(id(h));
        true.into()
    }
    let mut list: Vec<WindowId> = Vec::new();
    // SAFETY: see `visit`.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut list as isize)) };
    list
}

/// The last Win32 error, for calls that do not return one.
pub fn last_error() -> Error {
    Error::from_thread()
}
