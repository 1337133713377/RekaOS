//! Everything that Reka displays, on its own thread: the status bars, one per monitor,
//! and one panel at a time over the rest.
//!
//! The window manager [`publish`]es what it knows, two other threads watch the system
//! and the media players, and windows redraw when something they show changed. None of
//! them ever waits for this thread, and nothing here can block the window manager.

pub mod bar;
pub mod borders;
pub mod canvas;
pub mod catalog;
pub mod decode;
pub mod launcher;
pub mod media;
pub mod menu;
pub mod panel;
pub mod player;
pub mod sheet;
pub mod status;
pub mod tray;

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use reka_core::bar::{content, Command, Module, Screen, Status};
use reka_core::keys::Mods;
use reka_core::{Action, Config, MonitorInfo, Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_CONTROL, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{ABN_POSCHANGED, NINF_KEY, NIN_SELECT};
use windows::Win32::UI::WindowsAndMessaging::*;

use self::bar::{collect, Bar};
use self::canvas::Canvas;
use self::catalog::Catalog;
use self::launcher::Launcher;
use self::media::Playing;
use self::menu::Menu;
use self::panel::Panel;
use self::player::Player;
use self::sheet::Sheet;
use self::tray::Tray;
use crate::keyboard::VK_NOTHING;
use crate::{keyboard, launch, monitors, send, session, window, Event};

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

/// What can be displayed over everything else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    Sheet,
    Player,
    /// With the open windows and their workspaces.
    Launcher(Vec<(WindowId, u8)>),
}

/// Where a panel appears.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub work: Rect,
    pub scale: f64,
}

/// What changes while a view is open.
struct Live<'a> {
    playing: Option<&'a Playing>,
    /// Time of the system clock.
    now: i64,
}

/// A window over the rest. It has the keyboard, and goes away when it loses it.
trait View {
    fn panel(&self) -> &Panel;
    fn panel_mut(&mut self) -> &mut Panel;
    fn handle(&mut self, input: Input) -> Reaction;
    /// Draws it again if something changed.
    fn refresh(&mut self, _: &Canvas, _: &Live) -> Result<()> {
        Ok(())
    }
    /// Whether it changes with time only.
    fn is_moving(&self) -> bool {
        false
    }
    /// For the mouse cursor.
    fn is_clickable(&self, _: Point) -> bool {
        false
    }
    /// For `rekactl get panel`.
    fn describe(&self) -> Value;
}

/// What a view wants after some input.
#[derive(Clone, Debug, Default, PartialEq)]
struct Reaction {
    close: bool,
    run: Option<Command>,
}

impl Reaction {
    const CLOSE: Self = Self { close: true, run: None };
}

const fn key(code: u8) -> VIRTUAL_KEY {
    VIRTUAL_KEY(code as u16)
}

/// What the other threads say, read by this one.
struct Shared {
    config: Arc<Config>,
    /// Where the bars go. Empty when there are none.
    places: Vec<Place>,
    status: Status,
    playing: Option<Playing>,
    /// Opens a panel, or closes it if it is already there.
    toggle: Option<(Overlay, Spot)>,
    /// A panel has, or will soon have, the keyboard.
    occupied: bool,
    /// Told once everything is cleaned up.
    quit: Option<Sender<()>>,
    /// What is displayed, for `rekactl get bar` and `rekactl get panel`.
    view: Value,
    panel_view: Value,
}

static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
/// This thread, or 0.
static THREAD: AtomicU32 = AtomicU32::new(0);

fn shared() -> MutexGuard<'static, Shared> {
    let new = || {
        Mutex::new(Shared {
            config: Arc::default(),
            places: Vec::new(),
            status: Status::default(),
            playing: None,
            toggle: None,
            occupied: false,
            quit: None,
            view: json!([]),
            panel_view: Value::Null,
        })
    };
    SHARED.get_or_init(new).lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes the thread look at the shared state again. Never waits.
pub fn wake() {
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

/// Starts the threads. Bars appear with the first call to [`publish`].
pub fn start() -> std::io::Result<()> {
    std::thread::Builder::new().name("ui".into()).spawn(|| {
        if std::panic::catch_unwind(run).is_err() {
            log::error!("the interface crashed");
        }
        THREAD.store(0, Ordering::Release);
        if let Some(done) = shared().quit.take() {
            let _ = done.send(());
        }
    })?;
    borders::start()
}

/// Says where the bars go and what the window manager knows. No place, no bar.
pub fn publish(config: &Arc<Config>, places: Vec<Place>) {
    let changed = {
        let mut shared = shared();
        let changed = !Arc::ptr_eq(&shared.config, config) || shared.places != places;
        shared.config = config.clone();
        shared.places = places;
        changed
    };
    if changed {
        wake();
    }
}

/// Opens a panel, or closes it.
pub fn toggle(overlay: Overlay, spot: Spot) {
    shared().toggle = Some((overlay, spot));
    wake();
}

/// Whether a panel has the keyboard, or is about to.
pub fn has_panel() -> bool {
    let shared = shared();
    shared.occupied || shared.toggle.is_some()
}

/// Removes everything, and gives the room of the bars back.
pub fn stop() {
    borders::stop();
    let (sender, done) = mpsc::channel();
    shared().quit = Some(sender);
    if THREAD.load(Ordering::Acquire) == 0 {
        return;
    }
    wake();
    // Explorer may be stuck: leave without it.
    if done.recv_timeout(Duration::from_secs(2)).is_err() {
        log::warn!("the interface did not stop in time");
    }
}

/// What the bars display, monitor by monitor.
pub fn view() -> Value {
    shared().view.clone()
}

/// The panel that is open, or null.
pub fn panel_view() -> Value {
    shared().panel_view.clone()
}

// ----- Messages -----

const WM_APPBAR: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
/// Like [`NIN_SELECT`], with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// Points are in pixels from the corner of the window.
#[derive(Clone, Copy, Debug)]
enum Input {
    Hover(Point),
    Leave,
    Click(Point),
    RightClick(Point),
    Wheel(i32, Point),
    /// Virtual key code.
    Key(u8, Mods),
    /// A character that was typed, or half of it, in UTF-16.
    Unit(u16),
    /// Another window got the keyboard.
    Deactivated,
    /// Asked to close, by Alt+F4 or another program.
    Close,
    /// Other bars moved.
    Rearrange,
    /// The icon in the notification area was clicked, at this point of the screen.
    Tray(Point),
    ExplorerRestarted,
}

thread_local! {
    /// The window procedure only takes notes. Many system calls send messages back
    /// before they return, so acting from there would be reentrant.
    static INPUTS: RefCell<Vec<(HWND, Input)>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

unsafe extern "system" fn on_message(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = || Point { x: i32::from(l.0 as i16), y: i32::from((l.0 >> 16) as i16) };
    let note = |input| {
        INPUTS.with_borrow_mut(|inputs| inputs.push((h, input)));
        // Sent messages do not end the wait of the thread.
        wake();
    };
    match message {
        WM_MOUSEMOVE => note(Input::Hover(point())),
        WM_MOUSELEAVE => note(Input::Leave),
        WM_LBUTTONUP => note(Input::Click(point())),
        WM_RBUTTONUP => note(Input::RightClick(point())),
        WM_MOUSEWHEEL => {
            let mut p = POINT { x: point().x, y: point().y };
            // SAFETY: `p` is writable. This message has screen coordinates.
            let _ = unsafe { ScreenToClient(h, &mut p) };
            let turns = i32::from((w.0 >> 16) as i16);
            note(Input::Wheel(turns, Point { x: p.x, y: p.y }));
        }
        // Includes the key that the bindings press to hide the others.
        WM_KEYDOWN | WM_SYSKEYDOWN if w.0 == usize::from(VK_NOTHING.0) => {}
        WM_KEYDOWN => note(Input::Key(w.0 as u8, held())),
        WM_CHAR => note(Input::Unit(w.0 as u16)),
        // Nothing to choose with Alt here: the system would beep.
        WM_SYSCHAR => {}
        WM_ACTIVATE if w.0 as u16 == WA_INACTIVE as u16 => note(Input::Deactivated),
        // Clicking on a bar must not take the focus away.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // The cursor is chosen when the mouse moves.
        WM_SETCURSOR => return LRESULT(1),
        WM_CLOSE => note(Input::Close),
        WM_APPBAR if w.0 as u32 == ABN_POSCHANGED => note(Input::Rearrange),
        WM_APPBAR => {}
        WM_TRAY if matches!(l.0 as u32 & 0xFFFF, WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT) => {
            note(Input::Tray(Point { x: i32::from(w.0 as i16), y: i32::from((w.0 >> 16) as i16) }));
        }
        WM_TRAY => {}
        m if m == TASKBAR_CREATED.get() && m != 0 => note(Input::ExplorerRestarted),
        // SAFETY: the arguments are the ones we received.
        _ => return unsafe { DefWindowProcW(h, message, w, l) },
    }
    LRESULT(0)
}

/// The modifiers that went with the message being handled.
fn held() -> Mods {
    // SAFETY: no preconditions. The sign bit says that the key is down.
    let is_down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(vk.0.into()) } < 0;
    Mods {
        logo: is_down(VK_LWIN) || is_down(VK_RWIN),
        ctrl: is_down(VK_CONTROL),
        alt: is_down(VK_MENU),
        shift: is_down(VK_SHIFT),
    }
}

/// Shows the right cursor, and asks to be told when the mouse leaves the window.
fn set_cursor(h: HWND, clickable: bool) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: h,
        dwHoverTime: 0,
    };
    // SAFETY: the structure is fully initialized, and system cursors are shared: they
    // must not be released.
    unsafe {
        let _ = TrackMouseEvent(&mut track);
        if let Ok(cursor) = LoadCursorW(None, if clickable { IDC_HAND } else { IDC_ARROW }) {
            SetCursor(Some(cursor));
        }
    }
}

// ----- The thread -----

fn run() {
    let mut message = MSG::default();
    // SAFETY: `message` is writable. The class and its procedure live as long as the
    // program. Peeking creates the message queue, before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        for name in [panel::CLASS, tray::CLASS] {
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassW(&class);
        }
        THREAD.store(GetCurrentThreadId(), Ordering::Release);
    }
    let status = status::start(|status| change(|s| &mut s.status, status));
    let media = media::start(|playing| change(|s| &mut s.playing, playing));
    let programs = catalog::start(wake);
    let complain = |e: &std::io::Error| log::error!("could not start a thread: {e}");
    let mut ui = Ui {
        status: status.inspect_err(complain).ok(),
        media: media.inspect_err(complain).ok(),
        programs: programs.inspect_err(complain).ok(),
        prepared: false,
        watching: None,
        listening: false,
        tray: Tray::new().inspect_err(|e| log::error!("no notification icon: {e}")).ok(),
        tray_due: None,
        canvas: None,
        bars: Vec::new(),
        saved: Vec::new(),
        open: None,
        mouse: Point::default(),
        error: String::new(),
    };
    while ui.refresh() {
        wait(ui.deadline());
        // SAFETY: `message` is writable.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        for (window, input) in INPUTS.take() {
            ui.handle(window, input);
        }
    }
    ui.open = None;
    ui.tray = None;
    ui.bars.clear();
    ui.save();
}

/// Returns when a message comes, or at the deadline.
fn wait(deadline: Option<Instant>) {
    let timeout = deadline.map_or(INFINITE, |when| {
        let left = when.saturating_duration_since(Instant::now());
        // Rounded up, not to wake up just before.
        left.as_millis().min(60_000) as u32 + 1
    });
    // SAFETY: no handles to wait for.
    unsafe { MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
}

/// Time given to the window manager to focus another window, before a panel closes.
const CLOSE_DELAY: Duration = Duration::from_millis(200);
/// The system may refuse to give the keyboard to a panel: time spent asking again.
const FOCUS_PATIENCE: Duration = Duration::from_millis(1000);
/// Between two attempts at adding the notification icon.
const TRAY_DELAY: Duration = Duration::from_secs(2);
/// Between two drawings of what changes with time only.
const TICK: Duration = Duration::from_millis(500);
/// Between two steps of the appearance of a panel.
const FRAME: Duration = Duration::from_millis(12);

struct Open {
    view: Box<dyn View>,
    /// Appearing since then, for this long.
    fading: Option<(Instant, Duration)>,
    /// Did not get the keyboard yet: until when to ask for it.
    focusing: Option<Instant>,
    /// Invisible, and waiting for the focus to go elsewhere until then.
    closing: Option<Instant>,
}

struct Ui {
    status: Option<Sender<status::Message>>,
    media: Option<Sender<media::Message>>,
    programs: Option<(Arc<Catalog>, Sender<catalog::Message>)>,
    /// Whether the list of programs is known, or will be soon.
    prepared: bool,
    /// What the first two threads were told about.
    watching: Option<Arc<Config>>,
    listening: bool,
    tray: Option<Tray>,
    /// When to try again to put the icon in the notification area.
    tray_due: Option<Instant>,
    canvas: Option<Canvas>,
    bars: Vec<Bar>,
    /// Those that the crash recovery knows about.
    saved: Vec<WindowId>,
    open: Option<Open>,
    /// Last known position of the mouse while a panel is open.
    mouse: Point,
    /// Last drawing error, to log it once.
    error: String,
}

impl Ui {
    /// Makes the windows match the shared state. Returns false to stop.
    fn refresh(&mut self) -> bool {
        let (config, places, status, playing, toggle) = {
            let mut shared = shared();
            if shared.quit.is_some() {
                return false;
            }
            let toggle = shared.toggle.take();
            shared.occupied |= toggle.is_some();
            let Shared { config, places, status, playing, .. } = &*shared;
            (config.clone(), places.clone(), status.clone(), playing.clone(), toggle)
        };
        let live = Live { playing: playing.as_ref(), now: media::now() };
        let suspended = keyboard::is_suspended();
        if let Some(tray) = &mut self.tray {
            let again = tray.refresh(config.tray_icon, suspended);
            self.tray_due = again.then(|| Instant::now() + TRAY_DELAY);
        }
        self.bars.retain(|bar| places.iter().any(|p| p.monitor == bar.monitor));
        for place in &places {
            let screen = Screen { suspended, ..place.screen.clone() };
            if let Err(e) = self.refresh_bar(place, &screen, &config, &status, &live) {
                self.fail(&e);
            }
        }
        self.save();
        if let Some((overlay, spot)) = toggle {
            self.toggle(overlay, spot, &live, &config);
        }
        let now = Instant::now();
        self.open.take_if(|open| open.closing.is_some_and(|when| now >= when));
        if let Err(e) = self.refresh_panel(&live) {
            self.fail(&e);
        }
        self.watch(&config, !places.is_empty());

        let mut shared = shared();
        shared.view = self.bars.iter().map(Bar::describe).collect();
        let open = self.open.as_ref().filter(|open| open.closing.is_none());
        shared.occupied = open.is_some();
        shared.panel_view = open.map_or(Value::Null, |open| open.view.describe());
        true
    }

    /// When to refresh even if nothing happens.
    fn deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let open = self.open.as_ref();
        let closing = open.and_then(|open| open.closing);
        let frame = open
            .filter(|open| open.fading.is_some() || open.focusing.is_some())
            .map(|_| now + FRAME);
        let is_moving =
            open.is_some_and(|open| open.view.is_moving()) || self.bars.iter().any(Bar::is_moving);
        let tick = is_moving.then(|| now + TICK);
        closing.into_iter().chain(self.tray_due).chain(frame).chain(tick).min()
    }

    fn refresh_panel(&mut self, live: &Live) -> Result<()> {
        let Some(open) = self.open.as_mut().filter(|open| open.closing.is_none()) else {
            return Ok(());
        };
        if let Some(until) = open.focusing {
            let panel = window::id(open.view.panel().hwnd);
            if window::foreground() == Some(panel) || Instant::now() > until {
                open.focusing = None;
            } else {
                log::debug!("asking for the keyboard again");
                window::focus(panel);
            }
        }
        if let Some((start, length)) = open.fading {
            let part = start.elapsed().as_secs_f64() / length.as_secs_f64();
            if part >= 1.0 {
                open.fading = None;
            }
            open.view.panel().set_opacity((part.min(1.0) * 255.0) as u8);
        }
        self.canvas()?;
        match (&mut self.open, &self.canvas) {
            (Some(open), Some(canvas)) => open.view.refresh(canvas, live),
            _ => Ok(()),
        }
    }

    fn canvas(&mut self) -> Result<&Canvas> {
        if self.canvas.is_none() {
            self.canvas = Some(Canvas::new()?);
        }
        self.canvas.as_ref().ok_or_else(Error::empty)
    }

    fn refresh_bar(
        &mut self,
        place: &Place,
        screen: &Screen,
        config: &Arc<Config>,
        status: &Status,
        live: &Live,
    ) -> Result<()> {
        self.canvas()?;
        let known = self.bars.iter().position(|bar| bar.monitor == place.monitor);
        let index = match known {
            Some(index) => index,
            None => {
                self.bars.push(Bar::new(place.monitor.clone())?);
                self.bars.len() - 1
            }
        };
        // Before Explorer makes room for it.
        self.save();
        let (bar, options) = (&mut self.bars[index], &config.bar);
        bar.dock(place, options);
        let song = live.playing.map(|playing| &playing.song);
        let content = collect(options, |module| content(module, screen, status, song, live.now));
        let cover = live.playing.and_then(|playing| playing.cover.as_deref());
        let drawn = match &self.canvas {
            Some(canvas) => bar.draw(canvas, content, cover, config),
            None => Ok(()),
        };
        bar.panel.set_visible(!place.covered);
        drawn
    }

    fn save(&mut self) {
        let windows: Vec<WindowId> = self.bars.iter().map(|b| window::id(b.panel.hwnd)).collect();
        if windows != self.saved {
            if let Err(e) = session::save_bars(windows.clone()) {
                log::warn!("could not prepare the crash recovery of the bar: {e}");
            }
            self.saved = windows;
        }
    }

    fn fail(&mut self, e: &Error) {
        // Start from scratch next time.
        self.canvas = None;
        let error = e.to_string();
        if error != self.error {
            log::error!("could not draw: {error}");
            self.error = error;
        }
    }

    // ----- Panels -----

    fn toggle(&mut self, overlay: Overlay, spot: Spot, live: &Live, config: &Arc<Config>) {
        if self.open.as_ref().is_some_and(|open| open.closing.is_none()) {
            return self.close_panel();
        }
        match overlay {
            Overlay::Sheet => {
                let sheet = self.canvas().and_then(|canvas| Sheet::open(canvas, spot, config));
                self.show(sheet, config);
            }
            Overlay::Player => {
                // Under the title of the song, or in the middle.
                let work = spot.work;
                let shown = self.bars.iter().filter_map(|bar| bar.module(Module::Music));
                let anchor = shown
                    .min_by_key(|rect| work.distance_sq(rect.center()))
                    .unwrap_or(Rect { h: 0, ..work });
                let player = self
                    .canvas()
                    .and_then(|canvas| Player::open(canvas, spot, anchor, live, config));
                self.show(player, config);
            }
            Overlay::Launcher(windows) => {
                let Some((catalog, messages)) = self.programs.clone() else { return };
                let launcher = self.canvas().and_then(|canvas| {
                    Launcher::open(canvas, spot, windows, &catalog, &messages, config)
                });
                self.show(launcher, config);
            }
        }
    }

    fn show(&mut self, opened: Result<impl View + 'static>, config: &Config) {
        match opened {
            Ok(mut view) => {
                let animations = &config.animations;
                let length = Duration::from_millis(animations.duration_ms.min(150).into());
                let fading =
                    (animations.enabled && !length.is_zero()).then(|| (Instant::now(), length));
                if fading.is_some() {
                    view.panel().set_opacity(0);
                }
                view.panel_mut().set_visible(true);
                self.mouse = window::cursor();
                window::focus(window::id(view.panel().hwnd));
                let focusing = Some(Instant::now() + FOCUS_PATIENCE);
                self.open = Some(Open { view: Box::new(view), fading, focusing, closing: None });
            }
            Err(e) => self.fail(&e),
        }
    }

    /// Opens the menu of Reka next to an area of the screen.
    fn open_menu(&mut self, anchor: Rect) {
        let monitors = monitors::list();
        let distance = |m: &&MonitorInfo| m.bounds.distance_sq(anchor.center());
        let Some(monitor) = monitors.iter().min_by_key(distance) else { return };
        let spot = Spot { work: monitor.work, scale: monitor.scale };
        let (config, has_bar) = {
            let shared = shared();
            (shared.config.clone(), !shared.places.is_empty())
        };
        let items = tray::items(&config, has_bar);
        let menu = self.canvas().and_then(|c| Menu::open(c, spot, anchor, items, &config));
        self.show(menu, &config);
    }

    /// Closing the active window would let the system choose the next one: the window
    /// manager first gives the focus to the right one.
    fn close_panel(&mut self) {
        if let Some(open) = self.open.as_mut().filter(|open| open.closing.is_none()) {
            open.view.panel().set_opacity(0);
            open.closing = Some(Instant::now() + CLOSE_DELAY);
            // Before the window manager looks at it.
            shared().occupied = false;
            send(Event::PanelClosed);
        }
    }

    // ----- The other threads -----

    fn watch(&mut self, config: &Arc<Config>, on: bool) {
        let wanted = on.then(|| config.clone());
        let same = match (&wanted, &self.watching) {
            (Some(new), Some(old)) => Arc::ptr_eq(new, old),
            (new, old) => new.is_none() && old.is_none(),
        };
        // The player may be open without a bar.
        let music = on && config.bar.modules().any(|m| m == Module::Music) || self.open.is_some();
        if music != self.listening {
            self.tell_media(media::Message::Watch(music));
            self.listening = music;
        }
        if !self.prepared {
            self.prepare(config);
        }
        if !same {
            self.tell_status(status::Message::Watch(wanted.clone()));
            self.watching = wanted;
        }
    }

    /// Lists the programs in advance, if the launcher is likely to be used.
    fn prepare(&mut self, config: &Config) {
        let is_bound = config.binds.values().any(|action| *action == Action::ShowLauncher);
        if let Some((_, messages)) = self.programs.as_ref().filter(|_| is_bound) {
            let scale = monitors::list().iter().map(|m| m.scale).fold(1.0, f64::max);
            let _ = messages.send(catalog::Message::Prepare(launcher::icon_side(scale)));
            self.prepared = true;
        }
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

    // ----- Input -----

    fn handle(&mut self, window: HWND, input: Input) {
        if let Some(open) = self.open.as_mut().filter(|o| o.view.panel().hwnd == window) {
            if let Input::Hover(at) = input {
                set_cursor(window, open.view.is_clickable(at));
                // The system also says so when something moves under a still mouse, which
                // must not undo what the keyboard selected.
                if std::mem::replace(&mut self.mouse, window::cursor()) == self.mouse {
                    return;
                }
            }
            let reaction = match input {
                Input::Deactivated => return self.open = None,
                Input::Close => Reaction::CLOSE,
                _ => open.view.handle(input),
            };
            if reaction.close {
                self.close_panel();
            }
            return self.run(reaction.run, Rect::default());
        }
        if let Some(tray) = self.tray.as_mut().filter(|tray| tray.hwnd == window) {
            match input {
                Input::Tray(at) => self.open_menu(Rect::new(at.x, at.y, 1, 1)),
                Input::ExplorerRestarted => {
                    tray.forget();
                    self.bars.iter_mut().for_each(Bar::forget_place);
                }
                _ => {}
            }
            return;
        }
        if let Input::Rearrange = input {
            return self.bars.iter_mut().for_each(Bar::rearrange);
        }
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.panel.hwnd == window) else { return };
        let command = match input {
            Input::Click(at) => bar.click(at),
            Input::RightClick(at) => bar.right_click(at),
            Input::Wheel(delta, at) => bar.turn_wheel(delta, at),
            Input::Hover(at) => {
                bar.hover(Some(at));
                None
            }
            Input::Leave => {
                bar.hover(None);
                None
            }
            _ => None,
        };
        let anchor = match input {
            Input::Click(at) | Input::RightClick(at) => bar.area(at),
            _ => Rect::default(),
        };
        self.run(command, anchor);
    }

    /// `anchor` is what was clicked.
    fn run(&mut self, command: Option<Command>, anchor: Rect) {
        if let Some(command) = &command {
            log::debug!("command: {command:?}");
        }
        match command {
            None => {}
            Some(Command::Run(action)) => send(Event::Action(action)),
            Some(Command::PlayPause) => self.tell_media(media::Message::PlayPause),
            Some(Command::NextSong) => self.tell_media(media::Message::Next),
            Some(Command::PreviousSong) => self.tell_media(media::Message::Previous),
            Some(Command::Seek(to)) => self.tell_media(media::Message::Seek(to)),
            Some(Command::ToggleMute) => self.tell_status(status::Message::ToggleMute),
            Some(Command::ChangeVolume(by)) => {
                self.tell_status(status::Message::ChangeVolume(by));
            }
            Some(Command::SetAutostart(on)) => tray::set_autostart(on),
            Some(Command::ShowMenu) => self.open_menu(anchor),
            Some(Command::Launch(launch)) => send(Event::Launch(launch)),
            Some(Command::Copy(text)) => launch::copy(text),
        }
    }
}
