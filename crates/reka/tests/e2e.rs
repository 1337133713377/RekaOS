//! Drives the real `reka.exe` with real windows.
//!
//! Needs a desktop, which the usual Windows CI machines have. Everything runs in a
//! single process and in order, because there can only be one window manager at a
//! time: `cargo test` must not run other tests that open windows meanwhile.

#![cfg(windows)]

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reka::appearance;
use reka::ipc::{self, Request, Response, Topic};
use reka::monitors;
use reka::ui::audio::{self, Audio};
use reka::wallpaper;
use reka::window::{self, Class};
use reka_core::config::DEFAULT_TOML;
use reka_core::controls::step_volume;
use reka_core::theme::{Around, Palette, Theme};
use reka_core::{Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::{s, w, Interface, HSTRING, PCWSTR};
use windows::Wdk::Foundation::{NtQueryObject, OBJECT_INFORMATION_CLASS};
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Wdk::System::Threading::{
    NtQueryInformationProcess, NtQueryInformationThread, ThreadQuerySetWin32StartAddress,
    PROCESSINFOCLASS,
};
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, LocalFree, DUPLICATE_SAME_ACCESS, FILETIME, HANDLE, HLOCAL,
    LPARAM, RECT, UNICODE_STRING, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Security::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::ProcessStatus::{
    GetMappedFileNameW, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::{
    SYSTEM_PROCESS_INFORMATION, SYSTEM_THREAD_INFORMATION,
};
use windows::Win32::UI::Accessibility::NotifyWinEvent;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    IShellLinkW, SHAppBarMessage, ShellLink, ABM_GETSTATE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::*;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Between tiles and around them, borders included.
const GAP: i32 = 10;
const BORDER: i32 = 3;

/// Only touches our own windows, whatever else is open on the machine: tiles are
/// named T1, T2... and floating windows F1, F2... Each monitor starts with a workspace,
/// so the tests that need a hidden one use larger numbers.
const CONFIG: &str = r##"
version = 4
mod = "super"
hide-taskbar = false
[dock]
enabled = false
[windows]
title-bars = false
shadows = false
[layout]
gaps-inner = 4
gaps-outer = 7
[border]
enabled = true
width = 3
[animations]
duration-ms = 100
[bar]
enabled = false
[[rules]]
title = ''
mode = "ignore"
[[rules]]
title = '^T\d+$'
mode = "tile"
[[rules]]
title = '^F\d+$'
mode = "float"
[binds]
"Mod+Left" = "focus-left"
"Mod+Right" = "focus-right"
"Mod+Shift+5" = "move-to-workspace 5"
"Mod+B" = "toggle-bar"
"Mod+F1" = "show-binds"
"Mod+D" = "show-launcher"
"Mod+O" = "show-overview"
"Mod+MouseLeft" = "mouse-move"
"Mod+MouseRight" = "mouse-resize"
"Mod+MouseMiddle" = "toggle-floating"
"Mod+WheelUp" = "focus-workspace 1"
"Mod+WheelDown" = "focus-workspace 5"
"Mod+Shift+WheelUp" = "focus-left"
"##;

fn wait<T>(what: &str, mut attempt: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(value) = attempt() {
            return value;
        }
        assert!(Instant::now() < deadline, "timeout: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    wait(what, || condition().then_some(()));
}

/// The same, saying what was found instead.
fn wait_equal<T: PartialEq + std::fmt::Debug>(what: &str, read: impl Fn() -> T, wanted: T) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while read() != wanted {
        assert!(Instant::now() < deadline, "timeout: {what}: {:?} is not {wanted:?}", read());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether something happens within two seconds, for what may have to be done again.
fn soon(mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !condition() {
        if start.elapsed() > Duration::from_secs(2) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// Checks that something stays true, for behaviors that could go wrong late.
fn stays(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        assert!(condition(), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The programs that were built with the tests, or copies of them in another directory.
fn program(name: &str) -> PathBuf {
    let built = Path::new(env!("CARGO_BIN_EXE_reka")).with_file_name(format!("{name}.exe"));
    match (std::env::var_os("REKA_PROGRAMS"), built.file_name()) {
        (Some(directory), Some(file)) => Path::new(&directory).join(file),
        _ => built,
    }
}

fn testwin() -> PathBuf {
    // The place of the test binary itself depends on the version of cargo.
    let path = program("reka").with_file_name("examples").join("testwin.exe");
    assert!(path.exists(), "run `cargo build -p reka --example testwin` first");
    path
}

/// A test window, closed on drop.
struct Window {
    process: Child,
    id: WindowId,
}

impl Window {
    fn open(title: &str, rect: Rect, options: &[&str]) -> Self {
        Self::of(&testwin(), title, rect, options)
    }

    /// Of a copy of the test program.
    fn of(program: &Path, title: &str, rect: Rect, options: &[&str]) -> Self {
        let numbers = [rect.x, rect.y, rect.w, rect.h].map(|n| n.to_string());
        let mut process =
            Command::new(program).arg(title).args(numbers).args(options).spawn().unwrap();
        let id = wait(title, || {
            assert!(process.try_wait().unwrap().is_none(), "{title} died");
            window::all().into_iter().find(|id| {
                window::pid(*id) == process.id()
                    && window::title(*id) == title
                    && window::is_visible(*id)
            })
        });
        Self { process, id }
    }

    fn tile(n: i32) -> Self {
        let offset = n * 30;
        let rect = Rect::new(100 + offset, 100 + offset, 400, 300);
        Self::open(&format!("T{n}"), rect, &[]).focused()
    }

    /// Windows gives the focus to what the user launches, but not always to what a
    /// background program like this one does.
    fn focused(self) -> Self {
        let granted = window::foreground() == Some(self.id);
        eprintln!("{} opened, focused by the system: {granted}", window::title(self.id));
        wait_until("the new window to get the focus", || window::focus(self.id));
        self
    }

    fn frame(&self) -> Rect {
        window::frame_rect(self.id).unwrap()
    }

    /// Closes it the way a user does.
    fn close(mut self) {
        window::close(self.id).unwrap();
        wait_until("the window to close", || self.process.try_wait().unwrap().is_some());
    }

    /// Its application crashes.
    fn kill(self) {}
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Reka {
    process: OwnedHandle,
    dir: PathBuf,
    _alone: MutexGuard<'static, ()>,
}

impl Reka {
    fn start(name: &str) -> Self {
        Self::start_with_config(name, CONFIG)
    }

    fn start_with_config(name: &str, config: &str) -> Self {
        Self::start_with(name, config, |dir| {
            Self::command(program("reka"), dir).spawn().unwrap().into()
        })
    }

    fn start_with(name: &str, config: &str, spawn: impl FnOnce(&Path) -> OwnedHandle) -> Self {
        let alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("reka-e2e-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), config).unwrap();
        // In a corner, away from windows: for Wine, the ones that slide under the mouse
        // move it, as if the user did.
        let corner = monitors::list()[0].bounds;
        // SAFETY: no pointers involved.
        let _ = unsafe { SetCursorPos(corner.right() - 1, corner.bottom() - 1) };
        let reka = Self { process: spawn(&dir), dir, _alone: alone };
        wait_until("reka to answer", || reka.ctl(&["get", "version"]).status.success());
        reka
    }

    fn has_exited(&self) -> bool {
        // SAFETY: the handle is open for as long as `self`.
        unsafe { WaitForSingleObject(HANDLE(self.process.as_raw_handle()), 0) == WAIT_OBJECT_0 }
    }

    fn kill(&self) {
        // SAFETY: same as above. Fails if it has already exited, which is fine.
        let _ = unsafe { TerminateProcess(HANDLE(self.process.as_raw_handle()), 1) };
        wait_until("reka to die", || self.has_exited());
    }

    fn command(exe: PathBuf, dir: &Path) -> Command {
        let mut command = Command::new(exe);
        command
            .env("LOCALAPPDATA", dir)
            .env("REKA_CONFIG", dir.join("config.toml"))
            .env("REKA_LOG", std::env::var("REKA_LOG").unwrap_or("debug".into()));
        command
    }

    fn usage(&self) -> Usage {
        let process = HANDLE(self.process.as_raw_handle());
        let mut handles = 0;
        let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&memory) as u32;
        // SAFETY: the handle is open, and the pointers are writable. The size tells which of
        // the two structures this is.
        unsafe {
            GetProcessHandleCount(process, &mut handles).unwrap();
            GetProcessMemoryInfo(process, (&raw mut memory).cast(), size).unwrap();
            let idle = waits(GetProcessId(process)).get("wait 15").copied().unwrap_or_default();
            Usage {
                handles,
                idle: idle as u32,
                gdi: GetGuiResources(process, GR_GDIOBJECTS),
                user: GetGuiResources(process, GR_USEROBJECTS),
                memory: memory.PrivateUsage,
            }
        }
    }

    /// In percents of one processor, during this time.
    fn cpu_usage(&self, time: Duration) -> f64 {
        let used = || {
            let mut times = [FILETIME::default(); 4];
            let [created, ended, kernel, user] = &mut times;
            let process = HANDLE(self.process.as_raw_handle());
            // SAFETY: the handle is open, and the pointers are writable.
            unsafe { GetProcessTimes(process, created, ended, kernel, user) }.unwrap();
            let ticks =
                |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
            (ticks(*kernel) + ticks(*user)) as f64 / 1e7
        };
        let (before, start) = (used(), Instant::now());
        std::thread::sleep(time);
        (used() - before) / start.elapsed().as_secs_f64() * 100.0
    }

    fn ctl(&self, args: &[&str]) -> Output {
        Self::command(program("rekactl"), &self.dir).args(args).output().unwrap()
    }

    fn run(&self, action: &str) {
        let out = self.ctl(&action.split(' ').collect::<Vec<_>>());
        assert!(out.status.success(), "{action}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// What `rekactl get` prints, without the time it takes to start.
    fn get(&self, topic: &str) -> Value {
        let topic: Topic = serde_json::from_value(topic.into()).unwrap();
        match ipc::request(&Request::Get(topic)) {
            Ok(Response::Ok(value)) => value,
            other => panic!("{topic:?}: {other:?}\n{}", self.log()),
        }
    }

    fn state(&self, w: &Window) -> Option<Value> {
        let all = self.get("windows");
        all.as_array().unwrap().iter().find(|s| s["id"] == w.id.0).cloned()
    }

    /// Where Reka wants the window. Minimized and unmanaged windows have no place.
    fn rect(&self, w: &Window) -> Option<Rect> {
        serde_json::from_value(self.state(w)?["rect"].clone()).unwrap()
    }

    fn monitor(&self) -> (Rect, Rect) {
        self.monitors()[0]
    }

    fn workspace(&self) -> i64 {
        let all = self.get("workspaces");
        let focused = all.as_array().unwrap().iter().find(|w| w["focused"] == true);
        focused.unwrap()["id"].as_i64().unwrap()
    }

    /// Waits until the window really is where Reka says it is.
    fn wait_in_place(&self, w: &Window) -> Rect {
        let mut last = (Rect::default(), None);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            last = (w.frame(), self.rect(w));
            if Some(last.0) == last.1 && self.on_screen(w) {
                return last.0;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "{} is at {:?} instead of {:?}\n{}",
            window::title(w.id),
            last.0,
            last.1,
            self.log()
        );
    }

    /// Bounds and work area of every monitor, the main one first.
    fn monitors(&self) -> Vec<(Rect, Rect)> {
        let all = self.get("monitors");
        let rect = |m: &Value, key: &str| serde_json::from_value(m[key].clone()).unwrap();
        all.as_array().unwrap().iter().map(|m| (rect(m, "bounds"), rect(m, "work_area"))).collect()
    }

    fn on_screen(&self, w: &Window) -> bool {
        let frame = w.frame();
        !window::is_cloaked(w.id) && self.monitors().iter().any(|(b, _)| frame.intersects(b))
    }

    /// For good: before that, it may slide out of the screen.
    fn wait_hidden(&self, w: &Window) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let state = || (w.frame(), window::is_cloaked(w.id));
        loop {
            let before = state();
            std::thread::sleep(Duration::from_millis(50));
            if !self.on_screen(w) && state() == before {
                return;
            }
            if Instant::now() > deadline {
                panic!("{} is still at {:?}\n{}", window::title(w.id), w.frame(), self.log());
            }
        }
    }

    /// Waits until both the system and Reka give the focus to the window.
    fn wait_focus(&self, w: &Window) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let known = || self.state(w).is_some_and(|s| s["focused"] == true);
        while window::foreground() != Some(w.id) || !known() {
            if Instant::now() > deadline {
                panic!(
                    "{:?} has the focus instead of {:?} (for Reka: {})\n{}",
                    window::foreground().map(|id| (window::title(id), window::class_name(id))),
                    window::title(w.id),
                    known(),
                    self.log()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("reka").join("reka.log")).unwrap_or_default()
    }

    fn configure(&self, text: &str) {
        std::fs::write(self.dir.join("config.toml"), text).unwrap();
        self.run("reload-config");
    }

    fn quit(self) {
        self.run("quit");
        wait_until("reka to exit", || self.has_exited());
        let is_there = |file| self.dir.join("reka").join(file).exists();
        for file in ["session.json", "bars.json"] {
            assert!(!is_there(file), "{file} is still there");
        }
        // The watchdog makes sure that the taskbar is back.
        wait_until("the watchdog to end its work", || !is_there("taskbar.json"));
    }
}

impl Drop for Reka {
    fn drop(&mut self) {
        eprintln!("----- reka.log -----\n{}", self.log());
        self.kill();
        // Let the watchdog finish before the next test.
        std::thread::sleep(Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn show(w: &Window, command: SHOW_WINDOW_CMD) {
    // SAFETY: no pointers involved.
    let _ = unsafe { ShowWindow(window::hwnd(w.id), command) };
}

/// Types on the keyboard, whatever its layout.
fn type_text(text: &str) {
    for unit in text.encode_utf16() {
        for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
            let ki = KEYBDINPUT { wScan: unit, dwFlags: flags, ..Default::default() };
            let input = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } };
            // SAFETY: the input is fully initialized and its size is given.
            assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Presses keys together, then releases them.
fn press(keys: &[VIRTUAL_KEY]) {
    let input = |key: &VIRTUAL_KEY, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: *key, dwFlags: flags, ..Default::default() } },
    };
    let down = keys.iter().map(|k| input(k, KEYBD_EVENT_FLAGS(0)));
    let up = keys.iter().rev().map(|k| input(k, KEYEVENTF_KEYUP));
    for event in down.chain(up) {
        // SAFETY: the input is fully initialized and its size is given.
        unsafe { SendInput(&[event], size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn tiles_scrolls_and_focuses() {
    let reka = Reka::start("tiles");
    let (_, work) = reka.monitor();
    let width = (work.w - 3 * GAP) / 2;

    let a = Window::tile(1);
    let left = reka.wait_in_place(&a);
    assert_eq!(left, Rect::new(work.x + GAP, work.y + GAP, width, work.h - 2 * GAP));
    let b = Window::tile(2);
    assert_eq!(reka.wait_in_place(&b).x, left.right() + GAP);
    assert_eq!(reka.wait_in_place(&a), left);
    reka.wait_focus(&b);

    // A third column scrolls the first one away.
    let c = Window::tile(3);
    reka.wait_in_place(&c);
    assert_eq!(reka.wait_in_place(&b), left);
    reka.wait_hidden(&a);
    reka.wait_focus(&c);

    reka.run("focus-left");
    reka.wait_focus(&b);
    reka.run("focus-left");
    reka.wait_focus(&a);
    assert_eq!(reka.wait_in_place(&a), left);
    reka.wait_hidden(&c);

    // Closing a window moves the focus and closes the gap.
    a.close();
    reka.wait_focus(&b);
    assert_eq!(reka.wait_in_place(&b), left);
    reka.wait_in_place(&c);

    // A crash is handled just the same.
    let d = Window::tile(4);
    reka.wait_in_place(&d);
    d.kill();
    reka.wait_focus(&b);
    assert_eq!(reka.wait_in_place(&b), left);

    // Same windows in the other layouts.
    reka.run("toggle-layout");
    reka.wait_in_place(&b);
    let right = reka.wait_in_place(&c);
    assert_eq!(right.right(), work.right() - GAP);
    reka.run("toggle-layout");
    let (large, stack) = (reka.wait_in_place(&b), reka.wait_in_place(&c));
    assert_eq!((large.x, large.y, large.h), (left.x, left.y, left.h));
    assert_eq!((stack.x, stack.right()), (large.right() + GAP, work.right() - GAP));
    assert!(large.w > stack.w, "{large:?} {stack:?}");
    reka.run("toggle-split");
    let (large, stack) = (reka.wait_in_place(&b), reka.wait_in_place(&c));
    assert_eq!((stack.x, stack.w, stack.y), (large.x, large.w, large.bottom() + GAP));
    assert!(large.h > stack.h, "{large:?} {stack:?}");
    reka.quit();
}

#[test]
fn workspaces_hide_and_show() {
    let reka = Reka::start("workspaces");
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    reka.wait_focus(&b);

    reka.run("move-to-workspace-silent 5");
    reka.wait_hidden(&b);
    // Through Explorer, unless there is none.
    assert_eq!(window::is_cloaked(b.id), !is_wine());
    reka.wait_focus(&a);
    reka.run("focus-workspace 5");
    reka.wait_in_place(&b);
    reka.wait_hidden(&a);
    reka.wait_focus(&b);

    // Nothing keeps the keyboard on an empty workspace.
    reka.run("focus-workspace 6");
    reka.wait_hidden(&b);
    wait_until("the desktop to have the focus", || {
        ![Some(a.id), Some(b.id)].contains(&window::foreground())
    });

    // Picking a hidden window, as the taskbar does, goes to its workspace.
    assert!(window::focus(a.id));
    wait_until("workspace 1", || reka.workspace() == 1);
    reka.wait_in_place(&a);
    reka.wait_focus(&a);

    // Closing the last window of a workspace must not jump to another one, even
    // though the system gives the focus to a hidden window.
    reka.run("focus-workspace 5");
    reka.wait_focus(&b);
    reka.run("close-window");
    wait_until("the window to close", || !window::exists(b.id));
    stays("still on workspace 5", || reka.workspace() == 5);
    assert!(!reka.on_screen(&a));
    assert_ne!(window::foreground(), Some(a.id));
    reka.quit();
}

#[test]
fn workspaces_slide() {
    let reka = Reka::start("slide");
    reka.configure(&CONFIG.replace("duration-ms = 100", "duration-ms = 400"));
    let (bounds, _) = reka.monitor();
    let a = Window::tile(1);
    let home = reka.wait_in_place(&a);
    reka.wait_focus(&a);
    reka.run("focus-workspace 5");
    let b = Window::open("F2", Rect::new(200, 150, 300, 200), &[]);
    let floating = reka.wait_in_place(&b);
    reka.wait_hidden(&a);

    // Everything goes in the same direction, and only in this one.
    let is_between = |w: &Window, home: Rect, away: i32| {
        let now = w.frame();
        let moved = now.y - home.y;
        now.x == home.x && moved.signum() == away.signum() && moved.abs() < away.abs()
    };
    reka.run("focus-workspace 1");
    wait_until("the first workspace to come from above", || is_between(&a, home, -bounds.h));
    wait_until("the other one to leave below", || is_between(&b, floating, bounds.h));
    assert_eq!(reka.wait_in_place(&a), home);
    reka.wait_hidden(&b);
    reka.wait_focus(&a);

    // Changing one's mind on the way.
    reka.run("focus-workspace 5");
    wait_until("the first workspace to leave", || is_between(&a, home, -bounds.h));
    reka.run("focus-workspace 1");
    assert_eq!(reka.wait_in_place(&a), home);
    reka.wait_hidden(&b);
    stays("the same workspace", || a.frame() == home && !reka.on_screen(&b));

    // Quitting on the way.
    reka.run("focus-workspace 5");
    wait_until("the first workspace to leave", || is_between(&a, home, -bounds.h));
    reka.quit();
    wait_until("everything to be back", || {
        [&a, &b].iter().all(|w| bounds.contains_rect(&w.frame()) && !window::is_cloaked(w.id))
    });
}

#[test]
fn keyboard() {
    let reka = Reka::start("keyboard");
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    reka.wait_focus(&b);

    press(&[VK_LWIN, VK_LEFT]);
    reka.wait_focus(&a);
    press(&[VK_LWIN, VK_RIGHT]);
    reka.wait_focus(&b);
    press(&[VK_LWIN, VK_SHIFT, VK_5]);
    wait_until("workspace 5", || reka.workspace() == 5);
    reka.wait_in_place(&b);
    reka.wait_hidden(&a);
    // The Start menu did not open when Super was released.
    stays("the window keeps the focus", || window::foreground() == Some(b.id));

    // Suspended bindings let everything through.
    reka.run("focus-workspace 1");
    reka.wait_focus(&a);
    reka.run("toggle-binds");
    press(&[VK_LSHIFT, VK_LEFT]);
    stays("nothing happens", || reka.workspace() == 1);
    reka.quit();
}

#[test]
fn cheat_sheet() {
    let reka = Reka::start("sheet");
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    reka.wait_focus(&a);
    let closed = || reka.get("panel").is_null();
    let wait_open = || {
        wait_until("the cheat sheet", || reka.get("panel")["panel"] == "binds");
        wait_until("it to have the keyboard", || {
            window::foreground().is_some_and(|id| window::exe_name(id) == "reka.exe")
        });
    };
    assert!(closed());

    press(&[VK_LWIN, VK_F1]);
    wait_open();
    let sheet = reka.get("panel");
    let rect: Rect = serde_json::from_value(sheet["rect"].clone()).unwrap();
    assert!(reka.monitor().1.contains_rect(&rect), "{rect:?}");
    let row = json!({
        "section": "Workspaces",
        "keys": ["Win", "Maj", "5"],
        "label": "Y envoyer la fenêtre",
    });
    assert!(sheet["rows"].as_array().unwrap().contains(&row), "{sheet}");

    // Any key closes it, but not the first half of a shortcut.
    press(&[VK_SHIFT]);
    stays("still open", || !closed());
    press(&[VK_SPACE]);
    wait_until("the cheat sheet to close", closed);
    reka.wait_focus(&a);

    // The shortcut that opened it does too, as well as another window.
    reka.run("show-binds");
    wait_open();
    reka.run("show-binds");
    wait_until("the cheat sheet to close again", closed);
    reka.wait_focus(&a);
    reka.run("show-binds");
    wait_open();
    let b = Window::tile(2);
    wait_until("the cheat sheet to give way", closed);
    reka.wait_focus(&b);

    // Without windows, there is nothing to give the keyboard back to.
    reka.run("focus-workspace 5");
    reka.run("show-binds");
    wait_open();
    press(&[VK_SPACE]);
    wait_until("the cheat sheet to close at last", closed);
    stays("still on workspace 5", || reka.workspace() == 5);
    assert!(![Some(a.id), Some(b.id)].contains(&window::foreground()));
    reka.quit();
}

/// Something in the Start menu, removed on drop.
struct Shortcut(PathBuf);

impl Shortcut {
    fn new(name: &str, program: &Path, arguments: &str) -> Self {
        let menu = Path::new(&std::env::var("APPDATA").unwrap())
            .join(r"Microsoft\Windows\Start Menu\Programs\Reka tests");
        std::fs::create_dir_all(&menu).unwrap();
        let path = menu.join(format!("{name}.lnk"));
        // SAFETY: COM is initialized first, and texts are null-terminated.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(program)).unwrap();
            link.SetArguments(&HSTRING::from(arguments)).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(&HSTRING::from(path.as_path()), true).unwrap();
        }
        Self(path)
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = self.0.parent().map(std::fs::remove_dir);
    }
}

#[test]
fn launcher() {
    let _shortcut = Shortcut::new("Rêve de Reka", &testwin(), "T9 50 60 400 300");
    let reka = Reka::start("launcher");
    let (a, b) = (Window::tile(1), Window::tile(2));
    reka.wait_focus(&b);
    let open = || reka.open_panel(VK_D, "launcher");
    let first = || reka.get("panel")["rows"][0].clone();
    let wait_first = |name: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let row = first();
            if row["name"] == name && row["selected"] == true {
                return row;
            }
            assert!(Instant::now() < deadline, "no {name}: {}", reka.get("panel"));
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // A program of the Start menu, without its accent. Its window gets the focus.
    let panel = open();
    let rect: Rect = serde_json::from_value(panel["rect"].clone()).unwrap();
    assert!(reka.monitor().1.contains_rect(&rect), "{rect:?}");
    type_text("reve reka");
    assert_eq!(wait_first("Rêve de Reka")["kind"], "program");
    wait_until("its icon", || first()["icon"] == true);
    press(&[VK_RETURN]);
    reka.wait_no_panel();
    let launched = wait("the program to start", || {
        window::all().into_iter().find(|id| window::title(*id) == "T9" && window::is_visible(*id))
    });
    wait_until("its window to have the focus", || window::foreground() == Some(launched));
    window::close(launched).unwrap();
    reka.wait_focus(&b);
    // It is remembered.
    let history = reka.dir.join("reka").join("launcher.json");
    let remembered = || std::fs::read_to_string(&history).unwrap_or_default().contains(".lnk");
    wait_until("the history", remembered);
    // Among the ones that are used the most, if one asks for them.
    assert_eq!(open()["rows"], json!([]));
    press(&[VK_DOWN]);
    wait_first("Rêve de Reka");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();

    // An open window, even minimized.
    show(&a, SW_SHOWMINNOACTIVE);
    wait_until("the window to be minimized", || reka.rect(&a).is_none());
    reka.wait_focus(&b);
    open();
    type_text("T1");
    let place = || {
        let panel = reka.get("panel");
        let rows = panel["rows"].as_array().filter(|_| panel["text"] == "T1")?;
        rows.iter().position(|row| row["kind"] == "window" && row["name"] == "T1")
    };
    let place = wait("the window", place);
    for _ in 0..place {
        press(&[VK_DOWN]);
    }
    wait_until("the window to be selected", || {
        reka.get("panel")["rows"][place]["selected"] == true
    });
    press(&[VK_RETURN]);
    reka.wait_no_panel();
    reka.wait_focus(&a);
    reka.wait_in_place(&a);

    // An action, with its shortcut.
    open();
    type_text("move to workspace");
    press(&[VK_CONTROL, VK_BACK]);
    press(&[VK_CONTROL, VK_U]);
    wait_until("no text", || reka.get("panel")["text"] == "");
    type_text("changer la disposition");
    assert_eq!(wait_first("Changer la disposition du workspace")["kind"], "action");
    press(&[VK_RETURN]);
    reka.wait_no_panel();
    let layout = || reka.get("workspaces")[0]["layout"].clone();
    wait_until("the other layout", || layout() == "dwindle");
    reka.wait_focus(&a);

    // A calculation, that goes to the clipboard.
    open();
    type_text("6*7,5");
    assert_eq!(wait_first("= 45")["kind"], "copy");
    press(&[VK_RETURN]);
    reka.wait_no_panel();
    wait_until("the result", || reka::launch::paste().as_deref() == Some("45"));

    // Anything else is a command. Leaving changes nothing.
    open();
    press(&[VK_CONTROL, VK_V]);
    type_text(" fois rien");
    wait_first("Exécuter « 45 fois rien »");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&a);
    reka.quit();
}

#[test]
fn launchpad() {
    let _shortcut = Shortcut::new("Rêve de Reka", &testwin(), "T9 50 60 400 300");
    let reka = Reka::start("launchpad");
    let a = Window::tile(1);
    reka.wait_focus(&a);
    let open = || {
        reka.run("show-launchpad");
        let panel = reka.wait_panel("launchpad");
        assert_eq!(rect(&panel), reka.monitor().0);
        // The keyboard is for what is open.
        let has_keyboard =
            || window::foreground().is_some_and(|id| window::exe_name(id) == "reka.exe");
        wait_until("it to have the keyboard", has_keyboard);
        std::thread::sleep(Duration::from_millis(if is_wine() { 200 } else { 0 }));
    };
    let icon = |name: &str| {
        let panel = reka.get("panel");
        let icons = panel["icons"].as_array().cloned().unwrap_or_default();
        icons.into_iter().find(|icon| icon["name"] == name)
    };
    open();
    wait_until("the applications", || !reka.get("panel")["icons"][0].is_null());
    // The first letters are enough.
    type_text("reve");
    let dream = wait("the application", || icon("Rêve de Reka").filter(|i| i["selected"] == true));
    // Escape first forgets the text.
    press(&[VK_ESCAPE]);
    wait_until("no text", || reka.get("panel")["text"] == "");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&a);

    open();
    type_text("reve");
    wait_until("the application", || icon("Rêve de Reka").is_some());
    click(rect(&dream));
    reka.wait_no_panel();
    let launched = wait("the program to start", || {
        window::all().into_iter().find(|id| window::title(*id) == "T9" && window::is_visible(*id))
    });
    wait_until("its window to have the focus", || window::foreground() == Some(launched));
    window::close(launched).unwrap();
    reka.wait_focus(&a);

    // Nothing there: it goes away.
    open();
    let corner = reka.monitor().0;
    click(Rect::new(corner.x + 10, corner.center().y, 1, 1));
    reka.wait_no_panel();
    reka.wait_focus(&a);
    // Neither opening nor closing takes long.
    let log = reka.log();
    let slow = log.lines().filter(|line| line.contains("was ready in") && line.contains("s"));
    eprintln!("{}", slow.collect::<Vec<_>>().join("\n"));
    reka.quit();
}

#[test]
fn window_states() {
    let reka = Reka::start("states");
    let (bounds, work) = reka.monitor();
    let a = Window::tile(1);
    let tile = reka.wait_in_place(&a);

    reka.run("toggle-fullscreen");
    assert_eq!(reka.wait_in_place(&a), bounds);
    reka.run("toggle-fullscreen");
    assert_eq!(reka.wait_in_place(&a), tile);

    // Maximized from its title bar, then restored.
    window::maximize(a.id);
    wait_until("maximized", || reka.state(&a).unwrap()["fullscreen"] == "maximized");
    window::unmaximize(a.id);
    wait_until("not maximized", || reka.state(&a).unwrap()["fullscreen"].is_null());
    assert_eq!(reka.wait_in_place(&a), tile);

    // Minimized, then restored.
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    show(&b, SW_MINIMIZE);
    wait_until("minimized", || reka.state(&b).unwrap()["minimized"] == true);
    show(&b, SW_RESTORE);
    assert_eq!(reka.wait_in_place(&b).x, tile.right() + GAP);

    // An application that moves itself goes back to its tile.
    window::set_outer_rect(b.id, Rect::new(5, 5, 300, 300)).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(reka.wait_in_place(&b).x, tile.right() + GAP);

    // Floating windows keep their position, and dialogs do not disturb tiles.
    let f = Window::open("F1", Rect::new(60, 70, 320, 240), &["fixed"]);
    let before = f.frame();
    assert_eq!(reka.wait_in_place(&f), before);
    stays("the floating window does not move", || f.frame() == before);
    window::move_outer_to(f.id, reka_core::Point { x: 200, y: 180 }).unwrap();
    wait_until("the new position to be known", || {
        let rect = reka.rect(&f);
        rect == Some(f.frame()) && rect != Some(before)
    });

    // Large minimum sizes push the neighbors instead of overlapping them.
    let wide = work.w * 3 / 4;
    let min = format!("min={wide}");
    let c = Window::open("T3", Rect::new(0, 0, wide, 300), &[&min]).focused();
    let frame = reka.wait_in_place(&c);
    assert!(frame.w > work.w / 2, "{frame:?}");
    reka.quit();
}

#[test]
fn everything_returns_to_its_place() {
    let a = Window::tile(1);
    let b = Window::tile(2);
    let m = Window::open("T3", Rect::new(50, 60, 500, 400), &["maximized"]);
    let (rect_a, rect_b) = (a.frame(), b.frame());
    let in_place = || {
        [&a, &b, &m].iter().all(|w| !window::is_cloaked(w.id))
            && a.frame() == rect_a
            && b.frame() == rect_b
            && window::is_maximized(m.id)
    };

    // Clean exit.
    let reka = Reka::start("quit");
    for w in [&a, &b, &m] {
        wait_until("adoption", || reka.state(w).is_some());
    }
    reka.run("focus-workspace 5");
    for w in [&a, &b, &m] {
        reka.wait_hidden(w);
    }
    reka.quit();
    wait_until("everything restored after quitting", in_place);

    // Killed without warning.
    let reka = Reka::start("kill");
    reka.run("focus-workspace 5");
    for w in [&a, &b, &m] {
        reka.wait_hidden(w);
    }
    reka.kill();
    wait_until("everything restored after a crash", in_place);
}

#[test]
fn recovery_does_not_mistake_windows() {
    let (a, b) = (Window::tile(1), Window::tile(2));
    let (rect_a, rect_b) = (a.frame(), b.frame());
    let elsewhere = Rect::new(333, 222, 444, 333);
    let original = |w: &Window, process_start: Option<u64>| {
        json!({
            "id": w.id.0,
            "pid": w.process.id(),
            "process_start": process_start,
            "rect": elsewhere,
            "maximized": false,
        })
    };
    let start = |w: &Window| window::process_start(w.id).unwrap();
    // As if the second window had been given the handle and the process identifier of
    // one that existed before a reboot.
    let session = json!({
        "owner_pid": 0,
        "windows": [original(&a, Some(start(&a))), original(&b, Some(start(&b) - 1))],
    });

    let reka = Reka::start_with("recovery", CONFIG, |dir| {
        // Reka must not manage them, to see the recovery alone.
        std::fs::write(dir.join("config.toml"), "[[rules]]\nmode = 'ignore'\ntitle = ''").unwrap();
        std::fs::create_dir_all(dir.join("reka")).unwrap();
        std::fs::write(dir.join("reka").join("session.json"), session.to_string()).unwrap();
        Reka::command(program("reka"), dir).spawn().unwrap().into()
    });
    wait_until("the first window to be put back", || window::outer_rect(a.id) == Some(elsewhere));
    assert_ne!(a.frame(), rect_a);
    stays("the second window does not move", || b.frame() == rect_b);
    reka.quit();
}

/// Windows sends no event, or loses it, and Reka notices nevertheless.
#[test]
fn missed_events_are_caught_up() {
    let reka = Reka::start("missed");
    let (_, work) = reka.monitor();
    let a = Window::tile(1);
    let left = reka.wait_in_place(&a);

    // A drag that never ends.
    // SAFETY: no pointers involved.
    unsafe {
        let window = OBJID_WINDOW.0;
        NotifyWinEvent(EVENT_SYSTEM_MOVESIZESTART, window::hwnd(a.id), window, CHILDID_SELF as i32);
    }
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    reka.run("move-left");
    wait_until("the windows to swap", || reka.rect(&b) == Some(left));
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);

    // A window that becomes suitable without a word.
    let c = Window::open("T3", Rect::new(50, 50, 0, 0), &["popup"]);
    stays("an empty window is not managed", || reka.state(&c).is_none());
    window::set_outer_rect(c.id, Rect::new(50, 50, 300, 200)).unwrap();
    wait_until("the window to be managed", || reka.state(&c).is_some());
    reka.wait_in_place(&c);
    c.close();
    reka.wait_in_place(&a);

    // The desktop takes the focus just after it was given to a window, as it may when
    // another one closes. Later, it is what the user wants.
    reka.run("focus-column-first");
    reka.wait_focus(&b);
    reka.run("focus-column-last");
    window::focus_desktop();
    reka.wait_focus(&a);
    std::thread::sleep(Duration::from_secs(1));
    window::focus_desktop();
    let on_desktop = || window::foreground().is_none_or(window::is_desktop);
    stays("the desktop keeps the focus", on_desktop);
    reka.run("focus-column-first");
    reka.wait_focus(&b);

    // A hidden window brought back by the system, when a monitor is unplugged for
    // example. Cloaked windows are immune.
    let config = format!("{CONFIG}\n[behavior]\nhide-method = \"offscreen\"");
    std::fs::write(reka.dir.join("config.toml"), config).unwrap();
    reka.run("reload-config");
    reka.run("focus-workspace 5");
    for w in [&a, &b] {
        reka.wait_hidden(w);
        assert!(!window::is_cloaked(w.id));
    }
    window::move_outer_to(a.id, Point { x: work.x + 50, y: work.y + 50 }).unwrap();
    // Reka may hide it again before anyone sees it.
    std::thread::sleep(Duration::from_millis(100));
    reka.wait_hidden(&a);
    stays("the window stays hidden", || !reka.on_screen(&a));
    reka.run("focus-workspace 1");
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);
    reka.quit();
}

#[test]
fn configuration_is_reloaded() {
    let reka = Reka::start("reload");
    let (_, work) = reka.monitor();
    let a = Window::tile(1);
    assert_eq!(reka.wait_in_place(&a).x, work.x + GAP);

    let path = reka.dir.join("config.toml");
    std::fs::write(&path, CONFIG.replace("gaps-outer = 7", "gaps-outer = 37")).unwrap();
    wait_until("the new gaps", || reka.rect(&a).is_some_and(|r| r.x == work.x + 40));
    reka.wait_in_place(&a);

    let checked = |text: &str| {
        let other = reka.dir.join("other.toml");
        std::fs::write(&other, text).unwrap();
        reka.ctl(&["check", other.to_str().unwrap()])
    };
    assert!(checked(CONFIG).status.success());
    let bad = checked("[layout]\ngaps-iner = 3");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("gaps-iner"));
    assert!(!reka.ctl(&["no-such-action"]).status.success());
    let version = reka.ctl(&["get", "version"]).stdout;
    assert_eq!(
        String::from_utf8_lossy(&version).trim(),
        format!("{:?}", env!("CARGO_PKG_VERSION"))
    );

    // The default file of an older version is replaced, unless it was changed.
    let old = include_str!("data/config-v0.2.0.toml");
    let changed = old.replace("height = 38", "height = 39");
    std::fs::write(&path, &changed).unwrap();
    reka.run("reload-config");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
    std::fs::write(&path, old).unwrap();
    reka.run("reload-config");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_TOML);
    reka.quit();
}

#[test]
fn a_frozen_application_does_not_freeze_the_rest() {
    let reka = Reka::start("frozen");
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    let frozen = Suspended::new(&b);
    let start = Instant::now();
    for _ in 0..5 {
        reka.run("focus-workspace 5");
        reka.run("focus-workspace 1");
    }
    reka.run("focus-left");
    reka.wait_focus(&a);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    drop(frozen);
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);
    reka.quit();
}

/// Suspends the thread of a window, which then looks hung.
struct Suspended(HANDLE);

impl Suspended {
    fn new(w: &Window) -> Self {
        // SAFETY: the handle is valid from here until it is closed on drop.
        unsafe {
            let thread = GetWindowThreadProcessId(window::hwnd(w.id), None);
            let handle = OpenThread(THREAD_SUSPEND_RESUME, false, thread).unwrap();
            assert_ne!(SuspendThread(handle), u32::MAX);
            Self(handle)
        }
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        // SAFETY: the handle is still open, and never used again.
        unsafe {
            ResumeThread(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// With what windows and workspaces there are.
const WITH_BAR: &str = r#"[bar]
enabled = true
height = 38
music-buttons = true
left = ["workspaces", "window"]
center = ["music"]
right = ["cpu", "memory", "network", "volume", "battery", "clock", "power"]"#;

/// Work area of the main monitor, according to the system.
fn system_work_area() -> Rect {
    let mut r = RECT::default();
    // SAFETY: this query writes a RECT.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut r).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .unwrap();
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// Clicks for real, wherever that lands.
fn click(rect: Rect) {
    click_with(rect, [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP]);
}

fn right_click(rect: Rect) {
    click_with(rect, [MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP]);
}

fn click_with(rect: Rect, events: [MOUSE_EVENT_FLAGS; 2]) {
    let p = rect.center();
    let button = |flags| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } },
    };
    put_mouse(p);
    uncover_title(p);
    let target = window::at(p).map(|id| (window::class_name(id), window::title(id)));
    eprintln!("click at {p:?}, on {target:?}");
    for flags in events {
        // SAFETY: the input is fully initialized and its size is given.
        unsafe { SendInput(&[button(flags)], size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// When the mouse moves, Wine puts in front the window that the display has there, but it does
/// not always tell the display that another one was put right above.
fn uncover_title(p: Point) {
    let is_it = |id: &WindowId| {
        window::class_name(*id) == "RekaTitle"
            && window::is_visible(*id)
            && window::outer_rect(*id).is_some_and(|r| r.contains(p))
    };
    if let Some(title) = window::all().into_iter().find(is_it).filter(|_| is_wine()) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        // SAFETY: no pointers involved.
        let _ = unsafe { SetWindowPos(window::hwnd(title), Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn put_mouse(p: Point) {
    // SAFETY: no pointers involved.
    let put = || unsafe { SetCursorPos(p.x, p.y) }.unwrap();
    put();
    // Wine comes back to earlier positions, for a short time.
    for _ in 0..if is_wine() { 3 } else { 1 } {
        std::thread::sleep(Duration::from_millis(50));
        if window::cursor() != p {
            put();
        }
    }
}

impl Reka {
    fn start_with_bar(name: &str, options: &str) -> Self {
        let config = CONFIG.replace("[bar]\nenabled = false", options);
        assert_ne!(config, CONFIG);
        let reka = Self::start_with(name, CONFIG, |dir| {
            std::fs::write(dir.join("config.toml"), &config).unwrap();
            Self::command(program("reka"), dir).spawn().unwrap().into()
        });
        wait_until("the bar", || reka.bar().is_some_and(|bar| bar["visible"] == true));
        reka
    }

    /// The bar of the first monitor.
    fn bar(&self) -> Option<Value> {
        self.get("bar").get(0).cloned()
    }

    fn cells(&self, module: &str) -> Vec<Value> {
        let bar = self.bar().unwrap_or_default();
        let cells = bar["cells"].as_array().cloned().unwrap_or_default();
        cells.into_iter().filter(|cell| cell["module"] == module).collect()
    }

    fn texts(&self, module: &str) -> Vec<String> {
        self.cells(module).iter().map(|c| c["text"].as_str().unwrap().to_owned()).collect()
    }

    /// Their numbers. Windows are icons.
    fn workspaces(&self) -> Vec<String> {
        self.texts("workspaces").into_iter().filter(|text| !text.is_empty()).collect()
    }

    fn click_cell(&self, module: &str, index: usize) {
        click(rect(&self.cells(module)[index]));
    }

    fn wait_panel(&self, name: &str) -> Value {
        wait(name, || Some(self.get("panel")).filter(|panel| panel["panel"] == name))
    }

    /// With the shortcut of this key.
    fn open_panel(&self, key: VIRTUAL_KEY, name: &str) -> Value {
        // Wine forgets the keys that are down when the focus changes.
        let settle = || std::thread::sleep(Duration::from_millis(if is_wine() { 200 } else { 0 }));
        settle();
        press(&[VK_LWIN, key]);
        if is_wine() {
            // Even so, on a busy computer.
            let deadline = Instant::now() + Duration::from_secs(3);
            while self.get("panel")["panel"] != name && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            if self.get("panel").is_null() {
                press(&[VK_LWIN, key]);
            }
        }
        let panel = self.wait_panel(name);
        let has_keyboard =
            || window::foreground().is_some_and(|id| window::exe_name(id) == "reka.exe");
        wait_until("it to have the keyboard", has_keyboard);
        settle();
        panel
    }

    fn wait_no_panel(&self) {
        wait_until("the panel to close", || self.get("panel").is_null());
    }
}

/// Where a part of the interface is on the screen.
fn send_mouse(flags: MOUSE_EVENT_FLAGS, data: i32) {
    let mi = MOUSEINPUT { dwFlags: flags, mouseData: data as u32, ..Default::default() };
    let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } };
    // SAFETY: the input is fully initialized and its size is given.
    assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
    std::thread::sleep(Duration::from_millis(20));
}

/// In several steps, like a hand.
fn move_mouse(from: Point, to: Point) {
    const STEPS: i32 = 10;
    // SAFETY: no pointers involved.
    let put = |x: i32, y: i32| unsafe { SetCursorPos(x, y) }.unwrap();
    for step in 0..=STEPS {
        let along = |a: i32, b: i32| a + (b - a) * step / STEPS;
        put(along(from.x, to.x), along(from.y, to.y));
        std::thread::sleep(Duration::from_millis(15));
    }
    put_mouse(to);
}

/// Holds keys while something else happens.
fn holding<T>(keys: &[VIRTUAL_KEY], f: impl FnOnce() -> T) -> T {
    let send = |key: VIRTUAL_KEY, flags| {
        let ki = KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() };
        let input = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } };
        // SAFETY: the input is fully initialized and its size is given.
        assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
        std::thread::sleep(Duration::from_millis(20));
    };
    keys.iter().for_each(|key| send(*key, KEYBD_EVENT_FLAGS(0)));
    let result = f();
    keys.iter().rev().for_each(|key| send(*key, KEYEVENTF_KEYUP));
    result
}

const LEFT_BUTTON: [MOUSE_EVENT_FLAGS; 2] = [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP];
const RIGHT_BUTTON: [MOUSE_EVENT_FLAGS; 2] = [MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP];
const MIDDLE_BUTTON: [MOUSE_EVENT_FLAGS; 2] = [MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP];

/// With the Windows key held, and something to check before releasing the button.
fn drag([down, up]: [MOUSE_EVENT_FLAGS; 2], from: Point, to: Point, before_the_end: impl FnOnce()) {
    // Before the key: Wine forgets about it when the mouse goes to another window.
    move_mouse(from, from);
    holding(&[VK_LWIN], || {
        send_mouse(down, 0);
        move_mouse(from, to);
        before_the_end();
        send_mouse(up, 0);
    });
}

fn hint() -> Option<Rect> {
    let is_hint = |id: &WindowId| window::class_name(*id) == "RekaHint" && window::is_visible(*id);
    window::all().into_iter().find(is_hint).and_then(window::outer_rect)
}

/// The mouse goes where the keyboard does, and the focus where the mouse goes.
#[test]
fn mouse_and_focus_follow_each_other() {
    let behavior = "[behavior]\nfocus-follows-mouse = true\nmouse-follows-focus = true";
    let reka = Reka::start_with_bar("follow", &format!("{WITH_BAR}\n{behavior}"));
    let a = Window::tile(1);
    let b = Window::tile(2);
    let (left, right) = (reka.wait_in_place(&a), reka.wait_in_place(&b));
    reka.wait_focus(&b);
    // It was in a corner, out of the window that opened.
    assert!(!right.contains(window::cursor()));

    let high = Point { x: left.center().x, y: left.y + left.h / 4 };
    move_mouse(right.center(), high);
    reka.wait_focus(&a);

    // No further than needed.
    reka.run("focus-right");
    reka.wait_focus(&b);
    wait_equal("the mouse", window::cursor, Point { x: right.center().x, y: high.y });
    // Nothing takes the focus back, and the mouse still gives it.
    std::thread::sleep(Duration::from_millis(400));
    reka.wait_focus(&b);
    assert_eq!(window::foreground(), Some(b.id));
    move_mouse(window::cursor(), high);
    reka.wait_focus(&a);

    // With the window that it is in, wherever that goes.
    reka.run("move-right");
    wait_until("the tiles to swap", || reka.rect(&a) == Some(right));
    wait_until("the mouse in the window", || right.contains(window::cursor()));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(window::foreground(), Some(a.id));

    // An empty workspace has nothing to go to, and it is already on the right monitor.
    let still = window::cursor();
    reka.run("focus-workspace 7");
    wait_until("the workspace", || !window::is_visible(a.id) || window::foreground() != Some(a.id));
    assert_eq!(window::cursor(), still);
    reka.run("focus-workspace 1");
    reka.wait_focus(&a);
    assert_eq!(window::cursor(), still);

    // To another monitor and back, even without any window there.
    let monitors = monitors::list();
    if let Some(other) = monitors.get(1) {
        let is_right = other.bounds.x > monitors[0].bounds.x;
        let [there, back] = if is_right { ["right", "left"] } else { ["left", "right"] };
        reka.run(&format!("focus-monitor-{there}"));
        wait_until("the other monitor", || other.bounds.contains(window::cursor()));
        reka.run(&format!("focus-monitor-{back}"));
        reka.wait_focus(&a);
        wait_until("the window", || reka.rect(&a).is_some_and(|r| r.contains(window::cursor())));
    }

    // The bar was clicked with the mouse, which has no reason to leave it.
    reka.run("focus-workspace 7");
    let first = || Some(rect(reka.cells("workspaces").first()?));
    let cell = wait("the workspace in the bar", first);
    click(cell);
    reka.wait_focus(&a);
    std::thread::sleep(Duration::from_millis(200));
    assert!(cell.contains(window::cursor()));
    reka.quit();
}

#[test]
fn mouse() {
    let reka = Reka::start("mouse");
    let a = Window::tile(1);
    let b = Window::tile(2);
    let (left, right) = (reka.wait_in_place(&a), reka.wait_in_place(&b));
    reka.wait_focus(&b);

    // From the middle of a tile to the right part of another one.
    let end = Point { x: right.right() - 40, y: right.center().y };
    drag(LEFT_BUTTON, left.center(), end, || {
        wait_until("the place where it goes", || {
            hint().is_some_and(|r| r.right() == right.right() && r.x == right.center().x)
        });
        // It is held by the same point.
        let expected = end.x - (left.center().x - left.x);
        wait_until("the window to follow", || (a.frame().x - expected).abs() <= 1);
    });
    wait_until("the tiles to swap", || reka.rect(&a) == Some(right) && reka.rect(&b) == Some(left));
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);
    reka.wait_focus(&a);
    assert_eq!(hint(), None);

    // By the edge between them: a is on the right now.
    let near = Point { x: right.x + 30, y: right.center().y };
    drag(RIGHT_BUTTON, near, Point { x: near.x + 80, y: near.y }, || {
        wait_until("the new width", || {
            let frame = a.frame();
            (frame.w - (right.w - 80)).abs() <= 1 && frame.right() == right.right()
        });
    });
    let (narrow, wide) = (reka.wait_in_place(&a), reka.wait_in_place(&b));
    assert!((narrow.w - (right.w - 80)).abs() <= 1, "{narrow:?}");
    assert!((wide.w - (left.w + 80)).abs() <= 1, "{wide:?}");
    assert_eq!(wide.right() + GAP, narrow.x);

    // Changing one's mind.
    let before = reka.rect(&b).unwrap();
    drag(LEFT_BUTTON, before.center(), narrow.center(), || press(&[VK_ESCAPE]));
    reka.wait_in_place(&b);
    assert_eq!((reka.rect(&b), reka.rect(&a)), (Some(before), Some(narrow)));

    // A click does nothing by itself, except on the focus.
    let click = |buttons: [MOUSE_EVENT_FLAGS; 2], at: Point| drag(buttons, at, at, || {});
    click(RIGHT_BUTTON, narrow.center());
    reka.wait_focus(&a);
    stays("nothing moves", || reka.rect(&a) == Some(narrow));

    // Out of the layout, then anywhere.
    click(MIDDLE_BUTTON, before.center());
    let is_floating = || reka.state(&b).unwrap()["floating"] == true;
    wait_until("the window to float", is_floating);
    let float = reka.wait_in_place(&b);
    let from = Point { x: float.x + 40, y: float.y + 60 };
    let to = Point { x: from.x + 90, y: from.y + 50 };
    drag(LEFT_BUTTON, from, to, || {});
    let moved = float.offset(90, 50);
    wait_until("the window to move", || reka.rect(&b) == Some(moved));
    reka.wait_in_place(&b);
    // By its corner.
    let from = Point { x: moved.right() - 20, y: moved.bottom() - 20 };
    drag(RIGHT_BUTTON, from, Point { x: from.x + 60, y: from.y - 40 }, || {});
    let resized = Rect { w: moved.w + 60, h: moved.h - 40, ..moved };
    wait_until("the other size", || reka.rect(&b) == Some(resized));
    reka.wait_in_place(&b);

    // The wheel, and nothing but the wheel once the key is released.
    let turn = |amount: i32| send_mouse(MOUSEEVENTF_WHEEL, amount);
    holding(&[VK_LWIN], || turn(-120));
    wait_until("the other workspace", || reka.workspace() == 5);
    reka.wait_hidden(&a);
    turn(120);
    stays("the wheel is for applications", || reka.workspace() == 5);
    // With a window in hand.
    holding(&[VK_LWIN], || turn(120));
    wait_until("the first workspace", || reka.workspace() == 1);
    reka.wait_in_place(&b);
    let from = resized.center();
    drag(LEFT_BUTTON, from, Point { x: from.x + 30, y: from.y }, || {
        holding(&[VK_LWIN], || turn(-120));
        wait_until("the other workspace", || reka.workspace() == 5);
        reka.wait_hidden(&a);
    });
    wait_until("the window to stay there", || reka.state(&b).unwrap()["workspace"] == 5);
    reka.wait_in_place(&b);
    reka.wait_focus(&b);
    reka.quit();
}

#[test]
fn overview() {
    let reka = Reka::start("overview");
    let [a, b, c] = [1, 2, 3].map(|n| {
        let window = Window::tile(n).focused();
        // The next window to have the focus is the last one that Reka saw with it.
        reka.wait_focus(&window);
        window
    });
    reka.run("move-to-workspace-silent 5");
    reka.wait_hidden(&c);
    reka.wait_focus(&b);

    let workspaces = || reka.get("panel")["workspaces"].as_array().cloned().unwrap_or_default();
    let windows = |ws: &Value| ws["windows"].as_array().cloned().unwrap_or_default();
    let open = || {
        reka.open_panel(VK_O, "overview");
        wait_until("it to be still", || reka.get("panel")["moving"] == false);
        workspaces()
    };
    let chosen = || {
        let ws = workspaces().into_iter().find(|ws| ws["chosen"] == true)?;
        let window = windows(&ws).into_iter().find(|w| w["chosen"] == true);
        Some((ws["id"].as_i64()?, window.and_then(|w| w["id"].as_i64())))
    };
    let wait_choice = |ws: i64, w: Option<&Window>| {
        let wanted = Some((ws, w.map(|w| w.id.0)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while chosen() != wanted {
            assert!(Instant::now() < deadline, "not {wanted:?}: {}", reka.get("panel"));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let place = |w: &Window| {
        let windows = workspaces().iter().flat_map(windows).find(|part| part["id"] == w.id.0);
        rect(&windows.unwrap())
    };

    // Every workspace, and an empty one, with pictures of the windows.
    let mut shown = open();
    // Other monitors have their own workspaces.
    assert_eq!(shown.split_off(3).len(), reka.monitors().len() - 1);
    let numbers: Vec<_> = shown.iter().map(|ws| ws["id"].as_i64().unwrap()).collect();
    assert_eq!(numbers, [1, 5, 6]);
    let work = reka.monitor().1;
    assert!(shown.iter().all(|ws| work.contains_rect(&rect(ws))), "{shown:?}");
    let known: Vec<Value> = shown.iter().flat_map(windows).collect();
    assert_eq!(known.len(), 3);
    assert!(known.iter().all(|w| w["live"] == !is_wine()), "{known:?}");
    wait_choice(1, Some(&b));

    // With the keyboard.
    press(&[VK_DOWN]);
    wait_choice(5, Some(&c));
    press(&[VK_RETURN]);
    reka.wait_no_panel();
    reka.wait_focus(&c);
    reka.wait_in_place(&c);
    reka.wait_hidden(&a);
    // Changing one's mind.
    open();
    press(&[VK_UP]);
    wait_choice(1, Some(&b));
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&c);
    stays("the same workspace", || reka.workspace() == 5);

    // With the mouse. Windows are side by side, those of the other workspaces out of sight.
    open();
    assert!(!work.intersects(&place(&a)));
    press(&[VK_PRIOR]);
    wait_until("them to come", || {
        reka.get("panel")["moving"] == false && work.intersects(&place(&a))
    });
    assert!(!place(&a).intersects(&place(&b)));
    click(place(&a));
    reka.wait_no_panel();
    reka.wait_focus(&a);
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);
    // Sending a window elsewhere, then closing one, without leaving.
    let shown = open();
    let (from, to) = (place(&b).center(), rect(&shown[1]).center());
    move_mouse(from, from);
    uncover_title(from);
    send_mouse(MOUSEEVENTF_LEFTDOWN, 0);
    move_mouse(from, to);
    send_mouse(MOUSEEVENTF_LEFTUP, 0);
    wait_until("the window to move", || reka.state(&b).unwrap()["workspace"] == 5);
    let is_there = || windows(&workspaces()[1]).iter().any(|w| w["id"] == b.id.0);
    wait_until("the overview to know", is_there);
    press(&[VK_NEXT]);
    wait_until("them to come", || {
        reka.get("panel")["moving"] == false && work.intersects(&place(&c))
    });
    click_with(place(&c), MIDDLE_BUTTON);
    wait_until("the window to close", || reka.state(&c).is_none());
    wait_choice(5, Some(&b));
    stays("the overview is open", || reka.get("panel")["panel"] == "overview");

    // Shortcuts work there too, on what is chosen.
    let is_on_the_left = |(bounds, _): &(Rect, Rect)| bounds.x < work.x;
    // Without another monitor on this side, the next workspace is there.
    if reka.monitors().iter().any(is_on_the_left) {
        holding(&[VK_LWIN], || press(&[VK_RIGHT]));
        wait_choice(6, None);
        press(&[VK_PRIOR]);
    } else {
        holding(&[VK_LWIN], || press(&[VK_LEFT]));
        wait_choice(1, Some(&a));
        press(&[VK_NEXT]);
    }
    wait_choice(5, Some(&b));
    reka.run("move-to-workspace 7");
    wait_choice(7, Some(&b));
    // The same shortcut goes there, a number elsewhere.
    press(&[VK_LWIN, VK_O]);
    reka.wait_no_panel();
    reka.wait_focus(&b);
    assert_eq!(reka.workspace(), 7);
    open();
    press(&[VK_3]);
    reka.wait_no_panel();
    wait_until("the empty workspace", || reka.workspace() == 3);
    reka.wait_hidden(&b);
    // The first number that nobody uses.
    open();
    click(rect(&json!({ "rect": reka.get("panel")["add"][0] })));
    reka.wait_no_panel();
    wait_until("another workspace", || reka.workspace() == 2);
    reka.quit();
}

fn rect(part: &Value) -> Rect {
    serde_json::from_value(part["rect"].clone()).unwrap()
}

#[test]
fn menu() {
    let reka = Reka::start_with_bar("menu", WITH_BAR);
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    reka.wait_focus(&a);

    // What the notification area does when the icon is clicked.
    let (bounds, work) = reka.monitor();
    let click_icon = || {
        let at = (bounds.right() - 200) & 0xFFFF | (bounds.bottom() - 10) << 16;
        // SAFETY: the class name is null-terminated, and no pointer is sent.
        unsafe {
            let tray = FindWindowW(w!("RekaTray"), None).unwrap();
            PostMessageW(
                Some(tray),
                WM_APP + 2,
                WPARAM(at as usize),
                LPARAM(WM_CONTEXTMENU as isize),
            )
        }
        .unwrap();
        reka.wait_panel("menu")
    };
    let row = |menu: &Value, label: &str| {
        let rows = menu["rows"].as_array().unwrap();
        rows.iter().find(|row| row["label"] == label).unwrap().clone()
    };
    let menu = click_icon();
    assert!(work.contains_rect(&rect(&menu)), "{menu}");
    let bar = row(&menu, "Barre de menus");
    assert_eq!((&bar["checked"], &bar["keys"]), (&json!(true), &json!("⌘B")));
    click(rect(&bar));
    wait_until("no bar", || reka.bar().is_none());
    reka.wait_no_panel();
    reka.wait_focus(&a);

    // With the keyboard. One panel replaces the other, which must not close it.
    assert_eq!(row(&click_icon(), "Barre de menus")["checked"], false);
    let is_selected = |label| row(&reka.get("panel"), label)["selected"] == true;
    press(&[VK_DOWN]);
    wait_until("the first row", || is_selected("Recherche"));
    while !is_selected("Raccourcis clavier") {
        press(&[VK_DOWN]);
        std::thread::sleep(Duration::from_millis(50));
    }
    press(&[VK_RETURN]);
    reka.wait_panel("binds");
    stays("the cheat sheet", || reka.get("panel")["panel"] == "binds");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&a);

    // From the bar.
    reka.run("toggle-bar");
    wait_until("the bar", || !reka.cells("workspaces").is_empty());
    right_click(rect(&reka.cells("workspaces")[0]));
    let menu = reka.wait_panel("menu");
    assert!(rect(&menu).y >= reka.monitor().1.y, "{menu}");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&a);

    // Suspended bindings are hard to miss, and easy to resume.
    reka.run("toggle-binds");
    let suspended = || reka.texts("workspaces").contains(&"Raccourcis suspendus".into());
    wait_until("the warning", suspended);
    reka.click_cell("workspaces", 0);
    wait_until("the end of the warning", || !suspended());
    reka.quit();
}

/// The menus of the bar, for the application that has the focus.
#[test]
fn menu_bar() {
    let reka = Reka::start_with_bar("menu_bar", "[bar]\nenabled = true");
    let a = Window::tile(1);
    let b = Window::open("T2", Rect::new(120, 120, 400, 300), &["keys"]).focused();
    reka.wait_in_place(&b);
    reka.wait_focus(&b);
    let titles = ["Fichier", "Édition", "Présentation", "Fenêtre", "Aide"];
    wait_until("the titles", || reka.texts("menus").iter().skip(1).eq(&titles));
    // The name of the application comes a little later, and moves them.
    wait_until("the name", || {
        let before = reka.texts("menus");
        std::thread::sleep(Duration::from_millis(700));
        reka.texts("menus") == before
    });
    let title = |index: usize| rect(&reka.cells("menus")[index]);
    let row = |menu: &Value, label: &str| {
        let rows = menu["rows"].as_array().unwrap();
        let row = rows.iter().find(|row| row["label"] == label);
        row.unwrap_or_else(|| panic!("no {label} in {menu}")).clone()
    };

    // Once one is open, the others open under the mouse.
    click(title(1));
    let file = reka.wait_panel("file");
    assert!(rect(&file).x >= title(1).x - 12 && rect(&file).y >= title(1).bottom() - 2, "{file}");
    move_mouse(title(1).center(), title(2).center());
    let edit = reka.wait_panel("edit");
    // It types in the application.
    click(rect(&row(&edit, "Tout sélectionner")));
    reka.wait_no_panel();
    wait_equal("the keys", || window::title(b.id), "ctrl+A".into());
    reka.wait_focus(&b);

    // With the keyboard, from one to the next.
    click(title(3));
    reka.wait_panel("view");
    press(&[VK_RIGHT]);
    reka.wait_panel("window");
    press(&[VK_LEFT]);
    reka.wait_panel("view");
    press(&[VK_LEFT]);
    reka.wait_panel("edit");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&b);

    // The other window of the application, from the list of its windows.
    click(title(4));
    let menu = reka.wait_panel("window");
    assert_eq!(row(&menu, "ctrl+A")["checked"], true);
    click(rect(&row(&menu, "T1")));
    reka.wait_no_panel();
    reka.wait_focus(&a);

    // It asks before doing anything that cannot be undone.
    click(rect(&reka.cells("logo")[0]));
    let menu = reka.wait_panel("system");
    click(rect(&row(&menu, "Éteindre…")));
    let dialog = reka.wait_panel("dialog");
    assert!(dialog["title"].as_str().unwrap().contains("Éteindre"), "{dialog}");
    click(rect(&dialog["no"]));
    reka.wait_no_panel();
    reka.wait_focus(&a);

    // The whole application goes away, and comes back.
    click(title(0));
    let menu = reka.wait_panel("app");
    let hide = menu["rows"].as_array().unwrap().iter().find(|row| {
        let label = row["label"].as_str().unwrap();
        label.starts_with("Masquer ") && label != "Masquer les autres"
    });
    click(rect(hide.unwrap()));
    wait_until("both windows to go", || window::is_minimized(a.id) && window::is_minimized(b.id));
    // The desktop is in front.
    wait_until("the name of the desktop", || reka.texts("menus")[0] == "Finder");
    click(title(0));
    let menu = reka.wait_panel("app");
    click(rect(&row(&menu, "Tout afficher")));
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);
    reka.quit();
}

#[test]
fn dock() {
    let config = CONFIG.replace("[dock]\nenabled = false", "[dock]\nenabled = true");
    let reka = Reka::start_with_config("dock", &config);
    let tiles = || reka.get("dock")["tiles"].as_array().cloned().unwrap_or_default();
    let is_ours =
        |tile: &Value| tile["program"].as_str().is_some_and(|p| p.ends_with("testwin.exe"));
    let ours = || tiles().into_iter().find(is_ours);
    let has = |name: &str| tiles().iter().any(|tile| tile["name"] == name);
    wait_until("the usual icons", || {
        ["Finder", "Launchpad", "Téléchargements", "Corbeille"].iter().all(|name| has(name))
    });
    assert!(ours().is_none());
    // Windows leave some room for it.
    let glass = || rect(&reka.get("dock"));
    let bounds = reka.monitor().0;
    wait_until("its room", || reka.monitor().1.bottom() <= glass().y);
    let a = Window::tile(1);
    let b = Window::tile(2);
    assert!(reka.wait_in_place(&a).bottom() <= glass().y);
    reka.wait_in_place(&b);
    reka.wait_focus(&b);
    wait_until("both windows", || ours().is_some_and(|tile| tile["windows"] == 2));

    // Clicking goes to the window that had the focus last, then to the other ones.
    let far = Point { x: bounds.x + 5, y: bounds.y + 5 };
    let place = |tile: Option<Value>| {
        // Icons grow under the mouse, and move away from it.
        let at = rect(&tile.unwrap());
        Rect { y: at.bottom() - 30, h: 20, ..at }
    };
    click(place(ours()));
    reka.wait_focus(&a);
    click(place(ours()));
    reka.wait_focus(&b);
    move_mouse(window::cursor(), far);

    // Its menu.
    let open_menu = || {
        std::thread::sleep(Duration::from_millis(300));
        right_click(place(ours()));
        reka.wait_panel("dock")
    };
    let row = |menu: &Value, label: &str| {
        let rows = menu["rows"].as_array().unwrap();
        let row = rows.iter().find(|row| row["label"] == label);
        row.unwrap_or_else(|| panic!("no {label} in {menu}")).clone()
    };
    let menu = open_menu();
    assert!(rect(&menu).bottom() <= glass().bottom() && menu["rows"][0]["label"] == "T1", "{menu}");
    click(rect(&row(&menu, "Options")));
    let options = wait("the options", || reka.get("panel")["menus"].get(0).cloned());
    assert_eq!(row(&options, "Garder dans le Dock")["checked"], false);
    click(rect(&row(&options, "Garder dans le Dock")));
    reka.wait_no_panel();
    wait_until("it to stay", || ours().is_some_and(|tile| tile["pinned"] == true));
    reka.wait_focus(&b);

    // Hidden, then back.
    click(rect(&row(&open_menu(), "Masquer")));
    wait_until("both windows to go", || window::is_minimized(a.id) && window::is_minimized(b.id));
    move_mouse(window::cursor(), far);
    click(place(ours()));
    wait_until("a window", || !window::is_minimized(a.id) || !window::is_minimized(b.id));
    reka.run("show-all");
    reka.wait_in_place(&a);
    reka.wait_in_place(&b);
    move_mouse(window::cursor(), far);

    // It remains without its windows, even the next time.
    click(rect(&row(&open_menu(), "Quitter")));
    wait_until("no window", || ours().is_some_and(|tile| tile["windows"] == 0));
    let kept = std::fs::read_to_string(reka.dir.join("reka").join("dock.json")).unwrap();
    assert!(kept.contains("testwin.exe"), "{kept}");

    reka.run("toggle-dock");
    wait_until("no Dock", || reka.get("dock").is_null());
    wait_until("the room of the Dock", || reka.monitor().1.bottom() > bounds.bottom() - 60);
    reka.run("toggle-dock");
    wait_until("the Dock", || ours().is_some_and(|tile| tile["pinned"] == true));

    // Only when it is needed.
    reka.configure(&config.replace("[dock]\n", "[dock]\nautohide = true\n"));
    move_mouse(window::cursor(), far);
    wait_until("the Dock to hide", || reka.get("dock")["hidden"] == true);
    let edge = Point { x: bounds.center().x, y: bounds.bottom() - 1 };
    move_mouse(Point { y: edge.y - 200, ..edge }, edge);
    wait_until("the Dock to come", || reka.get("dock")["hidden"] == false);
    move_mouse(edge, far);
    wait_until("the Dock to hide again", || reka.get("dock")["hidden"] == true);
    reka.quit();
}

/// From one application to another.
#[test]
fn switcher() {
    let binds = "[binds]\n\"Alt+Tab\" = \"switch-app\"\n\"Alt+Shift+Tab\" = \"switch-app-back\"";
    let reka = Reka::start_with_config("switcher", &CONFIG.replace("[binds]", binds));
    let other = reka.dir.join("other.exe");
    std::fs::copy(testwin(), &other).unwrap();
    let a = Window::tile(1);
    let b = Window::tile(2);
    reka.wait_focus(&b);
    let c = Window::of(&other, "T3", Rect::new(150, 150, 400, 300), &[]).focused();
    reka.wait_focus(&c);
    let settle = || std::thread::sleep(Duration::from_millis(if is_wine() { 300 } else { 50 }));

    // Quickly, without seeing anything: to the other application, and back.
    settle();
    holding(&[VK_MENU], || press(&[VK_TAB]));
    reka.wait_focus(&b);
    settle();
    holding(&[VK_MENU], || press(&[VK_TAB]));
    reka.wait_focus(&c);
    assert!(reka.get("panel").is_null());

    // Taking one's time.
    settle();
    let selected = || {
        let apps = reka.get("panel")["apps"].as_array().cloned().unwrap_or_default();
        let app = apps.iter().find(|app| app["selected"] == true).cloned();
        app.and_then(|app| Some(app["program"].as_str()?.to_lowercase())).unwrap_or_default()
    };
    // Wine releases the keys after a change of focus, or as soon as the mouse is on a new
    // window: far from there, and once more if needed.
    let slowly = |from: &Window, f: &dyn Fn(&Value) -> bool| {
        for attempt in 1.. {
            let corner = Point { x: 3, y: reka.monitor().0.bottom() - 3 };
            move_mouse(corner, corner);
            reka.run(&format!("focus-window {}", from.id.0));
            reka.wait_focus(from);
            settle();
            let is_done = holding(&[VK_MENU], || {
                press(&[VK_TAB]);
                soon(|| reka.get("panel")["visible"] == true) && f(&reka.get("panel"))
            });
            if is_done {
                break;
            }
            assert!(is_wine() && attempt < 6, "the switcher went away");
        }
    };
    let is_on = |program: &str| soon(|| selected().ends_with(program));
    let is_gone = || soon(|| reka.get("panel").is_null());
    slowly(&c, &|panel| {
        assert_eq!(panel["panel"], "switcher");
        assert_eq!(panel["apps"].as_array().map(Vec::len), Some(2));
        let mut is_right = is_on("testwin.exe");
        press(&[VK_RIGHT]);
        is_right &= is_on("other.exe");
        press(&[VK_SHIFT, VK_TAB]);
        is_right &= is_on("testwin.exe");
        // The window that has the focus keeps it.
        is_right &= window::foreground() == Some(c.id);
        press(&[VK_ESCAPE]);
        is_right && is_gone()
    });
    stays("the focus where it was", || window::foreground() == Some(c.id));

    // With the mouse.
    slowly(&c, &|panel| {
        click(rect(&panel["apps"][1]));
        is_gone() && soon(|| window::foreground() == Some(b.id))
    });

    // Closing one from there.
    slowly(&b, &|_| {
        let is_right = is_on("other.exe");
        press(&[VK_Q]);
        is_right && soon(|| !window::exists(c.id))
    });
    wait_until("nothing", || reka.get("panel").is_null());
    reka.wait_focus(&b);
    reka.wait_in_place(&a);
    reka.quit();
}

#[test]
fn controls() {
    let reka = Reka::start_with_bar("controls", "[bar]\nenabled = true");
    let a = Window::tile(1);
    reka.wait_focus(&a);
    wait_until("the bar", || !reka.cells("controls").is_empty());
    reka.click_cell("controls", 0);
    let panel = reka.wait_panel("controls");
    let place = rect(&panel);
    let work = reka.monitor().1;
    assert!(work.contains_rect(&place) && place.right() > work.right() - 60, "{place:?}");
    let part = |name: &str| rect(&reka.get("panel")["parts"][name]);
    for name in ["wifi", "bluetooth", "dark", "awake", "music", "lock", "settings"] {
        assert!(place.contains_rect(&part(name)), "{name}");
    }
    // It stays open while one changes things.
    let is_awake = || reka.get("panel")["awake"] == true;
    assert!(!is_awake());
    click(part("awake"));
    wait_until("the computer to stay awake", is_awake);
    click(part("awake"));
    wait_until("the usual", || !is_awake());
    // To the player, which replaces it.
    click(part("music"));
    reka.wait_panel("player");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.wait_focus(&a);
    // The same button closes it.
    reka.click_cell("controls", 0);
    reka.wait_panel("controls");
    reka.click_cell("controls", 0);
    reka.wait_no_panel();
    reka.wait_focus(&a);
    reka.quit();
}

/// Our title bar on a window, with the part of it that hides the buttons of the application.
fn title_bar(w: &Window) -> Option<Rect> {
    let all = window::all();
    let index = all.iter().position(|id| *id == w.id)?;
    let is_ours = |class: &str| ["RekaTitle", "RekaShadow", "RekaBorder"].contains(&class);
    let mut ours = all[..index].iter().rev().take_while(|id| is_ours(&window::class_name(**id)));
    let is_bar =
        |id: &&WindowId| window::class_name(**id) == "RekaTitle" && window::is_visible(**id);
    ours.find(is_bar).and_then(|id| window::outer_rect(*id))
}

/// One of the three buttons, from the left.
fn light(bar: Rect, index: i32, scale: f64) -> Rect {
    let place = |v: i32| (f64::from(v) * scale).round() as i32;
    Rect::new(bar.x + place(10 + 20 * index), bar.y + place(8), place(12), place(12))
}

#[test]
fn title_bars() {
    let config = CONFIG
        .replace("title-bars = false\nshadows = false", "title-bars = true\nshadows = true")
        .replace("[border]\nenabled = true", "[border]\nenabled = false")
        .replace("[bar]\nenabled = false", "[bar]\nenabled = true");
    let reka = Reka::start_with_config("title_bars", &config);
    let scale = monitors::list()[0].scale;
    let height = (28.0 * scale).round() as i32;
    let bounds = reka.monitor().0;
    let bar = || rect(&reka.bar().unwrap());

    // Over the title bar of the system, or above an application that draws its own one.
    let a = Window::tile(1);
    let left = reka.wait_in_place(&a);
    let caption = match window::caption(a.id, scale) {
        window::Caption::Standard(height) => height,
        other => panic!("{other:?}"),
    };
    let own = Rect { h: caption, ..left };
    wait_equal("a title bar", || title_bar(&a), Some(own));
    let b = Window::open("T2", Rect::new(130, 130, 500, 400), &["own-frame"]).focused();
    let place = wait("its place", || reka.rect(&b).filter(|r| r.x > left.x));
    let below = Rect { y: place.y + height, h: place.h - height, ..place };
    wait_equal("room above the application", || b.frame(), below);
    // Its buttons are 34 pixels high.
    wait_equal("its title bar", || title_bar(&b), Some(Rect { h: height + 34, ..place }));
    // Shadows let clicks through, and everything is still there after a while.
    let edge = Point { x: below.x + 1, y: below.bottom() - 10 };
    assert_eq!(window::at(edge), Some(b.id));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((b.frame(), title_bar(&b).map(|r| r.y)), (below, Some(place.y)));

    // The title gives the focus, and moves the window.
    reka.wait_focus(&b);
    click(Rect::new(own.center().x, own.center().y, 1, 1));
    reka.wait_focus(&a);
    stays("a click moves nothing", || a.frame() == left);
    let from = Point { x: left.center().x, y: left.y + 12 };
    let to = Point { x: place.right() - 60, y: place.center().y };
    move_mouse(from, from);
    uncover_title(from);
    send_mouse(MOUSEEVENTF_LEFTDOWN, 0);
    move_mouse(from, to);
    wait_until("the window to follow", || (a.frame().x - (left.x + to.x - from.x)).abs() <= 1);
    send_mouse(MOUSEEVENTF_LEFTUP, 0);
    wait_until("the tiles to swap", || reka.rect(&a) == Some(place) && reka.rect(&b) == Some(left));
    reka.wait_in_place(&a);
    let below = Rect { y: left.y + height, h: left.h - height, ..left };
    wait_equal("the other one", || b.frame(), below);

    // Green: the whole screen, and what is missing comes when the mouse reaches the top.
    click(light(left, 2, scale));
    let state = |w: &Window| reka.state(w).unwrap()["fullscreen"].clone();
    wait_until("the whole screen", || state(&b) == "managed" && b.frame() == bounds);
    wait_equal("no title bar", || title_bar(&b), None);
    let top = Point { x: bounds.center().x, y: bounds.y };
    move_mouse(Point { y: top.y + 300, ..top }, top);
    let called = Rect::new(bounds.x, bar().bottom(), bounds.w, height);
    wait_equal("the title bar", || title_bar(&b), Some(called));
    move_mouse(top, Point { y: top.y + 300, ..top });
    wait_equal("no title bar again", || title_bar(&b), None);
    move_mouse(Point { y: top.y + 300, ..top }, top);
    wait_equal("the title bar once more", || title_bar(&b), Some(called));
    click(light(called, 2, scale));
    wait_equal("its place", || b.frame(), below);

    // The title bar of the system is out of the screen meanwhile.
    reka.run("focus-right");
    reka.run("toggle-fullscreen");
    let whole = Rect { y: bounds.y - caption, h: bounds.h + caption, ..bounds };
    let alone = reka.monitors().len() == 1;
    wait_equal("everything but its title", || a.frame(), if alone { whole } else { bounds });
    reka.run("toggle-fullscreen");
    reka.wait_in_place(&a);

    // Yellow, then red.
    let bar_of = |w: &Window| wait("its title bar", || title_bar(w));
    click(light(bar_of(&a), 1, scale));
    wait_until("the window to be minimized", || window::is_minimized(a.id));
    wait_until("the other one to know", || reka.rect(&b).is_some());
    show(&a, SW_RESTORE);
    reka.wait_in_place(&a);
    let id = b.id;
    let red = light(bar_of(&b), 0, scale);
    click(red);
    wait_until("the window to close", || !window::exists(id));
    drop(b);
    reka.wait_in_place(&a);

    // Floating windows: as large as possible, then back. Its top edge can be pulled too.
    let f = Window::open("F1", Rect::new(200, 200, 500, 320), &[]).focused();
    let small = f.frame();
    wait_until("its title bar", || title_bar(&f).is_some_and(|r| r.y == small.y));
    let double_click = |at: Point| {
        let at = Rect::new(at.x, at.y, 1, 1);
        click(at);
        for flags in LEFT_BUTTON {
            send_mouse(flags, 0);
        }
    };
    // Once it is in front of the window.
    let middle = || {
        let bar = wait("its title bar", || title_bar(&f).filter(|bar| bar.y == f.frame().y));
        Point { x: bar.center().x, y: bar.y + 14 }
    };
    double_click(middle());
    let work = reka.monitor().1;
    wait_equal("all the room", || f.frame(), work.inset((7.0 * scale).round() as i32));
    std::thread::sleep(Duration::from_millis(600));
    double_click(middle());
    wait_equal("its size", || f.frame(), small);
    std::thread::sleep(Duration::from_millis(600));
    let from = Point { y: small.y + 1, ..middle() };
    move_mouse(from, from);
    uncover_title(from);
    send_mouse(MOUSEEVENTF_LEFTDOWN, 0);
    move_mouse(from, Point { y: from.y - 60, ..from });
    send_mouse(MOUSEEVENTF_LEFTUP, 0);
    let taller = Rect { y: small.y - 60, h: small.h + 60, ..small };
    wait_equal("the other size", || f.frame(), taller);
    assert_eq!(count_of("RekaTitle"), 2);
    reka.quit();
    assert_eq!((count_of("RekaTitle"), count_of("RekaShadow")), (0, 0));
}

/// Visible windows of a class.
fn count_of(class: &str) -> usize {
    let is_it = |id: &&WindowId| window::class_name(**id) == class && window::is_visible(**id);
    window::all().iter().filter(is_it).count()
}

#[test]
fn autostart() {
    if std::env::var_os("CI").is_none() {
        eprintln!("skipped: changes the settings of the user");
        return;
    }
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    assert!(!reka::autostart::is_enabled());
    reka::autostart::enable(Path::new(r"C:\some where\reka.exe")).unwrap();
    assert!(reka::autostart::is_enabled());
    for _ in 0..2 {
        reka::autostart::disable().unwrap();
        assert!(!reka::autostart::is_enabled());
    }
}

#[test]
fn the_taskbar_always_comes_back() {
    // SAFETY: the name is null-terminated.
    let Ok(taskbar) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }) else {
        eprintln!("skipped: there is no taskbar");
        return;
    };
    // SAFETY: plain queries.
    let is_visible = || unsafe { IsWindowVisible(taskbar) }.as_bool();
    // SAFETY: the structure is writable and its size is set.
    let options = || unsafe {
        let size = std::mem::size_of::<APPBARDATA>() as u32;
        SHAppBarMessage(ABM_GETSTATE, &mut APPBARDATA { cbSize: size, ..Default::default() })
    };
    if !is_visible() {
        eprintln!("skipped: the taskbar is not visible");
        return;
    }
    // The status bar has its own room, on the other side.
    let state = || (is_visible(), options(), system_work_area().bottom());
    let before = state();

    let reka = Reka::start_with_bar("taskbar", "");
    let bounds = reka.monitor().0;
    // Windows use the whole height of the screen, if the system lets them.
    let has_room = || is_wine() || reka.monitor().1.bottom() == bounds.bottom();
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    reka.run("toggle-taskbar");
    wait_until("the taskbar to go away", || !is_visible() && has_room());
    reka.wait_in_place(&a);
    // Explorer may show it again.
    // SAFETY: plain request.
    let _ = unsafe { ShowWindowAsync(taskbar, SW_SHOWNA) };
    wait_until("the taskbar to be there", is_visible);
    wait_until("the taskbar to go away again", || !is_visible());
    reka.run("toggle-taskbar");
    wait_equal("the taskbar is back", state, before);
    reka.wait_in_place(&a);
    reka.run("toggle-taskbar");
    wait_until("the taskbar to go away", || !is_visible());
    reka.quit();
    wait_equal("the taskbar is back after quitting", state, before);

    // The program is killed, then Windows is about to end.
    let hidden = |name| {
        let config = CONFIG.replace("hide-taskbar = false", "hide-taskbar = true");
        let reka = Reka::start_with_config(name, &config);
        wait_until("the taskbar to go away from the start", || !is_visible());
        reka
    };
    hidden("taskbar-kill").kill();
    wait_equal("the taskbar is back after a crash", state, before);
    let reka = hidden("taskbar-end");
    // SAFETY: no pointers involved.
    unsafe {
        let window = FindWindowW(w!("RekaTray"), None).unwrap();
        SendMessageW(window, WM_ENDSESSION, Some(WPARAM(1)), None);
    }
    wait_equal("the taskbar is back at the end", state, before);
    // Explorer does things in its own time.
    std::thread::sleep(Duration::from_millis(500));
    wait_equal("the taskbar is still there", state, before);
    stays("the taskbar is back for good", is_visible);
    reka.quit();
}

#[test]
fn status_bar() {
    let whole = system_work_area();
    let reka = Reka::start_with_bar("bar", WITH_BAR);
    let (bounds, work) = reka.monitor();
    let rect: Rect = serde_json::from_value(reka.bar().unwrap()["rect"].clone()).unwrap();
    assert_eq!((rect.y, rect.w), (whole.y, bounds.w));
    assert_eq!(work, Rect { y: rect.bottom(), h: whole.bottom() - rect.bottom(), ..whole });
    if !is_wine() {
        wait_until("the system to know", || system_work_area() == work);
    }

    // Windows go below, and the bar says what is going on.
    let a = Window::tile(1);
    assert_eq!(reka.wait_in_place(&a).y, work.y + GAP);
    wait_until("the title", || reka.texts("window") == ["T1"]);
    assert_eq!(reka.workspaces(), ["1"]);
    assert!(!reka.texts("clock")[0].is_empty());

    // Clicking on a workspace goes there, and gives the focus to its window.
    reka.run("focus-workspace 5");
    wait_until("workspace 5", || reka.workspaces() == ["1", "5"]);
    assert!(reka.texts("window").is_empty());
    reka.click_cell("workspaces", 0);
    wait_until("workspace 1", || reka.workspace() == 1);
    reka.wait_in_place(&a);
    reka.wait_focus(&a);

    // It makes room for fullscreen windows, and goes away on demand.
    reka.run("toggle-fullscreen");
    wait_until("the bar to hide", || reka.bar().unwrap()["visible"] == false);
    assert_eq!(reka.wait_in_place(&a), bounds);
    reka.run("toggle-fullscreen");
    wait_until("the bar to return", || reka.bar().unwrap()["visible"] == true);
    reka.run("toggle-bar");
    wait_until("no bar", || reka.bar().is_none());
    wait_until("the whole screen", || reka.monitor().1 == whole);
    reka.wait_in_place(&a);
    reka.run("toggle-bar");
    wait_until("the bar again", || reka.bar().is_some());
    assert_eq!(reka.monitor().1, work);
    reka.quit();
    wait_until("the room to be given back", || system_work_area() == whole);

    // Even without a clean exit.
    let reka = Reka::start_with_bar("bar-kill", WITH_BAR);
    if !is_wine() {
        wait_until("the system to know", || system_work_area() == work);
    }
    reka.kill();
    wait_until("the room to be given back after a crash", || system_work_area() == whole);
}

#[test]
fn window_icons() {
    let config =
        format!("[workspaces.5]\nname = 'web'\n[workspaces.7]\npersistent = true\n{WITH_BAR}");
    let reka = Reka::start_with_bar("icons", &config);
    let (a, b) = (Window::tile(1), Window::tile(2));
    reka.wait_focus(&b);
    let icons = || {
        let cells = reka.cells("workspaces").into_iter();
        cells.filter(|cell| !cell["icon"].is_null()).collect::<Vec<_>>()
    };
    wait_equal("the icons", || icons().len(), 2);
    wait_until("the pictures", || icons().iter().all(|icon| icon["picture"] == true));
    assert!(icons()[0]["icon"].as_str().unwrap().contains("testwin.exe"), "{}", icons()[0]);
    click(rect(&icons()[0]));
    reka.wait_focus(&a);
    reka.wait_in_place(&a);

    // From another workspace, and out of the taskbar.
    reka.run("focus-workspace 5");
    wait_equal("the workspaces", || reka.workspaces().join(" "), "1 web 7".into());
    click(rect(&icons()[1]));
    reka.wait_focus(&b);
    show(&a, SW_SHOWMINNOACTIVE);
    // After the others.
    wait_until("the window to be minimized", || reka.rect(&a).is_none());
    wait_equal("the icons", || icons().len(), 2);
    click(rect(&icons()[1]));
    reka.wait_focus(&a);
    reka.wait_in_place(&a);

    // It came back where it was.
    let middle = [MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP];
    click_with(rect(&icons()[0]), middle);
    wait_until("the window to close", || !window::exists(a.id));
    wait_equal("one icon", || icons().len(), 1);
    reka.quit();
}

#[test]
fn calendar_and_power_menu() {
    let reka = Reka::start_with_bar("panels", WITH_BAR);
    let a = Window::tile(1);
    reka.wait_focus(&a);
    let work = reka.monitor().1;

    wait_until("the clock", || !reka.cells("clock").is_empty());
    reka.click_cell("clock", 0);
    let calendar = reka.wait_panel("calendar");
    assert!(work.contains_rect(&rect(&calendar)), "{calendar}");
    assert!(calendar["title"].as_str().unwrap().len() > 5, "{calendar}");
    let month = || {
        let month = reka.get("panel")["month"].clone();
        month[0].as_i64().unwrap_or_default() * 12 + month[1].as_i64().unwrap_or_default()
    };
    let current = month();
    click(rect(&calendar["parts"]["next"]));
    wait_equal("the next month", month, current + 1);
    click(rect(&calendar["parts"]["previous"]));
    wait_equal("the month", month, current);
    press(&[VK_UP]);
    wait_equal("the year before", month, current - 12);
    press(&[VK_NEXT]);
    wait_equal("one month later", month, current - 11);
    press(&[VK_HOME]);
    wait_equal("the current month", month, current);
    // The clock closes it too.
    reka.click_cell("clock", 0);
    reka.wait_no_panel();
    reka.wait_focus(&a);

    // Nothing else can be tried there.
    let awake = || reka.cells("power").len() == 2;
    assert!(!awake());
    reka.click_cell("power", 0);
    let menu = reka.wait_panel("power");
    assert!(work.contains_rect(&rect(&menu)), "{menu}");
    let row = || {
        let rows = reka.get("panel")["rows"].as_array().cloned().unwrap_or_default();
        rows.into_iter().find(|row| row["label"] == "Rester éveillé").unwrap()
    };
    assert_eq!(row()["checked"], false);
    click(rect(&row()));
    reka.wait_no_panel();
    wait_until("the cup", awake);
    assert_eq!(reka.cells("power")[0]["icon"], "Awake");
    reka.run("show-power-menu");
    reka.wait_panel("power");
    assert_eq!(row()["checked"], true);
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.click_cell("power", 0);
    wait_until("no cup", || !awake());
    reka.wait_focus(&a);
    reka.quit();
}

#[test]
fn modules() {
    let options = r#"[bar]
        enabled = true
        left = []
        center = []
        right = ["custom:hello", "custom:random", "custom:broken", "disk", "traffic", "clock"]
        [bar.custom.hello]
        command = "echo Hello&& echo again"
        label = "Say"
        click = "focus-workspace 3"
        [bar.custom.random]
        command = 'cmd /c "echo %TIME% %RANDOM%"'
        [bar.custom.broken]
        command = "echo no& exit 1"
        interval = 1"#;
    let reka = Reka::start_with_config("modules", options);
    let text = |module: &str| {
        let cells = reka.cells(module);
        cells.first().map(|cell| cell["text"].as_str().unwrap().to_owned())
    };
    let (hello, random) = ("custom:hello", "custom:random");
    wait_equal("the text of the command", || text(hello), Some("Say Hello".into()));
    wait_until("the other one", || text(random).is_some_and(|text| text.contains(':')));
    if is_wine() {
        // It gives no seconds, and draws the same number during one of them.
        std::thread::sleep(Duration::from_millis(1100));
    }
    wait_until("the disk", || text("disk").is_some_and(|text| text.ends_with('o')));
    wait_until("the traffic", || {
        let rates = reka.cells("traffic");
        rates.len() == 2 && rates.iter().all(|rate| rate["text"].as_str().unwrap().ends_with("o/s"))
    });

    // Everything is there, and stays in place. Clicking on it asks again, unless it has
    // something else to do.
    let before = text(random);
    reka.click_cell(random, 0);
    wait_until("another number", || text(random) != before);
    reka.click_cell(hello, 0);
    let is_there = || {
        let workspaces = reka.get("workspaces");
        workspaces.as_array().unwrap().iter().any(|w| w["id"] == 3 && w["focused"] == true)
    };
    wait_until("workspace 3", is_there);
    assert_eq!(text("custom:broken"), None);
    assert!(reka.log().contains("bar.custom.broken: failed"), "{}", reka.log());

    // Only what is in the bar runs.
    reka.configure(&options.replace("echo Hello", "echo Bye").replace("\"custom:random\", ", ""));
    wait_equal("the new text", || text(hello), Some("Say Bye".into()));
    assert_eq!(text(random), None);
    reka.quit();
}

/// Most of it needs a sound card, even a virtual one: the computers of GitHub have none.
#[test]
fn mixer() {
    let options = "[bar]\nenabled = true\nright = ['volume']";
    let reka = Reka::start_with_bar("mixer", options);
    let work = reka.monitor().1;
    let a = Window::open("T1", Rect::new(130, 130, 400, 300), &[]).focused();
    reka.wait_focus(&a);
    let rows = || reka.get("panel")["rows"].as_array().cloned().unwrap_or_default();

    let deadline = Instant::now() + Duration::from_secs(2);
    while reka.cells("volume").is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if reka.cells("volume").is_empty() {
        assert!(std::env::var_os("REKA_SOUND").is_none(), "there should be a sound card");
        eprintln!("only partly tested: no sound card");
        reka.run("show-mixer");
        let panel = reka.wait_panel("mixer");
        assert!(work.contains_rect(&rect(&panel)), "{panel}");
        assert_eq!(rows().len(), 1);
        assert_eq!(rows()[0]["settings"], true);
        press(&[VK_ESCAPE]);
        reka.wait_no_panel();
        reka.wait_focus(&a);
        return reka.quit();
    }

    let noisy = Window::open("T2", Rect::new(160, 160, 400, 300), &["sound"]).focused();
    reka.click_cell("volume", 0);
    reka.wait_panel("mixer");
    let is_app = |row: &Value| {
        row["program"].as_str().is_some_and(|program| program.ends_with("testwin.exe"))
    };
    let app = || rows().into_iter().find(is_app).unwrap_or_default();
    assert!(work.contains_rect(&rect(&reka.wait_panel("mixer"))), "{}", reka.get("panel"));
    let percent = |row: Value| row["percent"].as_i64().unwrap_or_default();
    press(&[VK_HOME]);
    let master = || percent(rows()[0].clone());
    let is_known = || rows()[0]["percent"].is_number() && rows()[0]["selected"] == true;
    wait_until("the volume of everything", is_known);
    let before = master();
    // This version of Wine does not know the applications, and is always as loud.
    if !is_wine() {
        wait_until("the application", || app() != Value::Null);
        // The description of the program, which is the same for all of ours.
        assert_eq!(app()["percent"], 100);
        assert_eq!(app()["name"], "Reka, gestionnaire de fenêtres");

        // A quarter of the way.
        let slider = rect(&json!({ "rect": app()["slider"] }));
        click(Rect { w: slider.w / 2, ..slider });
        wait_until("a quarter", || (24..=26).contains(&percent(app())));
        press(&[VK_M]);
        wait_until("silence", || app()["muted"] == true);
        press(&[VK_RIGHT]);
        wait_until("some more", || (29..=31).contains(&percent(app())) && app()["muted"] == false);
        // This is not only what was asked.
        press(&[VK_ESCAPE]);
        reka.wait_no_panel();
        reka.run("show-mixer");
        reka.wait_panel("mixer");
        wait_until("the same volume", || (29..=31).contains(&percent(app())));

        // The only output is chosen again, which changes nothing.
        // SAFETY: no pointers involved. This thread ends with the test.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap() };
        let devices = audio::outputs("").unwrap();
        audio::set_output(&devices[0].id).unwrap();
        wait_until("the same volume", || (29..=31).contains(&percent(app())));

        // Everything at once, like the bar.
        press(&[VK_HOME]);
        wait_until("the first line", || rows()[0]["selected"] == true);
        press(&[VK_LEFT]);
        let quieter = (before - 5).max(0);
        wait_equal("the volume", master, quieter);
        press(&[VK_RIGHT]);
        wait_equal("the volume again", master, before.max(5));

        // The keys of the keyboard go step by step, and a bubble says where it is.
        press(&[VK_ESCAPE]);
        reka.wait_no_panel();
        let start = u8::try_from(before.max(5)).unwrap();
        let said = |percent: u8, muted: bool| {
            let bubble = reka.wait_panel("volume");
            assert!(work.contains_rect(&rect(&bubble)), "{bubble}");
            let read = || {
                let panel = reka.get("panel");
                (panel["percent"].as_u64(), panel["muted"].as_bool())
            };
            wait_equal("the bubble", read, (Some(percent.into()), Some(muted)));
        };
        let quieter = step_volume(start, false);
        reka.run("volume-down");
        said(quieter, false);
        reka.run("volume-up");
        said(step_volume(quieter, true), false);
        reka.run("toggle-mute");
        said(step_volume(quieter, true), true);
        reka.run("toggle-mute");
        said(step_volume(quieter, true), false);
        assert_eq!(window::foreground(), Some(noisy.id));
        wait_until("the bubble to go away", || reka.get("panel").is_null());

        // Applications come and go.
        drop(noisy);
        reka.wait_focus(&a);
        reka.run("show-mixer");
        reka.wait_panel("mixer");
        let is_there = || rows()[0]["percent"].is_number().then(|| app() != Value::Null);
        wait_until("the end of the application", || is_there() == Some(false));
        press(&[VK_ESCAPE]);
        reka.wait_no_panel();
        let other = Window::open("T3", Rect::new(160, 160, 400, 300), &["sound"]).focused();
        reka.run("show-mixer");
        reka.wait_panel("mixer");
        wait_until("another application", || is_there() == Some(true));

        // Even the service that manages sound can restart.
        press(&[VK_ESCAPE]);
        reka.wait_no_panel();
        drop(other);
        reka.wait_focus(&a);
        let restart = "Restart-Service Audiosrv -Force";
        let done = Command::new("powershell").args(["-NoProfile", "-Command", restart]).status();
        assert!(done.unwrap().success());
        wait_until("the volume, once more", || !reka.cells("volume").is_empty());
        let _last = Window::open("T4", Rect::new(160, 160, 400, 300), &["sound"]).focused();
        reka.run("show-mixer");
        reka.wait_panel("mixer");
        wait_until("applications, once more", || is_there() == Some(true));
    }
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    reka.quit();
}

/// The levels of the music follow what is heard.
#[test]
fn visualizer() {
    if std::env::var_os("REKA_SOUND").is_none() || is_wine() {
        eprintln!("skipped: needs Windows and a sound card");
        return;
    }
    let config =
        "[bar]\nenabled = true\nright = ['music']\nmusic-buttons = true\nvisualizer = true";
    let reka = Reka::start_with_bar("visualizer", config);
    let _player = Window::open("T1", Rect::new(60, 170, 320, 240), &["music", "tone=440"]);
    let find = |icon: &str| {
        reka.cells("music").into_iter().find(|cell| cell["icon"] == icon).unwrap_or_default()
    };
    let levels = || -> Vec<i64> {
        let levels = find("Levels")["levels"].as_array().cloned().unwrap_or_default();
        levels.iter().map(|level| level.as_i64().unwrap()).collect()
    };
    let is_heard = || {
        let levels = levels();
        // This tone is in the middle.
        levels.len() == 8 && levels[3] > 90 && levels[0] < 50 && levels[7] < 50
    };
    wait_until("the tone", is_heard);
    let used = reka.cpu_usage(Duration::from_secs(3));
    eprintln!("with music: {used:.1}% of a processor");
    assert!(used < 25.0);

    // The buttons stay where they are during a pause.
    let before = rect(&find("Pause"));
    click(before);
    wait_until("the pause", || find("Play") != Value::Null);
    wait_equal("silence", levels, vec![0; 8]);
    // Both pictures do not have the same width.
    assert!(rect(&find("Play")).x.abs_diff(before.x) <= 2, "{before:?} {}", find("Play"));
    click(rect(&find("Play")));
    wait_until("the tone again", is_heard);

    reka.configure(&config.replace("visualizer = true", "visualizer = false"));
    wait_until("no levels", || find("Levels") == Value::Null && find("Pause") != Value::Null);
    reka.quit();
}

/// It runs for weeks: whatever it uses must be given back.
#[test]
fn keeps_nothing() {
    let reka = Reka::start_with_bar("keeps_nothing", WITH_BAR);
    let first = Window::tile(1);
    reka.wait_focus(&first);
    wait_until("the programs", || reka.log().contains("programs"));
    let panels = ["launcher", "overview", "player", "mixer", "calendar", "themes", "power-menu"];
    let live = |rounds: usize| {
        for round in 0..rounds {
            let window = Window::tile(2);
            reka.wait_focus(&window);
            reka.run("show-binds");
            reka.wait_panel("binds");
            for panel in panels {
                reka.run(&format!("show-{panel}"));
                reka.wait_panel(panel.trim_end_matches("-menu"));
            }
            reka.run(&format!("show-{}", panels[panels.len() - 1]));
            reka.wait_no_panel();
            reka.run("toggle-layout");
            reka.run(&format!("move-to-workspace {}", 2 + round % 5));
            reka.run("toggle-scratchpad");
            reka.run("toggle-scratchpad");
            reka.run("focus-workspace 1");
            drop(window);
            reka.wait_focus(&first);
        }
    };
    let usage = || {
        // Panels may still be fading out.
        let usages = std::iter::repeat_with(|| {
            std::thread::sleep(Duration::from_millis(100));
            reka.usage()
        });
        usages.take(15).min_by_key(|usage| usage.memory).unwrap()
    };
    let rounds = std::env::var("REKA_ROUNDS").ok().and_then(|text| text.parse().ok());
    let rounds = rounds.unwrap_or(if is_wine() { 2 } else { 10 });
    // What is only made once does not count.
    live(rounds.min(4));
    let before = usage();
    live(rounds);
    let halfway = usage();
    live(rounds);
    let after = usage();
    eprintln!("usage, every {rounds} rounds:\n  {before:?}\n  {halfway:?}\n  {after:?}");
    if !is_wine() {
        // Less than one per round. The system keeps threads for later, each one with two
        // handles, which does not matter as long as nothing blocks them.
        let kept = after.idle.saturating_sub(before.idle);
        assert!(after.handles < before.handles + 2 * kept + 16);
        assert!(after.gdi < before.gdi + 16);
        assert!(after.user < before.user + 16);
        // The system has caches, which it empties when it likes.
        assert!(after.memory < before.memory + (24 << 20));
    }
    reka.quit();
}

/// What each thing leaves behind: this is where to look when the previous test fails.
#[test]
fn costs() {
    let Some(rounds) = std::env::var("REKA_ROUNDS").ok().and_then(|text| text.parse().ok()) else {
        eprintln!("skipped: set REKA_ROUNDS");
        return;
    };
    let reka = Reka::start_with_bar("costs", WITH_BAR);
    let first = Window::tile(1);
    reka.wait_focus(&first);
    wait_until("the programs", || reka.log().contains("programs"));
    let open = |panel: &str| {
        reka.run(&format!("show-{panel}"));
        reka.wait_panel(panel.trim_end_matches("-menu"));
        reka.run(&format!("show-{panel}"));
        reka.wait_no_panel();
    };
    let another_window = || {
        let window = Window::tile(2);
        reka.wait_focus(&window);
        drop(window);
        reka.wait_focus(&first);
    };
    let panels =
        ["binds", "launcher", "overview", "player", "mixer", "calendar", "themes", "power-menu"];
    for _ in 0..3 {
        panels.iter().for_each(|panel| open(panel));
        another_window();
    }
    let measure = || {
        std::thread::sleep(Duration::from_secs(1));
        let process = HANDLE(reka.process.as_raw_handle());
        let mut kinds = handle_kinds(process);
        // SAFETY: the handle is open.
        kinds.extend(waits(unsafe { GetProcessId(process) }));
        (reka.usage(), kinds)
    };
    let mut before = measure();
    let mut tell = |what: &str| {
        let now = measure();
        let mut kinds = now.1.clone();
        before.1.iter().for_each(|(kind, count)| *kinds.entry(kind.clone()).or_default() -= count);
        kinds.retain(|_, count| *count != 0);
        let kib = (now.0.memory as i64 - before.0.memory as i64) / 1024;
        eprintln!("cost of {what}: {kib} KiB, handles: {kinds:?}");
        before = now;
    };
    std::thread::sleep(Duration::from_secs(20));
    tell("20 seconds");
    if std::env::var_os("REKA_SOUND").is_some() {
        // It is read all the time while it is open.
        reka.run("show-mixer");
        reka.wait_panel("mixer");
        std::thread::sleep(Duration::from_secs(20));
        tell("20 seconds of mixer");
        reka.run("show-mixer");
        reka.wait_no_panel();
        std::thread::sleep(Duration::from_secs(60));
        tell("a minute of rest");
    }
    for panel in panels {
        (0..rounds).for_each(|_| open(panel));
        tell(&format!("{rounds} {panel}"));
    }
    (0..rounds).for_each(|_| another_window());
    tell(&format!("{rounds} windows"));
    for round in 0..rounds {
        reka.run(&format!("focus-workspace {}", 2 + round % 5));
        reka.run("focus-workspace 1");
    }
    tell(&format!("{rounds} workspaces"));
    reka.quit();

    // Questions about sound, asked from here.
    if std::env::var_os("REKA_SOUND").is_none() {
        return;
    }
    // SAFETY: no pointers involved. This thread ends with the test.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
    let ask = |what: &str, question: &dyn Fn()| {
        // SAFETY: no preconditions.
        let kinds = || handle_kinds(unsafe { GetCurrentProcess() });
        (0..5).for_each(|_| question());
        let before = kinds();
        (0..200).for_each(|_| question());
        let mut kinds = kinds();
        before.iter().for_each(|(kind, count)| *kinds.entry(kind.clone()).or_default() -= count);
        kinds.retain(|_, count| *count != 0);
        eprintln!("cost of 200 {what}: {kinds:?}");
    };
    let open = || Audio::current(None, || ()).unwrap();
    let audio = open();
    ask("outputs", &|| drop(audio::output().unwrap()));
    ask("identifiers", &|| drop(audio::id(&audio::output().unwrap()).unwrap()));
    ask("lists of outputs", &|| drop(audio::outputs("").unwrap()));
    ask("volumes", &|| {
        audio.read().unwrap();
    });
    ask("mixers", &|| drop(audio.mixer(&mut Default::default())));
    ask("openings", &|| drop(open()));
}

/// How many handles of each kind a process has. None in Wine, which does not know.
fn handle_kinds(process: HANDLE) -> BTreeMap<String, i32> {
    const HANDLES: PROCESSINFOCLASS = PROCESSINFOCLASS(51);
    const TYPE: OBJECT_INFORMATION_CLASS = OBJECT_INFORMATION_CLASS(2);
    #[repr(C)]
    struct Entry {
        handle: *mut c_void,
        counts: [usize; 2],
        access: u32,
        kind: u32,
        attributes: [u32; 2],
    }
    let mut list = vec![0usize; 1 << 16];
    let mut kinds = BTreeMap::new();
    // SAFETY: the sizes are those of the buffers. The system writes the number of entries, a
    // reserved value and the entries, then a text that points to the same buffer.
    unsafe {
        let (buffer, size) = (list.as_mut_ptr(), size_of_val(&list[..]) as u32);
        let status = NtQueryInformationProcess(process, HANDLES, buffer.cast(), size, &mut 0);
        if status.is_err() {
            return kinds;
        }
        for entry in std::slice::from_raw_parts(buffer.add(2).cast::<Entry>(), *buffer) {
            let (from, ours) = (HANDLE(entry.handle), GetCurrentProcess());
            let mut copy = HANDLE::default();
            let copied =
                DuplicateHandle(process, from, ours, &mut copy, 0, false, DUPLICATE_SAME_ACCESS);
            let mut name = format!("kind {}", entry.kind);
            let mut info = [0usize; 128];
            let size = size_of_val(&info) as u32;
            let into = Some(info.as_mut_ptr().cast());
            if copied.is_ok() && NtQueryObject(Some(copy), TYPE, into, size, None).is_ok() {
                name = (*info.as_ptr().cast::<UNICODE_STRING>()).Buffer.to_string().unwrap();
            }
            if name == "Thread" {
                name = thread_name(process, copy);
            }
            if copied.is_ok() {
                let _ = CloseHandle(copy);
            }
            *kinds.entry(name).or_default() += 1;
        }
    }
    kinds
}

/// How many threads of a process wait for each reason, by number. For those that belong to the
/// system, 15 means that there is nothing to do, and anything else that something blocks them.
fn waits(pid: u32) -> BTreeMap<String, i32> {
    let mut waits = BTreeMap::new();
    let mut buffer = vec![0u64; 1 << 18];
    let size = size_of_val(&buffer[..]) as u32;
    let mut at = buffer.as_mut_ptr().cast::<u8>();
    // SAFETY: the size is the one of the buffer. The system writes one entry for each process,
    // followed by its threads, and tells where the next one is.
    unsafe {
        if NtQuerySystemInformation(SystemProcessInformation, at.cast(), size, &mut 0).is_err() {
            return waits;
        }
        loop {
            // Wine does not align them.
            let process = at.cast::<SYSTEM_PROCESS_INFORMATION>().read_unaligned();
            if process.UniqueProcessId.0 as usize == pid as usize {
                let first = at.add(size_of::<SYSTEM_PROCESS_INFORMATION>());
                let first = first.cast::<SYSTEM_THREAD_INFORMATION>();
                for n in 0..process.NumberOfThreads as usize {
                    let reason = first.add(n).read_unaligned().WaitReason;
                    *waits.entry(format!("wait {reason}")).or_default() += 1;
                }
            }
            if process.NextEntryOffset == 0 {
                return waits;
            }
            at = at.add(process.NextEntryOffset as usize);
        }
    }
}

/// What a thread of a process is called, which library started it, and whether it ended.
fn thread_name(process: HANDLE, thread: HANDLE) -> String {
    let (mut start, mut path) = (0usize, [0u16; 260]);
    // SAFETY: the sizes are those of the buffers, and the name is freed after its last use.
    unsafe {
        let name = GetThreadDescription(thread).map_or_else(
            |_| String::new(),
            |text| {
                let name = text.to_string().unwrap_or_default();
                LocalFree(Some(HLOCAL(text.0.cast())));
                name
            },
        );
        let (size, into) = (size_of_val(&start) as u32, (&raw mut start).cast());
        let _ =
            NtQueryInformationThread(thread, ThreadQuerySetWin32StartAddress, into, size, &mut 0);
        let length = GetMappedFileNameW(process, start as *const c_void, &mut path);
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let library = path.rsplit('\\').next().unwrap_or_default();
        let state = if WaitForSingleObject(thread, 0) == WAIT_OBJECT_0 { "ended" } else { "runs" };
        format!("Thread {name} {library}+{:x} {state}", start & 0xf_ffff)
    }
}

/// What a process uses.
#[derive(Debug)]
struct Usage {
    handles: u32,
    /// Threads of the system that have nothing to do.
    idle: u32,
    gdi: u32,
    user: u32,
    /// In bytes, without what it shares with others.
    memory: usize,
}

/// It is always there, so it must cost nothing.
#[test]
fn rests() {
    let reka = Reka::start_with_bar("rests", WITH_BAR);
    let windows = [1, 2, 3].map(Window::tile);
    reka.wait_focus(&windows[2]);
    wait_until("the bar", || !reka.cells("clock").is_empty());
    // The first seconds are busy with the list of programs.
    wait_until("the programs", || reka.log().contains("programs"));
    let used = reka.cpu_usage(Duration::from_secs(4));
    eprintln!("at rest: {used:.1}% of a processor");
    assert!(used < 10.0);
    reka.quit();
}

#[test]
fn themes() {
    // With something of the user after the theme.
    let options = "theme = 'nord' # froid\n[bar]\nenabled = true\n# à moi";
    let reka = Reka::start_with_config("themes", options);
    let a = Window::tile(1);
    reka.wait_focus(&a);
    let worn = || {
        let theme = reka.get("theme");
        let palette: Vec<String> = ["base", "accent", "text"]
            .map(|name| theme["colors"][name].as_str().unwrap().to_owned())
            .to_vec();
        (theme["name"].as_str().unwrap().to_owned(), palette)
    };
    let expected = |theme: Theme, palette: Palette| {
        let colors = [palette.base, palette.accent, palette.text].map(|c| c.to_string());
        (theme.to_string(), colors.to_vec())
    };
    let around = Around { is_light: appearance::is_light(), tints: None };
    let known = |theme: Theme| expected(theme, theme.colors(&around));
    let file = || std::fs::read_to_string(reka.dir.join("config.toml")).unwrap();
    let before = file();
    assert_eq!(worn(), known(Theme::Nord));

    // Going through them changes everything, but not the file.
    reka.run("show-themes");
    let panel = reka.wait_panel("themes");
    assert_eq!((&panel["kept"], &panel["chosen"]), (&json!("nord"), &json!("nord")));
    assert!(reka.monitor().0.contains_rect(&rect(&panel)), "{panel}");
    press(&[VK_RIGHT]);
    wait_equal("the next theme", worn, known(Theme::Oled));
    press(&[VK_D]);
    wait_equal("the first one with this initial", worn, known(Theme::Dracula));
    let place = |theme: Theme| {
        let panel = reka.get("panel");
        let all = panel["themes"].as_array().unwrap().clone();
        rect(all.iter().find(|t| t["name"] == theme.to_string()).unwrap())
    };
    click(place(Theme::Gruvbox));
    wait_equal("the clicked one", worn, known(Theme::Gruvbox));
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    wait_equal("the first theme", worn, known(Theme::Nord));
    assert_eq!(file(), before);
    reka.wait_focus(&a);

    // Until one of them is kept.
    reka.run("show-themes");
    reka.wait_panel("themes");
    click(place(Theme::Kanagawa));
    wait_equal("the clicked one", worn, known(Theme::Kanagawa));
    click(place(Theme::Kanagawa));
    reka.wait_no_panel();
    let written = |theme: Theme| before.replace("'nord'", &format!("\"{theme}\""));
    wait_equal("the new file", file, written(Theme::Kanagawa));
    // Also once the panel is gone.
    stays("the theme that was kept", || worn() == known(Theme::Kanagawa));

    // Closing it in any other way changes nothing.
    reka.run("show-themes");
    reka.wait_panel("themes");
    press(&[VK_HOME]);
    wait_equal("the first theme of the list", worn, known(Theme::ALL[0]));
    reka.run("show-binds");
    reka.wait_panel("binds");
    wait_equal("the theme that was kept", worn, known(Theme::Kanagawa));
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();

    // From the wallpaper, whatever it is here.
    let tints = wallpaper::look(wallpaper::current()).recv().unwrap();
    reka.run("set-theme wallpaper");
    let colors = expected(Theme::Wallpaper, tints.palette(false));
    wait_equal("the colors of the wallpaper", worn, colors);
    assert_eq!(file(), written(Theme::Wallpaper));
    reka.run("set-theme nord");
    wait_equal("the first theme", worn, known(Theme::Nord));
    reka.quit();
}

#[test]
fn music() {
    let options = "[bar]\nenabled = true\nmusic-buttons = true\nright = ['music', 'clock']";
    let reka = Reka::start_with_bar("music", options);
    assert!(reka.cells("music").is_empty());
    reka.run("show-player");
    let player = reka.wait_panel("player");
    assert!(player["song"].is_null());
    assert!(reka.monitor().1.contains_rect(&rect(&player)), "{player}");
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();
    if is_wine() {
        eprintln!("skipped: needs Windows");
        return;
    }
    let _player = Window::open("F1", Rect::new(60, 70, 320, 240), &["music"]);
    let song = || reka.texts("music").concat();
    let icon = || reka.cells("music").get(1).map(|c| c["icon"].clone()).unwrap_or_default();
    wait_until("the song", || song() == "One More Time  Daft Punk");
    wait_until("the pause button", || icon() == "Pause");
    reka.click_cell("music", 1);
    wait_until("the play button", || icon() == "Play");
    reka.click_cell("music", 1);
    wait_until("the pause button again", || icon() == "Pause");
    reka.click_cell("music", 2);
    wait_until("the next song", || song() == "Aerodynamic  Daft Punk");
    // After the levels, if there is a sound card.
    let title = || reka.cells("music").pop().unwrap();
    let icon = || title()["icon"].as_str().unwrap_or_default().to_owned();
    wait_until("the picture", || icon().starts_with("Cover("));

    // The title opens the player.
    click(rect(&title()));
    let player = reka.wait_panel("player");
    let song = |field: &str| reka.get("panel")["song"][field].clone();
    assert_eq!(song("title"), "Aerodynamic");
    assert_eq!(song("album"), "Discovery");
    assert_eq!(song("length"), "3:20");
    assert_eq!(song("cover"), true);
    let position = || {
        let text = song("position").as_str().unwrap_or_default().to_owned();
        let (minutes, seconds) = text.split_once(':').unwrap();
        minutes.parse::<u32>().unwrap() * 60 + seconds.parse::<u32>().unwrap()
    };
    assert!((30..60).contains(&position()), "{}", position());
    let before = position();
    wait_until("the song to go on", || position() > before);
    click(rect(&player["parts"]["progress"]));
    wait_until("the middle of the song", || (98..120).contains(&position()));
    // Held by the mouse, it waits.
    let track = rect(&player["parts"]["progress"]);
    let at = |percent: i32| Point { x: track.x + track.w * percent / 100, y: track.center().y };
    move_mouse(at(50), at(50));
    send_mouse(MOUSEEVENTF_LEFTDOWN, 0);
    move_mouse(at(50), at(80));
    wait_until("the position under the mouse", || (158..=161).contains(&position()));
    let held = position();
    stays("held by the mouse", || position() == held);
    send_mouse(MOUSEEVENTF_LEFTUP, 0);
    stays("the song goes on from there", || (held..held + 20).contains(&position()));
    wait_until("the song to move", || position() > held);
    press(&[VK_SPACE]);
    wait_until("a pause from the keyboard", || song("playing") == false);
    let before = position();
    stays("the song is paused", || position() == before);
    press(&[VK_ESCAPE]);
    reka.wait_no_panel();

    drop(_player);
    wait_until("silence", || reka.cells("music").is_empty());
    reka.quit();
}

/// The outer edge of the border around a window. None without a border, or if something
/// is between them.
fn border(w: &Window) -> Option<Rect> {
    let all = window::all();
    let index = all.iter().position(|id| *id == w.id)?;
    let strips: Vec<Rect> = all[..index]
        .iter()
        .rev()
        .take_while(|id| window::class_name(**id) == "RekaBorder")
        .filter(|id| window::is_visible(**id))
        .filter_map(|id| window::outer_rect(*id))
        .collect();
    let [top, bottom, left, right] = {
        let mut strips: [Rect; 4] = strips.try_into().ok()?;
        // The two long ones first, whatever their order in front of each other.
        strips.sort_by_key(|r| (-r.w, r.y, r.x));
        strips
    };
    let edges = [top.bottom() == left.y, left.bottom() == bottom.y, right.right() == top.right()];
    edges.iter().all(|e| *e).then(|| Rect::new(top.x, top.y, top.w, bottom.bottom() - top.y))
}

#[test]
fn scratchpad() {
    let reka = Reka::start_with_bar("scratchpad", WITH_BAR);
    let work = reka.monitor().1;
    let [a, b, c] = [1, 2, 3].map(|n| {
        let w = Window::tile(n);
        reka.wait_focus(&w);
        w
    });
    let float = Rect::new(work.x + 40, work.y + 40, 260, 160);
    let d = Window::open("F4", float, &[]).focused();
    reka.wait_focus(&d);
    reka.run("move-to-scratchpad");
    reka.wait_hidden(&d);
    reka.wait_focus(&c);
    reka.run("move-to-scratchpad");
    reka.wait_hidden(&c);
    reka.wait_focus(&b);
    let below = (reka.wait_in_place(&a), reka.wait_in_place(&b));

    // Over the others, which do not move.
    let bar = || reka.bar().unwrap_or_default()["cells"].clone();
    let is_open = || bar().as_array().unwrap().iter().any(|cell| cell["icon"] == "Layers");
    wait_until("its button", is_open);
    let on_top = |w: &Window, p: Point| window::at(p) == Some(w.id);
    let show = || {
        reka.run("toggle-scratchpad");
        reka.wait_focus(&c);
        let frame = reka.wait_in_place(&c);
        assert!((frame.center().x - work.center().x).abs() <= 1, "{frame:?} in {work:?}");
        assert!(frame.w < work.w && frame.h < work.h && frame.x > work.x, "{frame:?} in {work:?}");
        wait_until("the tile to be in front", || on_top(&c, frame.center()));
        wait_until("the floating window to be above it", || on_top(&d, d.frame().center()));
        assert_eq!((a.frame(), b.frame()), below);
        frame
    };
    let frame = show();
    for w in [&d, &c] {
        reka.run("switch-focus-floating");
        reka.wait_focus(w);
        // The tile comes to the front when its application wants.
        std::thread::sleep(Duration::from_millis(150));
        wait_until("the floating window to be above it", || on_top(&d, d.frame().center()));
        stays("the floating window stays above", || on_top(&d, d.frame().center()));
    }
    reka.run("toggle-scratchpad");
    reka.wait_hidden(&c);
    reka.wait_hidden(&d);
    reka.wait_focus(&b);

    // Clicking outside of it closes it too.
    show();
    let side = Rect::new(below.0.x + 2, frame.center().y, (frame.x - below.0.x - 4).max(2), 2);
    click(side);
    reka.wait_focus(&a);
    reka.wait_hidden(&c);

    // From the bar, and back to the workspace.
    let button = || {
        let cells = reka.cells("workspaces");
        rect(cells.iter().find(|cell| cell["icon"] == "Layers").unwrap())
    };
    click(button());
    reka.wait_focus(&c);
    reka.run("move-to-scratchpad");
    wait_equal("the workspace of the window", || reka.state(&c).unwrap()["workspace"].clone(), {
        json!(1)
    });
    reka.wait_focus(&c);
    reka.wait_in_place(&c);
    reka.wait_hidden(&d);
    assert!(is_open());
    d.close();
    wait_until("the button to go away", || !is_open());
    reka.quit();
}

#[test]
fn layout_details() {
    let config = CONFIG.replace("[layout]", "[layout]\nsmart-gaps = true");
    let reka = Reka::start_with_config("details", &config);
    let work = reka.monitor().1;
    let a = Window::tile(1);
    reka.wait_in_place(&a);
    reka.run("maximize-column");
    wait_equal("all the room", || a.frame(), work);
    wait_until("no border", || border(&a).is_none());
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    wait_until("a border again", || border(&b).is_some());
    reka.run("reset-sizes");
    let before = (reka.wait_in_place(&a), reka.wait_in_place(&b));
    assert!(before.0.x < before.1.x);

    // Coming back from the taskbar, a window takes its place.
    show(&a, SW_SHOWMINNOACTIVE);
    wait_until("the window to be minimized", || reka.rect(&a).is_none());
    show(&a, SW_RESTORE);
    wait_equal("the same places", || (a.frame(), b.frame()), before);
    reka.run("center-window");
    wait_until("the middle", || (a.frame().center().x - work.center().x).abs() <= 1);
    reka.run("focus-right");
    wait_equal("the same places again", || (a.frame(), b.frame()), before);
    reka.run("focus-window-last");
    reka.wait_focus(&a);
    reka.quit();
}

#[test]
fn borders() {
    let reka = Reka::start("borders");
    let has_border = |w: &Window| border(w) == Some(w.frame().inset(-BORDER));
    let a = Window::tile(1);
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    wait_until("a border around each tile", || has_border(&a) && has_border(&b));
    // It lets the mouse through.
    let frame = a.frame();
    let edge = Point { x: frame.x, y: frame.center().y };
    assert_eq!(window::at(edge), Some(a.id));

    // Floating windows have one too, that follows them everywhere.
    let float = Window::open("F1", Rect::new(200, 150, 320, 240), &[]).focused();
    wait_until("a border around the floating window", || has_border(&float));
    window::set_outer_rect(float.id, Rect::new(260, 180, 400, 300)).unwrap();
    wait_until("the border to follow", || has_border(&float) && float.frame().x >= 260);
    // The tiles behind keep theirs, below the window that covers them.
    assert!(has_border(&a) && has_border(&b));
    reka.run("focus-left");
    wait_until("borders in the same order as windows", || {
        [&a, &b, &float].iter().all(|w| has_border(w))
    });
    drop(float);

    reka.wait_focus(&a);
    reka.run("toggle-fullscreen");
    wait_until("no border in fullscreen", || border(&a).is_none());
    reka.run("toggle-fullscreen");
    wait_until("the border to come back", || has_border(&a));

    let count = || {
        let is_strip = |id: &&WindowId| window::class_name(**id) == "RekaBorder";
        window::all().iter().filter(is_strip).filter(|id| window::is_visible(**id)).count()
    };
    reka.run("focus-workspace 5");
    wait_until("no border on another workspace", || count() == 0);
    reka.run("focus-workspace 1");
    wait_until("both borders", || has_border(&a) && has_border(&b));
    window::close(b.id).unwrap();
    wait_until("a border less", || count() == 4 && has_border(&a));

    reka.configure(&CONFIG.replace("[border]\nenabled = true", "[border]\nenabled = false"));
    wait_until("no border at all", || count() == 0);
    reka.wait_in_place(&a);
    reka.configure(&CONFIG.replace("width = 3", "width = 6\nradius = 0"));
    wait_until("a thicker border", || border(&a) == Some(a.frame().inset(-6)));
    reka.quit();
    assert_eq!(count(), 0);
}

#[test]
fn several_monitors() {
    let reka = Reka::start_with_bar("monitors", WITH_BAR);
    let monitors = reka.monitors();
    let [(main, main_work), (other, other_work)] = monitors[..] else {
        eprintln!("skipped: needs two monitors, {monitors:?}");
        return;
    };
    // One bar each.
    let bars = || reka.get("bar").as_array().unwrap().clone();
    wait_until("two bars", || bars().iter().filter(|b| b["visible"] == true).count() == 2);
    for (bar, (bounds, work)) in bars().iter().zip(&monitors) {
        let rect: Rect = serde_json::from_value(bar["rect"].clone()).unwrap();
        assert_eq!((rect.x, rect.w), (bounds.x, bounds.w));
        // Wine puts the second one lower, as if both were on the same monitor.
        if !is_wine() {
            assert_eq!((rect.y, rect.bottom()), (bounds.y, work.y));
        }
    }

    // Tiles stay on their monitor: those that would stick out are hidden.
    let a = Window::tile(1);
    let first = reka.wait_in_place(&a);
    assert!(main_work.contains_rect(&first), "{first:?}");
    let b = Window::tile(2);
    reka.wait_in_place(&b);
    let c = Window::tile(3);
    reka.wait_in_place(&c);
    reka.wait_hidden(&a);
    reka.run("focus-column-first");
    reka.wait_focus(&a);
    assert_eq!(reka.wait_in_place(&a), first);
    reka.wait_hidden(&c);

    // Past the last column, the next monitor.
    let ((toward, back, last), (moved, stays)) = if other.x > main.x {
        (("right", "left", "last"), (&c, &a))
    } else {
        (("left", "right", "first"), (&a, &c))
    };
    reka.run(&format!("focus-column-{last}"));
    reka.wait_focus(moved);
    reka.run(&format!("move-{toward}"));
    let width = (other_work.w - 3 * GAP) / 2;
    let (x, y) = (other_work.x + GAP, other_work.y + GAP);
    let expected = Rect::new(x, y, width, other_work.h - 2 * GAP);
    assert_eq!(reka.wait_in_place(moved), expected);
    reka.wait_focus(moved);
    assert_eq!(reka.workspace(), 2);
    reka.run(&format!("focus-{back}"));
    reka.wait_focus(&b);
    reka.run(&format!("focus-monitor-{toward}"));
    reka.wait_focus(moved);
    let shows = |bar: usize, w: &Window| {
        let title = format!("{:?}", window::title(w.id));
        bars().get(bar).is_some_and(|bar| bar["cells"].to_string().contains(&title))
    };
    wait_until("each bar to show its own window", || shows(0, &b) && shows(1, moved));

    // A workspace changes monitor with its windows.
    reka.run(&format!("focus-monitor-{back}"));
    reka.run(&format!("move-workspace-to-monitor-{toward}"));
    for w in [stays, &b] {
        assert!(other_work.contains_rect(&reka.wait_in_place(w)));
    }
    reka.wait_hidden(moved);
    reka.run("focus-workspace 2");
    reka.wait_in_place(moved);
    reka.wait_hidden(&b);

    // New windows open where the focus is, and floating ones change monitor by moving.
    reka.run(&format!("focus-monitor-{back}"));
    let d = Window::tile(4);
    assert!(main_work.contains_rect(&reka.wait_in_place(&d)));
    let place = Rect::new(main_work.x + 80, main_work.y + 50, 320, 240);
    let f = Window::open("F1", place, &[]).focused();
    reka.wait_in_place(&f);
    let target = Point { x: other_work.x + 100, y: other_work.y + 100 };
    window::move_outer_to(f.id, target).unwrap();
    wait_until("the floating window to change workspace", || {
        reka.state(&f).is_some_and(|s| s["workspace"] == 2)
    });
    assert_eq!(reka.workspace(), 2);

    // The mouse takes tiles there too, and the wheel acts on its own monitor.
    let there = Point { x: other_work.center().x, y: other_work.bottom() - 60 };
    drag(LEFT_BUTTON, d.frame().center(), there, || {});
    wait_until("the tile to change workspace", || {
        reka.state(&d).is_some_and(|s| s["workspace"] == 2)
    });
    assert!(other_work.contains_rect(&reka.wait_in_place(&d)));
    let here = Point { x: main_work.center().x, y: main_work.center().y };
    drag(LEFT_BUTTON, d.frame().center(), here, || {});
    assert!(main_work.contains_rect(&reka.wait_in_place(&d)));
    let home = reka.state(&d).unwrap()["workspace"].clone();
    let free = Point { x: main_work.right() - 5, y: main_work.bottom() - 2 };
    reka.run(&format!("focus-monitor-{toward}"));
    move_mouse(free, free);
    holding(&[VK_LWIN], || send_mouse(MOUSEEVENTF_WHEEL, -120));
    wait_until("the wheel to act there", || reka.workspace() == 5);
    reka.wait_hidden(&d);
    reka.run(&format!("focus-workspace {home}"));

    // Fullscreen covers one monitor, and only its bar goes away.
    reka.run(&format!("focus-monitor-{back}"));
    reka.wait_focus(&d);
    reka.run("toggle-fullscreen");
    assert_eq!(reka.wait_in_place(&d), main);
    wait_until("one bar", || {
        let visible: Vec<_> = bars().iter().map(|b| b["visible"].clone()).collect();
        visible == [json!(false), json!(true)]
    });
    reka.quit();
}

/// Runs Reka with the rights of a program that is not run as administrator.
fn spawn_unprivileged(dir: &Path) -> OwnedHandle {
    let exe = HSTRING::from(program("reka").as_os_str());
    // The environment can only be inherited here.
    let variables = [("LOCALAPPDATA", dir.to_owned()), ("REKA_CONFIG", dir.join("config.toml"))];
    let saved = variables.each_ref().map(|(name, _)| (*name, std::env::var_os(name)));
    for (name, value) in variables {
        std::env::set_var(name, value);
    }
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: every output is writable, every size is given, and the label points to
    // the identifier for as long as it is used.
    unsafe {
        let (mut own, mut lowered) = (HANDLE::default(), HANDLE::default());
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own).unwrap();
        DuplicateTokenEx(
            own,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut lowered,
        )
        .unwrap();
        let mut sid = [0u32; 17];
        let sid = PSID(sid.as_mut_ptr().cast());
        let mut size = 68;
        CreateWellKnownSid(WinMediumLabelSid, None, Some(sid), &mut size).unwrap();
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0x20 }, // SE_GROUP_INTEGRITY
        };
        let size = size_of_val(&label) as u32 + size;
        SetTokenInformation(lowered, TokenIntegrityLevel, (&raw const label).cast(), size).unwrap();
        CreateProcessAsUserW(
            Some(lowered),
            &exe,
            None,
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() },
            &mut process,
        )
        .unwrap();
    }
    for (name, value) in saved {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    // SAFETY: we own this handle.
    unsafe { OwnedHandle::from_raw_handle(process.hProcess.0) }
}

fn is_wine() -> bool {
    // SAFETY: this module is always loaded.
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).unwrap();
        GetProcAddress(ntdll, s!("wine_get_version")).is_some()
    }
}

/// Whether windows are protected from less privileged programs here: the tests must
/// run as administrator, and Wine does not implement this.
fn can_test_privileges() -> bool {
    // SAFETY: every output is writable and its size is given.
    unsafe {
        let (mut token, mut elevated, mut size) = (HANDLE::default(), 0u32, 0);
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).unwrap();
        let output = Some((&raw mut elevated).cast());
        GetTokenInformation(token, TokenElevation, output, 4, &mut size).unwrap();
        !is_wine() && elevated != 0
    }
}

#[test]
fn administrator_windows_are_left_alone() {
    if !can_test_privileges() {
        eprintln!("skipped: needs Windows and administrator rights");
        return;
    }
    let a = Window::tile(1);
    let before = a.frame();
    let reka = Reka::start_with("administrator", CONFIG, spawn_unprivileged);
    wait_until("the window to be noticed", || reka.log().contains("runs as administrator"));
    assert!(reka.state(&a).is_none());
    stays("the window does not move", || a.frame() == before);
    reka.quit();
}

#[test]
fn classification() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let rect = Rect::new(100, 100, 400, 300);
    for (options, expected) in [
        (&[][..], Class::Tile),
        (&["fixed"][..], Class::Float),
        (&["popup"][..], Class::Float),
        (&["tool"][..], Class::Unlikely),
    ] {
        let w = Window::open("X", rect, options);
        assert_eq!(window::classify(w.id), expected, "{options:?}");
        assert_eq!(window::exe_name(w.id), "testwin.exe");
        assert_eq!(window::class_name(w.id), "RekaTestWindow");
    }
    let hidden = Window::open("X", rect, &[]);
    show(&hidden, SW_HIDE);
    wait_until("hidden", || window::classify(hidden.id) == Class::Never);
    // The desktop is not a window to manage.
    // SAFETY: the class name is null-terminated.
    let progman = unsafe { FindWindowW(&HSTRING::from("Progman"), None) };
    if let Ok(progman) = progman {
        assert_eq!(window::classify(window::id(progman)), Class::Never);
    }
}
