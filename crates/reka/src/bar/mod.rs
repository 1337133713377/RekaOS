//! The status bar: one window per monitor, all on their own thread.
//!
//! The window manager [`publish`]es what it knows, two other threads watch the system
//! and the media players, and the bar redraws when something it shows changed. None of
//! them ever waits for the bar, and nothing here can block the window manager.

pub mod media;
pub mod paint;
pub mod status;

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use reka_core::bar::{content, BarOptions, Command, Edge, Screen, Song, Status};
use reka_core::{Point, Rect, Size, WindowId};
use serde_json::{json, Value};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{ScreenToClient, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    ABN_POSCHANGED, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use self::paint::{Content, Hit, Painter, Surface};
use crate::{send, session, window, Event};

/// One monitor, for [`publish`].
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub monitor: String,
    pub bounds: Rect,
    pub scale: f64,
    /// Something covers the whole monitor: the bar goes away.
    pub covered: bool,
    pub screen: Screen,
}

/// What the other threads say, read by the one of the bar.
struct Shared {
    options: Arc<BarOptions>,
    /// Empty when there is no bar.
    places: Vec<Place>,
    status: Status,
    song: Option<Song>,
    /// Told once everything is cleaned up.
    quit: Option<Sender<()>>,
    /// What is displayed, for `rekactl get bar`.
    view: Value,
}

static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
/// Thread of the bar, or 0.
static THREAD: AtomicU32 = AtomicU32::new(0);

fn shared() -> MutexGuard<'static, Shared> {
    let new = || {
        Mutex::new(Shared {
            options: Arc::default(),
            places: Vec::new(),
            status: Status::default(),
            song: None,
            quit: None,
            view: json!([]),
        })
    };
    SHARED.get_or_init(new).lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes the thread of the bar look at the shared state.
fn wake() {
    let thread = THREAD.load(Ordering::Acquire);
    if thread != 0 {
        // SAFETY: no pointers involved. Fails only if the thread is gone.
        let _ = unsafe { PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

fn change<T: PartialEq>(field: impl Fn(&mut Shared) -> &mut T, value: T) {
    let changed = {
        let mut shared = shared();
        let field = field(&mut shared);
        let changed = *field != value;
        *field = value;
        changed
    };
    if changed {
        wake();
    }
}

/// Starts the threads. The bar appears with the first call to [`publish`].
pub fn start() -> std::io::Result<()> {
    std::thread::Builder::new().name("bar".into()).spawn(|| {
        if std::panic::catch_unwind(run).is_err() {
            log::error!("the bar crashed");
        }
        THREAD.store(0, Ordering::Release);
        if let Some(done) = shared().quit.take() {
            let _ = done.send(());
        }
    })?;
    Ok(())
}

/// Says where the bar goes and what the window manager knows. No place, no bar.
pub fn publish(options: &Arc<BarOptions>, places: Vec<Place>) {
    let changed = {
        let mut shared = shared();
        let changed = !Arc::ptr_eq(&shared.options, options) || shared.places != places;
        shared.options = options.clone();
        shared.places = places;
        changed
    };
    if changed {
        wake();
    }
}

/// Removes the bar and gives its room back.
pub fn stop() {
    let (sender, done) = mpsc::channel();
    shared().quit = Some(sender);
    if THREAD.load(Ordering::Acquire) == 0 {
        return;
    }
    wake();
    // Explorer may be stuck: leave without it.
    if done.recv_timeout(Duration::from_secs(2)).is_err() {
        log::warn!("the bar did not stop in time");
    }
}

/// What is displayed, monitor by monitor.
pub fn view() -> Value {
    shared().view.clone()
}

// ----- Messages -----

const WM_APPBAR: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug)]
enum Input {
    Hover(HWND, Point),
    Leave(HWND),
    Click(HWND, Point),
    RightClick(HWND, Point),
    Wheel(HWND, i32, Point),
    /// Other bars moved.
    Rearrange,
    ExplorerRestarted,
}

thread_local! {
    /// The window procedure only takes notes. Many system calls send messages back
    /// before they return, so acting from there would be reentrant.
    static INPUTS: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

fn note(input: Input) {
    INPUTS.with_borrow_mut(|inputs| inputs.push(input));
    // Sent messages do not make `GetMessageW` return.
    wake();
}

unsafe extern "system" fn on_message(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = || Point { x: i32::from(l.0 as i16), y: i32::from((l.0 >> 16) as i16) };
    match message {
        WM_MOUSEMOVE => note(Input::Hover(h, point())),
        WM_MOUSELEAVE => note(Input::Leave(h)),
        WM_LBUTTONUP => note(Input::Click(h, point())),
        WM_RBUTTONUP => note(Input::RightClick(h, point())),
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: point().x, y: point().y };
            // SAFETY: `p` is writable. This message has screen coordinates.
            let _ = unsafe { ScreenToClient(h, &mut p) };
            let turns = i32::from((w.0 >> 16) as i16);
            note(Input::Wheel(h, turns, Point { x: p.x, y: p.y }));
        }
        // Clicking on the bar must not take the focus away.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // The cursor is chosen when the mouse moves.
        WM_SETCURSOR => return LRESULT(1),
        WM_CLOSE => {}
        WM_APPBAR if w.0 as u32 == ABN_POSCHANGED => note(Input::Rearrange),
        WM_APPBAR => {}
        m if m == TASKBAR_CREATED.get() && m != 0 => note(Input::ExplorerRestarted),
        // SAFETY: the arguments are the ones we received.
        _ => return unsafe { DefWindowProcW(h, message, w, l) },
    }
    LRESULT(0)
}

// ----- Thread of the bar -----

const CLASS: PCWSTR = w!("RekaBar");

fn run() {
    let mut message = MSG::default();
    // SAFETY: `message` is writable. The class and its procedure live as long as the
    // program. Peeking creates the message queue, before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        THREAD.store(GetCurrentThreadId(), Ordering::Release);
    }
    let status = status::start(|status| change(|s| &mut s.status, status));
    let media = media::start(|song| change(|s| &mut s.song, song));
    let complain = |e: &std::io::Error| log::error!("could not start a thread: {e}");
    let mut ui = Ui {
        status: status.inspect_err(complain).ok(),
        media: media.inspect_err(complain).ok(),
        watching: None,
        painter: None,
        bars: Vec::new(),
        saved: Vec::new(),
        error: String::new(),
    };
    while ui.refresh() {
        // SAFETY: `message` is writable. The result is 0 on WM_QUIT and -1 on error.
        unsafe {
            if GetMessageW(&mut message, None, 0, 0).0 <= 0 {
                break;
            }
            DispatchMessageW(&message);
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        for input in INPUTS.take() {
            ui.handle(input);
        }
    }
    ui.bars.clear();
    ui.save();
}

struct Ui {
    status: Option<Sender<status::Message>>,
    media: Option<Sender<media::Message>>,
    /// Options the two other threads were told about.
    watching: Option<Arc<BarOptions>>,
    painter: Option<Painter>,
    bars: Vec<Bar>,
    /// Those that the crash recovery knows about.
    saved: Vec<WindowId>,
    /// Last drawing error, to log it once.
    error: String,
}

impl Ui {
    /// Makes the bars match the shared state. Returns false to stop.
    fn refresh(&mut self) -> bool {
        let (options, places, status, song) = {
            let shared = shared();
            if shared.quit.is_some() {
                return false;
            }
            let Shared { options, places, status, song, .. } = &*shared;
            (options.clone(), places.clone(), status.clone(), song.clone())
        };
        self.watch(&options, !places.is_empty());

        self.bars.retain(|bar| places.iter().any(|p| p.monitor == bar.monitor));
        for place in &places {
            let known = self.bars.iter().position(|bar| bar.monitor == place.monitor);
            let index = match known {
                Some(index) => index,
                None => match Bar::new(place.monitor.clone()) {
                    Ok(bar) => {
                        self.bars.push(bar);
                        self.bars.len() - 1
                    }
                    Err(e) => {
                        self.complain(&e);
                        continue;
                    }
                },
            };
            // Before Explorer makes room for it.
            self.save();
            let bar = &mut self.bars[index];
            bar.dock(place, &options);
            let content = paint::collect(&options, |module| {
                content(module, &place.screen, &status, song.as_ref())
            });
            if let Err(e) = bar.draw(&mut self.painter, content, &options) {
                // Start from scratch next time.
                self.painter = None;
                self.complain(&e);
            }
            self.bars[index].set_visible(!place.covered);
        }
        self.save();
        shared().view = self.bars.iter().map(Bar::describe).collect();
        true
    }

    fn save(&mut self) {
        let windows: Vec<WindowId> = self.bars.iter().map(|b| window::id(b.hwnd)).collect();
        if windows != self.saved {
            if let Err(e) = session::save_bars(windows.clone()) {
                log::warn!("could not prepare the crash recovery of the bar: {e}");
            }
            self.saved = windows;
        }
    }

    fn complain(&mut self, e: &windows::core::Error) {
        let error = e.to_string();
        if error != self.error {
            log::error!("could not draw the bar: {error}");
            self.error = error;
        }
    }

    fn watch(&mut self, options: &Arc<BarOptions>, on: bool) {
        let wanted = on.then(|| options.clone());
        let same = match (&wanted, &self.watching) {
            (Some(new), Some(old)) => Arc::ptr_eq(new, old),
            (new, old) => new.is_none() && old.is_none(),
        };
        if same {
            return;
        }
        let music = wanted
            .as_ref()
            .is_some_and(|o| o.modules().any(|m| m == reka_core::bar::Module::Music));
        self.tell_status(status::Message::Watch(wanted.clone()));
        self.tell_media(media::Message::Watch(music));
        self.watching = wanted;
    }

    fn tell_status(&self, message: status::Message) {
        if let Some(status) = &self.status {
            let _ = status.send(message);
        }
    }

    fn tell_media(&self, message: media::Message) {
        if let Some(media) = &self.media {
            let _ = media.send(message);
        }
    }

    fn handle(&mut self, input: Input) {
        let find = |bars: &mut Vec<Bar>, h: HWND| bars.iter().position(|bar| bar.hwnd == h);
        match input {
            Input::Hover(h, at) => {
                if let Some(i) = find(&mut self.bars, h) {
                    self.bars[i].hover(Some(at));
                }
            }
            Input::Leave(h) => {
                if let Some(i) = find(&mut self.bars, h) {
                    self.bars[i].hover(None);
                }
            }
            Input::Click(h, at) => {
                let command = find(&mut self.bars, h).and_then(|i| {
                    let bar = &self.bars[i];
                    let hit = bar.at(at)?;
                    bar.content.groups.get(hit.group)?.cells.get(hit.cell)?.click.clone()
                });
                self.run(command);
            }
            Input::RightClick(h, at) => {
                let command = find(&mut self.bars, h).and_then(|i| {
                    let bar = &self.bars[i];
                    bar.content.groups.get(bar.at(at)?.group)?.right_click.clone()
                });
                self.run(command);
            }
            Input::Wheel(h, delta, at) => {
                let Some(i) = find(&mut self.bars, h) else { return };
                let bar = &mut self.bars[i];
                // Touchpads send many small steps.
                bar.wheel += delta;
                let steps = bar.wheel / WHEEL_DELTA as i32;
                bar.wheel %= WHEEL_DELTA as i32;
                let command = bar.at(at).and_then(|hit| {
                    let group = bar.content.groups.get(hit.group)?;
                    if steps > 0 { &group.wheel_up } else { &group.wheel_down }.clone()
                });
                if steps != 0 {
                    self.run(command);
                }
            }
            Input::Rearrange => self.bars.iter_mut().for_each(|bar| bar.docked = None),
            Input::ExplorerRestarted => {
                for bar in &mut self.bars {
                    // Nothing is reserved anymore: ask again, even for the same place.
                    (bar.registered, bar.docked, bar.rect) = (false, None, Rect::default());
                }
            }
        }
    }

    fn run(&self, command: Option<Command>) {
        match command {
            None => {}
            Some(Command::Run(action)) => send(Event::Action(action)),
            Some(Command::PlayPause) => self.tell_media(media::Message::PlayPause),
            Some(Command::NextSong) => self.tell_media(media::Message::Next),
            Some(Command::PreviousSong) => self.tell_media(media::Message::Previous),
            Some(Command::ToggleMute) => self.tell_status(status::Message::ToggleMute),
            Some(Command::ChangeVolume(by)) => {
                self.tell_status(status::Message::ChangeVolume(by));
            }
        }
    }
}

// ----- One bar -----

struct Bar {
    monitor: String,
    hwnd: HWND,
    /// Explorer keeps room for us.
    registered: bool,
    /// Monitor and size that the current position was computed for.
    docked: Option<(Rect, i32, Edge)>,
    rect: Rect,
    scale: f64,
    visible: bool,
    surface: Option<Surface>,
    content: Content,
    hits: Vec<Hit>,
    hovered: Option<(usize, usize)>,
    /// Turns of the wheel, not yet acted upon.
    wheel: i32,
    drawn: Option<Look>,
}

/// Everything the image depends on, besides the content.
#[derive(PartialEq)]
struct Look {
    rect: Rect,
    scale: f64,
    hovered: Option<(usize, usize)>,
    options: Arc<BarOptions>,
}

impl Bar {
    fn new(monitor: String) -> Result<Self> {
        // SAFETY: the class is registered. The window is destroyed on drop.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!("Reka"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        Ok(Self {
            monitor,
            hwnd,
            registered: false,
            docked: None,
            rect: Rect::default(),
            scale: 1.0,
            visible: false,
            surface: None,
            content: Content::default(),
            hits: Vec::new(),
            hovered: None,
            wheel: 0,
            drawn: None,
        })
    }

    fn message(&self, message: u32, edge: u32, rect: Rect) -> (usize, Rect) {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APPBAR,
            uEdge: edge,
            rc: RECT { left: rect.x, top: rect.y, right: rect.right(), bottom: rect.bottom() },
            lParam: LPARAM(0),
        };
        // SAFETY: `data` is writable and its size is set.
        let result = unsafe { SHAppBarMessage(message, &mut data) };
        let rc = data.rc;
        (result, Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
    }

    /// Takes a place along the edge of the monitor, that maximized windows and other
    /// bars leave free.
    fn dock(&mut self, place: &Place, options: &BarOptions) {
        let (bounds, edge) = (place.bounds, options.position);
        let thickness = options.thickness(place.scale);
        self.scale = place.scale;
        if self.docked == Some((bounds, thickness, edge)) {
            return;
        }
        self.docked = Some((bounds, thickness, edge));

        let strip = |within: Rect| match edge {
            Edge::Top => Rect { h: thickness, ..within },
            Edge::Bottom => Rect { y: within.bottom() - thickness, h: thickness, ..within },
        };
        let side = match edge {
            Edge::Top => ABE_TOP,
            Edge::Bottom => ABE_BOTTOM,
        };
        if !self.registered {
            self.registered = self.message(ABM_NEW, side, Rect::default()).0 != 0;
        }
        let mut rect = strip(bounds);
        if self.registered {
            // The taskbar may already be on this side.
            let allowed = strip(self.message(ABM_QUERYPOS, side, rect).1);
            if bounds.contains_rect(&allowed) && allowed.w > 0 {
                rect = allowed;
            }
            // Tells every other bar, this one not included: do it for a reason.
            if rect != self.rect {
                self.message(ABM_SETPOS, side, rect);
            }
        }
        self.rect = rect;
    }

    fn draw(
        &mut self,
        painter: &mut Option<Painter>,
        content: Content,
        options: &Arc<BarOptions>,
    ) -> Result<()> {
        if content != self.content {
            // What was under the mouse may have moved.
            self.content = content;
            self.drawn = None;
        }
        let look = Look {
            rect: self.rect,
            scale: self.scale,
            hovered: self.hovered,
            options: options.clone(),
        };
        if self.drawn.as_ref() == Some(&look) || self.rect.w <= 0 || self.rect.h <= 0 {
            return Ok(());
        }

        let painter = match painter {
            Some(painter) => painter,
            None => painter.insert(Painter::new()?),
        };
        let size = Size { w: self.rect.w, h: self.rect.h };
        let surface = match self.surface.take().filter(|s| s.size() == size) {
            Some(surface) => surface,
            None => Surface::new(size)?,
        };
        self.hits = painter.draw(&surface, self.scale, &self.content, self.hovered, options)?;

        let position = POINT { x: self.rect.x, y: self.rect.y };
        let extent = SIZE { cx: size.w, cy: size.h };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: every pointer is valid during the call, and the bitmap has the size
        // of the window.
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&position),
                Some(&extent),
                Some(surface.dc()),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
        }
        self.surface = Some(surface);
        self.drawn = Some(look);
        Ok(())
    }

    fn set_visible(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        // SAFETY: no pointers involved.
        let _ = unsafe { ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }

    fn at(&self, p: Point) -> Option<Hit> {
        self.hits.iter().find(|hit| hit.rect.contains(p)).copied()
    }

    fn hover(&mut self, at: Option<Point>) {
        let hit = at.and_then(|p| self.at(p)).map(|hit| (hit.group, hit.cell));
        let clickable = hit.is_some_and(|(group, cell)| {
            let cell = self.content.groups.get(group).and_then(|g| g.cells.get(cell));
            cell.is_some_and(|c| c.click.is_some())
        });
        self.hovered = hit.filter(|_| clickable);
        if at.is_none() {
            return;
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: the structure is fully initialized, and system cursors are shared:
        // they must not be released.
        unsafe {
            let _ = TrackMouseEvent(&mut track);
            if let Ok(cursor) = LoadCursorW(None, if clickable { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(Some(cursor));
            }
        }
    }

    fn describe(&self) -> Value {
        let cell = |hit: &Hit| {
            let group = self.content.groups.get(hit.group)?;
            let cell = group.cells.get(hit.cell)?;
            let text: String = cell.text.iter().map(|(text, _)| text.as_str()).collect();
            let r = hit.rect;
            Some(json!({
                "module": group.module,
                "text": text,
                "icon": cell.icon.map(|(icon, _)| format!("{icon:?}")),
                "rect": Rect::new(self.rect.x + r.x, self.rect.y + r.y, r.w, r.h),
            }))
        };
        json!({
            "monitor": self.monitor,
            "visible": self.visible,
            "rect": self.rect,
            "cells": self.hits.iter().filter_map(cell).collect::<Vec<_>>(),
        })
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        if self.registered {
            self.message(ABM_REMOVE, 0, Rect::default());
        }
        // SAFETY: created by this thread, which is also the one dropping it.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}
