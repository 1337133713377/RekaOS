//! Everything that Reka displays, on its own thread: the status bars, one per monitor,
//! and one panel at a time over the rest.
//!
//! The window manager [`publish`]es what it knows, two other threads watch the system
//! and the media players, and windows redraw when something they show changed. None of
//! them ever waits for this thread, and nothing here can block the window manager.

pub mod audio;
pub mod bar;
pub mod borders;
pub mod calendar;
pub mod canvas;
pub mod catalog;
pub mod commands;
pub mod controls;
pub mod decode;
pub mod devices;
pub mod dialog;
pub mod dock;
pub mod hud;
pub mod kit;
pub mod launcher;
pub mod launchpad;
pub mod letters;
pub mod media;
pub mod menu;
pub mod mixer;
pub mod overview;
pub mod pane;
pub mod panel;
pub mod player;
pub mod reservation;
pub mod sheet;
pub mod signs;
pub mod status;
pub mod switcher;
pub mod themes;
pub mod thumbnail;
pub mod titlebar;
pub mod tray;
pub mod visualizer;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::mem::{size_of, Discriminant};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use reka_core::apps::{guessed_name, known_name, Running};
use reka_core::bar::{content, Command, Errand, Icon, Module, Screen, Status, Volume};
use reka_core::controls::Controls;
use reka_core::dock::{Tile, DOWNLOADS, FULL_TRASH, TRASH};
use reka_core::geometry::gap_sq;
use reka_core::keys::Mods;
use reka_core::layout::LayoutKind;
use reka_core::menus::{self, Context, Front, MenuKind, State};
use reka_core::mixer::Mixer;
use reka_core::overview::{Choice, Stage};
use reka_core::spectrum::{Levels, BARS};
use reka_core::theme::Around;
use reka_core::wallpaper::Backing;
use reka_core::{Action, Config, MonitorInfo, Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{ABN_POSCHANGED, NINF_KEY, NIN_SELECT};
use windows::Win32::UI::WindowsAndMessaging::*;

use self::bar::{collect, Bar};
use self::calendar::Calendar;
use self::canvas::Canvas;
use self::catalog::Catalog;
use self::commands::Commands;
use self::controls::Center;
use self::dialog::{Dialog, Question};
use self::dock::Dock;
use self::hud::Hud;
use self::launcher::Launcher;
use self::launchpad::Launchpad;
use self::media::Playing;
use self::menu::{From, Menu};
use self::mixer::MixerPanel;
use self::overview::Overview;
use self::panel::Panel;
use self::player::Player;
use self::sheet::{character, Sheet};
use self::switcher::{Outcome, Switch, Switcher};
use self::themes::Themes;
use self::tray::Tray;
use crate::keyboard::VK_NOTHING;
use crate::taskbar::{self, Taskbar};
use crate::{autostart, keyboard, launch, monitors, power, send, session, window, Event};

/// What there is on the screens, for [`publish`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desk {
    pub places: Vec<Place>,
    /// Every application that has windows.
    pub apps: Vec<Running>,
    pub has_bar: bool,
    pub has_dock: bool,
}

/// One monitor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub monitor: String,
    pub bounds: Rect,
    pub scale: f64,
    pub is_primary: bool,
    pub cover: Cover,
    pub screen: Screen,
    pub front: Shown,
}

/// What covers a whole monitor, instead of the bar and the Dock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cover {
    #[default]
    Nothing,
    /// A window that we made so: they come when the mouse reaches the edge of the screen.
    Ours,
    /// A game, a video... Nothing may disturb it.
    Theirs,
}

/// The window that has the focus on a monitor, or would have it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub window: Option<WindowId>,
    pub is_floating: bool,
    pub is_fullscreen: bool,
    pub layout: LayoutKind,
    pub workspace: u8,
}

/// What is in front when no window is.
const DESKTOP: &str = "explorer.exe";

/// What can be displayed over everything else.
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Sheet,
    Player,
    Mixer,
    Controls,
    Calendar,
    Power,
    Themes,
    /// With the open windows and their workspaces.
    Launcher(Vec<(WindowId, u8)>),
    Launchpad,
    /// With what the monitors show, and what is chosen at first.
    Overview(Vec<Stage>, Choice),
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
    /// Once they are known, while their panel is open.
    mixer: Option<&'a Mixer>,
    controls: Option<&'a Controls>,
    /// What some themes depend on.
    around: Around,
    /// How loud music is.
    levels: Levels,
    /// Time of the system clock.
    now: i64,
}

/// A window over the rest. It has the keyboard, and goes away when it loses it.
trait View {
    /// The one that has the keyboard.
    fn panel(&self) -> &Panel;
    fn panel_mut(&mut self) -> &mut Panel;
    /// What to add to the points of one of its windows, or `None` if it is not its own.
    fn offset(&self, window: HWND) -> Option<Point> {
        (self.panel().hwnd == window).then(|| self.panel().origin())
    }
    /// Whether a point is out of what is displayed, even if a window of ours is there.
    fn is_outside(&self, at: Point) -> bool {
        self.panel().is_shadow(at)
    }
    fn show(&mut self) {
        self.panel_mut().set_visible(true);
    }
    /// Whether it appears little by little.
    fn fades(&self) -> bool {
        true
    }
    /// Whether it knows what to show. It is invisible until then.
    fn is_ready(&self) -> bool {
        true
    }
    fn handle(&mut self, input: Input) -> Reaction;
    /// What opens it was asked once more.
    fn toggled(&mut self) -> Reaction {
        Reaction::CLOSE
    }
    /// Goes away. Returns when it can be destroyed: closing the active window would let the
    /// system choose the next one, so the window manager first gives the focus to the right
    /// one.
    fn leave(&mut self) -> Duration {
        self.panel().set_opacity(0);
        CLOSE_DELAY
    }
    /// Whether it still has something to show without the keyboard, while it goes away.
    fn outlives_focus(&self) -> bool {
        false
    }
    /// Whether the Dock stays in front of it.
    fn leaves_dock(&self) -> bool {
        false
    }
    /// Draws it again if something changed.
    fn refresh(&mut self, _: &Canvas, _: &Live) -> Result<()> {
        Ok(())
    }
    /// Whether it changes with time only.
    fn is_moving(&self) -> bool {
        false
    }
    /// What happens after a while without any input.
    fn timeout(&self) -> Option<Reaction> {
        None
    }
    /// Whether it changes at each frame of the screen.
    fn is_animated(&self) -> bool {
        false
    }
    /// For `rekactl get panel`.
    fn describe(&self) -> Value;

    // ----- For the overview -----

    fn choice(&self) -> Option<Choice> {
        None
    }
    /// Something changed in the workspaces.
    fn update(&mut self, _: Vec<Stage>) -> Reaction {
        Reaction::default()
    }
    /// The user wants to go somewhere.
    fn steer(&mut self, _: Action) -> Reaction {
        Reaction::default()
    }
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
    desk: Arc<Desk>,
    /// The wallpaper, once it was read.
    backing: Option<Arc<Backing>>,
    /// Whether the taskbar of Windows must go away.
    hides_taskbar: bool,
    status: Status,
    /// What the commands of the user say.
    said: BTreeMap<&'static str, String>,
    playing: Option<Playing>,
    /// How loud music is, once it can be heard.
    levels: Option<Levels>,
    mixer: Option<Mixer>,
    controls: Option<Controls>,
    /// To show for a moment, because of the keyboard.
    volume: Option<Volume>,
    /// The keys of the volume that were pressed.
    presses: Vec<Option<bool>>,
    /// What the keyboard says to the switcher of applications.
    switches: Vec<Switch>,
    around: Around,
    /// Opens a panel, or closes it if it is already there.
    toggle: Option<(Overlay, Spot)>,
    /// A menu to open, and where.
    menu: Option<(MenuKind, Rect)>,
    /// A panel has, or will soon have, the keyboard.
    occupied: bool,
    /// What is chosen in the overview, while it is open.
    choice: Option<Choice>,
    /// Whether it needs to know what changes: also while it goes away.
    staged: bool,
    stages: Option<Vec<Stage>>,
    /// Actions for the overview.
    steps: Vec<Action>,
    /// Told once everything is cleaned up.
    quit: Option<Sender<()>>,
    /// What is displayed, for `rekactl get bar` and others.
    view: Value,
    dock_view: Value,
    panel_view: Value,
}

static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
/// This thread, or 0.
static THREAD: AtomicU32 = AtomicU32::new(0);

fn shared() -> MutexGuard<'static, Shared> {
    let new = || {
        Mutex::new(Shared {
            config: Arc::default(),
            desk: Arc::default(),
            backing: None,
            hides_taskbar: false,
            status: Status::default(),
            said: BTreeMap::new(),
            playing: None,
            levels: None,
            mixer: None,
            controls: None,
            volume: None,
            presses: Vec::new(),
            switches: Vec::new(),
            around: Around::default(),
            toggle: None,
            menu: None,
            occupied: false,
            choice: None,
            staged: false,
            stages: None,
            steps: Vec::new(),
            quit: None,
            view: json!([]),
            dock_view: Value::Null,
            panel_view: Value::Null,
        })
    };
    SHARED.get_or_init(new).lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes the thread look at the shared state again. Never waits.
pub fn wake() {
    post(WPARAM(0));
}

/// Tells the thread that only the levels of the music changed.
const ONLY_LEVELS: WPARAM = WPARAM(1);

fn post(what: WPARAM) {
    let thread = THREAD.load(Ordering::Acquire);
    if thread != 0 {
        // SAFETY: no pointers involved. Fails only if the thread is gone.
        let _ = unsafe { PostThreadMessageW(thread, WM_NULL, what, LPARAM(0)) };
    }
}

fn set_levels(levels: Option<Levels>) {
    let before = std::mem::replace(&mut shared().levels, levels);
    match levels {
        _ if before == levels => {}
        // This happens many times per second. The rest does not have to be looked at.
        Some(levels) if before.is_some() && levels != [0; BARS] => post(ONLY_LEVELS),
        _ => wake(),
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

/// Says what the window manager knows.
pub fn publish(config: &Arc<Config>, desk: Desk) {
    let changed = {
        let mut shared = shared();
        let is_new = *shared.desk != desk;
        if is_new {
            shared.desk = Arc::new(desk);
        }
        let changed = is_new || !Arc::ptr_eq(&shared.config, config);
        shared.config = config.clone();
        changed
    };
    if changed {
        wake();
    }
}

/// Says what the wallpaper looks like.
pub fn set_backing(backing: Backing) {
    change(|shared| &mut shared.backing, Some(Arc::new(backing)));
}

/// Hides the taskbar of Windows, or brings it back.
pub fn hide_taskbar(hide: bool) {
    change(|shared| &mut shared.hides_taskbar, hide);
}

/// Says what the wallpaper and the settings of the system are.
pub fn set_around(around: Around) {
    change(|shared| &mut shared.around, around);
}

/// Opens a panel, or closes it.
pub fn toggle(overlay: Overlay, spot: Spot) {
    let mut shared = shared();
    if let (Overlay::Overview(_, choice), false) = (&overlay, shared.staged) {
        // From now on.
        (shared.choice, shared.staged) = (Some(*choice), true);
    }
    shared.toggle = Some((overlay, spot));
    drop(shared);
    wake();
}

/// What is chosen in the overview, if it is open.
pub fn choice() -> Option<Choice> {
    shared().choice
}

/// Whether the overview covers the windows, even if it is going away.
pub fn is_staged() -> bool {
    shared().staged
}

/// Gives an action to the overview, if it is open and if the action is about what it shows.
/// Returns whether it is.
pub fn steer(action: &Action) -> bool {
    let is_about = matches!(
        action,
        Action::Focus(_)
            | Action::FocusWindow(_)
            | Action::FocusWorkspace(_)
            | Action::FocusWorkspaceNext
            | Action::FocusWorkspacePrev
            | Action::FocusWorkspaceLast
    );
    let mut shared = shared();
    if !is_about || shared.choice.is_none() {
        return false;
    }
    shared.steps.push(action.clone());
    drop(shared);
    wake();
    true
}

/// Shows what changed in the overview. `stages` is called if it is displayed.
pub fn update_stages(stages: impl FnOnce() -> Vec<Stage>) {
    if !shared().staged {
        return;
    }
    let stages = Some(stages());
    change(|shared| &mut shared.stages, stages);
}

/// Changes the volume by a step, or mutes it, and shows it.
pub fn press_volume(key: Option<bool>) {
    let presses = &mut shared().presses;
    presses.push(key);
    wake();
}

/// Goes from one application to another.
pub fn switch(switch: Switch) {
    shared().switches.push(switch);
    wake();
}

/// Opens a menu next to a part of the screen.
pub fn show_menu(kind: MenuKind, at: Rect) {
    change(|shared| &mut shared.menu, Some((kind, at)));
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

/// What the Dock displays, or null.
pub fn dock_view() -> Value {
    shared().dock_view.clone()
}

/// The panel that is open, or null.
pub fn panel_view() -> Value {
    shared().panel_view.clone()
}

// ----- Messages -----

const WM_APPBAR: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
/// The left button of the mouse is held.
const MK_LBUTTON: usize = 1;
/// Like [`NIN_SELECT`], with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// Points are in pixels from the corner of the window.
#[derive(Clone, Copy, Debug)]
enum Input {
    Hover(Point),
    Leave,
    /// The left button is down. It comes before [`Click`](Self::Click), when it is released.
    Press(Point),
    /// Moved since then.
    Drag(Point),
    Click(Point),
    RightClick(Point),
    MiddleClick(Point),
    Wheel(i32, Point),
    /// Virtual key code.
    Key(u8, Mods),
    /// A character that was typed, or half of it, in UTF-16.
    Unit(u16),
    /// Another window got the keyboard.
    Deactivated,
    /// What an opaque window showed is lost.
    Exposed,
    /// Asked to close, by Alt+F4 or another program.
    Close,
    /// Other bars moved.
    Rearrange,
    /// The icon in the notification area was clicked, at this point of the screen.
    Tray(Point),
    ExplorerRestarted,
}

impl Input {
    /// Where the mouse is.
    fn point(&self) -> Option<Point> {
        match self {
            Self::Hover(p) | Self::Press(p) | Self::Drag(p) | Self::Click(p) => Some(*p),
            Self::RightClick(p) | Self::MiddleClick(p) | Self::Wheel(_, p) => Some(*p),
            _ => None,
        }
    }

    /// With points seen from somewhere else.
    fn offset(self, by: Point) -> Self {
        let from = |p: Point| Point { x: p.x + by.x, y: p.y + by.y };
        match self {
            Self::Hover(p) => Self::Hover(from(p)),
            Self::Press(p) => Self::Press(from(p)),
            Self::Drag(p) => Self::Drag(from(p)),
            Self::Click(p) => Self::Click(from(p)),
            Self::RightClick(p) => Self::RightClick(from(p)),
            Self::MiddleClick(p) => Self::MiddleClick(from(p)),
            Self::Wheel(delta, p) => Self::Wheel(delta, from(p)),
            other => other,
        }
    }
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
        WM_MOUSEMOVE if w.0 & MK_LBUTTON != 0 => note(Input::Drag(point())),
        WM_MOUSEMOVE => note(Input::Hover(point())),
        WM_MOUSELEAVE => note(Input::Leave),
        WM_LBUTTONDOWN => {
            // Until it is released, even outside.
            // SAFETY: no preconditions.
            unsafe { SetCapture(h) };
            note(Input::Press(point()));
        }
        WM_LBUTTONUP => {
            // SAFETY: no preconditions.
            let _ = unsafe { ReleaseCapture() };
            note(Input::Click(point()));
        }
        WM_RBUTTONUP => note(Input::RightClick(point())),
        WM_MBUTTONUP => note(Input::MiddleClick(point())),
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
        WM_ACTIVATE if w.0 as u16 == WA_INACTIVE as u16 => {
            log::debug!("a panel lost the keyboard");
            note(Input::Deactivated);
        }
        WM_PAINT => {
            note(Input::Exposed);
            // SAFETY: the arguments are the ones we received.
            return unsafe { DefWindowProcW(h, message, w, l) };
        }
        // Clicking on a bar must not take the focus away.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // The cursor is chosen when the mouse moves.
        WM_SETCURSOR => return LRESULT(1),
        WM_CLOSE => note(Input::Close),
        // The program can end as soon as this returns.
        WM_ENDSESSION if w.0 != 0 => taskbar::on_session_end(),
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

/// What the mouse looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Arrow,
    /// To pull an edge up or down, or a corner in one direction or the other.
    Vertical,
    Falling,
    Rising,
}

/// Shows a cursor, and asks to be told when the mouse leaves the window.
fn set_cursor(h: HWND, shape: Shape) {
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
        let name = match shape {
            Shape::Arrow => IDC_ARROW,
            Shape::Vertical => IDC_SIZENS,
            Shape::Falling => IDC_SIZENWSE,
            Shape::Rising => IDC_SIZENESW,
        };
        if let Ok(cursor) = LoadCursorW(None, name) {
            SetCursor(Some(cursor));
        }
    }
}

// ----- The thread -----

fn run() {
    let mut message = MSG::default();
    // SAFETY: `message` is writable. The class and its procedure live as long as the
    // program. Peeking creates the message queue, before anyone posts to it. This thread
    // handles its messages, as COM asks.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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
    let status = status::start(
        |status| change(|s| &mut s.status, status),
        |mixer| change(|s| &mut s.mixer, mixer),
        |volume| {
            // Even if it is the same: one wants to see it.
            shared().volume = Some(volume);
            wake();
        },
    );
    let devices = devices::start(|controls| change(|s| &mut s.controls, controls));
    let media = media::start(|playing| change(|s| &mut s.playing, playing));
    let visualizer = visualizer::start(set_levels);
    let programs = catalog::start(wake);
    let complain = |e: &std::io::Error| log::error!("could not start a thread: {e}");
    let mut ui = Ui {
        status: status.inspect_err(complain).ok(),
        devices: devices.inspect_err(complain).ok(),
        media: media.inspect_err(complain).ok(),
        visualizer: visualizer.inspect_err(complain).ok(),
        commands: Commands::default(),
        programs: programs.inspect_err(complain).ok(),
        prepared: false,
        asked: HashSet::new(),
        watching: None,
        listening: false,
        hearing: false,
        mixing: false,
        controlling: false,
        hud: None,
        switcher: None,
        tray: Tray::new().inspect_err(|e| log::error!("no notification icon: {e}")).ok(),
        tray_due: None,
        taskbar: Taskbar::default(),
        canvas: None,
        bars: Vec::new(),
        dock: None,
        saved: Vec::new(),
        open: None,
        opener: None,
        mouse: Point::default(),
        clicked: false,
        error: String::new(),
        desk: Arc::default(),
        backing: None,
    };
    while ui.refresh() {
        let deadline = ui.deadline();
        while wait(deadline) == Woken::OnlyLevels {
            ui.refresh_levels();
        }
        for (window, input) in INPUTS.take() {
            ui.handle(window, input);
        }
    }
    ui.open = None;
    ui.tray = None;
    ui.bars.clear();
    ui.dock = None;
    ui.save();
    ui.taskbar.refresh(false);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Woken {
    OnlyLevels,
    /// Anything may have changed.
    Other,
}

/// Returns when a message comes, or at the deadline. Messages are handled.
fn wait(deadline: Option<Instant>) -> Woken {
    let timeout = deadline.map_or(INFINITE, |when| {
        let left = when.saturating_duration_since(Instant::now());
        // Rounded up, not to wake up just before.
        left.as_millis().min(60_000) as u32 + 1
    });
    // SAFETY: no handles to wait for.
    unsafe { MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    let (mut levels, mut others) = (false, false);
    let mut message = MSG::default();
    // SAFETY: `message` is writable.
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() } {
        if message.hwnd.is_invalid() && message.message == WM_NULL {
            let only_levels = message.wParam == ONLY_LEVELS;
            (levels, others) = (levels || only_levels, others || !only_levels);
            continue;
        }
        others = true;
        // SAFETY: the message was just received.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    others |= INPUTS.with_borrow(|inputs| !inputs.is_empty());
    let is_late = deadline.is_some_and(|when| Instant::now() >= when);
    if levels && !others && !is_late {
        Woken::OnlyLevels
    } else {
        Woken::Other
    }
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
    /// What opens it, if it can be asked again.
    overlay: Option<Discriminant<Overlay>>,
    /// Appearing since then, for this long.
    fading: Option<(Instant, Duration)>,
    /// Did not get the keyboard yet: until when to ask for it.
    focusing: Option<Instant>,
    /// Invisible, and waiting for the focus to go elsewhere until then.
    closing: Option<Instant>,
    /// What does it when it is clicked in the bar, and the monitor where it was.
    command: Option<Command>,
    monitor: Option<String>,
}

struct Ui {
    status: Option<Sender<status::Message>>,
    devices: Option<Sender<devices::Message>>,
    media: Option<Sender<media::Message>>,
    /// Told whether to listen.
    visualizer: Option<Sender<bool>>,
    commands: Commands,
    programs: Option<(Arc<Catalog>, Sender<catalog::Message>)>,
    /// Whether the list of programs is known, or will be soon.
    prepared: bool,
    /// Programs whose icon the bar needed.
    asked: HashSet<Arc<str>>,
    /// What the first two threads were told about.
    watching: Option<Arc<Config>>,
    listening: bool,
    hearing: bool,
    mixing: bool,
    controlling: bool,
    /// The volume, for a moment.
    hud: Option<Hud>,
    switcher: Option<Switcher>,
    tray: Option<Tray>,
    /// When to try again to put the icon in the notification area.
    tray_due: Option<Instant>,
    taskbar: Taskbar,
    canvas: Option<Canvas>,
    bars: Vec<Bar>,
    dock: Option<Dock>,
    /// Those that the crash recovery knows about.
    saved: Vec<WindowId>,
    open: Option<Open>,
    /// What opens the next panel, and where.
    opener: Option<(Command, Rect)>,
    /// Last known position of the mouse while a panel is open.
    mouse: Point,
    /// Whether what is being handled comes from the mouse.
    clicked: bool,
    /// Last drawing error, to log it once.
    error: String,
    /// What the window manager said last.
    desk: Arc<Desk>,
    backing: Option<Arc<Backing>>,
}

impl Ui {
    /// Makes the windows match the shared state. Returns false to stop.
    fn refresh(&mut self) -> bool {
        let (config, desk, hides_taskbar, status, levels, live, toggle, stages, steps) = {
            let mut shared = shared();
            if shared.quit.is_some() {
                return false;
            }
            let (toggle, menu) = (shared.toggle.take(), shared.menu.take());
            shared.occupied |= toggle.is_some() || menu.is_some();
            let (stages, steps) = (shared.stages.take(), std::mem::take(&mut shared.steps));
            let Shared { config, desk, status, playing, .. } = &*shared;
            let (config, desk) = (config.clone(), desk.clone());
            self.backing.clone_from(&shared.backing);
            let levels = shared.levels;
            let (is_heard, custom) = (levels.is_some(), shared.said.clone());
            let status = Status { is_heard, custom, ..status.clone() };
            let live = (playing.clone(), shared.mixer.clone(), shared.controls, shared.around);
            let toggle = (toggle, menu);
            (config, desk, shared.hides_taskbar, status, levels, live, toggle, stages, steps)
        };
        self.desk = desk.clone();
        let (playing, mixer, controls, around) = &live;
        let live = Live {
            playing: playing.as_ref(),
            mixer: mixer.as_ref(),
            controls: controls.as_ref(),
            around: *around,
            levels: levels.unwrap_or_default(),
            now: media::now(),
        };
        let suspended = keyboard::is_suspended();
        if let Some(tray) = &mut self.tray {
            let again = tray.refresh(config.tray_icon, suspended);
            self.tray_due = again.then(|| Instant::now() + TRAY_DELAY);
        }
        self.taskbar.refresh(hides_taskbar);
        self.need_icons(&desk);
        let bars = if desk.has_bar { &desk.places[..] } else { &[] };
        self.bars.retain(|bar| bars.iter().any(|p| p.monitor == bar.monitor));
        for place in bars {
            let (awake, app) = (power::is_awake(), self.front(place).name);
            let screen = Screen { suspended, awake, app, ..place.screen.clone() };
            if let Err(e) = self.refresh_bar(place, &screen, &config, &status, &live) {
                self.fail(&e);
            }
        }
        if let Err(e) = self.refresh_dock(&config, status.trash == Some(true)) {
            self.fail(&e);
        }
        self.save();
        let (toggle, menu) = toggle;
        if let Some((overlay, spot)) = toggle {
            self.toggle(overlay, spot, &live, &config);
        }
        if let Some((kind, at)) = menu {
            self.open_menu(kind, at);
        }
        if let Some(stages) = stages {
            self.react(|view| view.update(stages));
        }
        for step in steps {
            self.react(|view| view.steer(step));
        }
        let open = self.open.as_ref().filter(|open| open.closing.is_none());
        if let Some(reaction) = open.and_then(|open| open.view.timeout()) {
            self.react(|_| reaction);
        }
        let now = Instant::now();
        self.open.take_if(|open| open.closing.is_some_and(|when| now >= when));
        if let Err(e) = self.refresh_panel(&live) {
            self.fail(&e);
        }
        self.watch(&config, desk.has_bar || desk.has_dock);
        self.hear(&config, &live);
        if let Err(e) = self.refresh_hud(&config).and_then(|()| self.refresh_switcher(&config)) {
            self.fail(&e);
        }

        let mut shared = shared();
        shared.view = self.bars.iter().map(Bar::describe).collect();
        let dock = self.dock.as_ref().filter(|_| desk.has_dock);
        shared.dock_view =
            dock.map_or(Value::Null, |dock| dock.describe(&|program| self.name_of(program)));
        let open = self.open.as_ref().filter(|open| open.closing.is_none());
        if shared.toggle.is_none() {
            shared.occupied = open.is_some();
            shared.choice = open.and_then(|open| open.view.choice());
            shared.staged = self.open.as_ref().is_some_and(|open| open.view.choice().is_some());
        }
        let hud = || self.hud.as_ref().and_then(Hud::describe);
        let switcher = self.switcher.as_ref();
        let switcher = switcher.map(|s| s.describe(&|program| self.name_of(program)));
        let view = switcher.or_else(|| open.map(|open| open.view.describe())).or_else(hud);
        shared.panel_view = view.unwrap_or_default();
        true
    }

    /// Shows the volume when the keyboard changes it.
    fn refresh_hud(&mut self, config: &Arc<Config>) -> Result<()> {
        let (presses, volume) = {
            let mut shared = shared();
            (std::mem::take(&mut shared.presses), shared.volume.take())
        };
        for key in presses {
            self.tell_status(status::Message::PressVolume(key));
        }
        let is_known = matches!(&self.open, Some(open) if open.closing.is_none()
            && open.overlay == Some(std::mem::discriminant(&Overlay::Controls)));
        if let Some(volume) = volume.filter(|_| !is_known) {
            let focused = self.desk.places.iter().find(|place| place.screen.focused);
            let area = focused.map_or_else(Rect::default, |place| place.bounds);
            let Some((spot, _)) = self.spot_of(area) else { return Ok(()) };
            self.canvas()?;
            if self.hud.is_none() {
                self.hud = Some(Hud::new()?);
            }
            if let (Some(hud), Some(canvas)) = (&mut self.hud, &self.canvas) {
                hud.show(canvas, spot, volume, config)?;
            }
        }
        self.hud.iter_mut().for_each(Hud::refresh);
        Ok(())
    }

    /// Goes from one application to another while Alt is held.
    fn refresh_switcher(&mut self, config: &Arc<Config>) -> Result<()> {
        let switches = std::mem::take(&mut shared().switches);
        for switch in switches {
            match switch {
                Switch::Step(forward, apps) => match &mut self.switcher {
                    Some(switcher) => switcher.step(forward),
                    None if apps.is_empty() => keyboard::stop_switching(),
                    None => {
                        let focused = self.desk.places.iter().find(|place| place.screen.focused);
                        let area = focused.map_or_else(Rect::default, |place| place.bounds);
                        let Some((spot, _)) = self.spot_of(area) else { continue };
                        self.switcher = Some(Switcher::new(spot, apps, forward, config)?);
                    }
                },
                Switch::Key(vk) => {
                    if let Some(outcome) = self.switcher.as_mut().map(|s| s.press(vk)) {
                        self.end_switch(outcome);
                    }
                }
                Switch::Done => {
                    if let Some(outcome) = self.switcher.as_ref().map(Switcher::finish) {
                        self.end_switch(outcome);
                    }
                }
            }
        }
        // Nobody tells when the keys are released on the lock screen for example.
        let is_held = || {
            let Mods { alt, logo, ctrl, .. } = keyboard::mods();
            alt || logo || ctrl
        };
        if self.switcher.as_ref().is_some_and(|s| s.is_late()) && !is_held() {
            let outcome = self.switcher.as_ref().map_or(Outcome::Cancel, Switcher::finish);
            self.end_switch(outcome);
        }
        self.canvas()?;
        let Some(mut switcher) = self.switcher.take() else { return Ok(()) };
        let icon = |id: &str| self.programs.as_ref()?.0.icon(id);
        let name = |program: &str| self.name_of(program);
        let result = match &self.canvas {
            Some(canvas) => switcher.refresh(canvas, (&icon, &name)),
            None => Ok(()),
        };
        self.switcher = Some(switcher);
        result
    }

    /// Does what was chosen there.
    fn end_switch(&mut self, outcome: Outcome) {
        let (program, errand) = match outcome {
            Outcome::Stay => return,
            Outcome::Hide(program) => {
                return send(Event::Program(program, Errand::Hide));
            }
            Outcome::Quit(program) => {
                send(Event::Program(program, Errand::Quit));
                if self.switcher.as_ref().is_some_and(Switcher::is_empty) {
                    self.close_switcher();
                }
                return;
            }
            Outcome::Cancel => return self.close_switcher(),
            Outcome::Go(program) => (program, Errand::Activate),
        };
        self.close_switcher();
        send(Event::Program(program, errand));
    }

    fn close_switcher(&mut self) {
        self.switcher = None;
        keyboard::stop_switching();
    }

    /// Draws the music, and nothing else.
    fn refresh_levels(&mut self) {
        let levels = shared().levels;
        let (Some(canvas), Some(levels)) = (&self.canvas, levels) else { return };
        let mut bars = self.bars.iter_mut();
        if let Err(e) = bars.try_for_each(|bar| bar.draw_levels(canvas, levels)) {
            self.fail(&e);
        }
    }

    /// When to refresh even if nothing happens.
    fn deadline(&self) -> Option<Instant> {
        let now = Instant::now();
        let open = self.open.as_ref();
        let closing = open.and_then(|open| open.closing);
        let frame = open
            .filter(|open| open.fading.is_some() || open.focusing.is_some())
            .map(|_| now + FRAME);
        // Waiting for the screen is what sets the pace.
        let is_animated = open.is_some_and(|open| open.view.is_animated());
        let next =
            (is_animated || self.dock.as_ref().is_some_and(Dock::is_animated)).then_some(now);
        let is_moving =
            open.is_some_and(|open| open.view.is_moving()) || self.bars.iter().any(Bar::is_moving);
        let tick = is_moving.then(|| now + TICK);
        let dock = self.dock.as_ref().and_then(Dock::due);
        let bars = self.bars.iter().filter_map(Bar::due);
        let switcher = self.switcher.as_ref().map(|switcher| {
            // The keys can be released without anyone saying it.
            switcher.due().unwrap_or_else(|| now + TICK / 5)
        });
        let hud = self.hud.as_ref().and_then(Hud::due);
        let services = self.tray_due.into_iter().chain(self.taskbar.due).chain(dock).chain(bars);
        let services = services.chain(switcher).chain(hud);
        closing.into_iter().chain(services).chain(frame).chain(next).chain(tick).min()
    }

    fn refresh_panel(&mut self, live: &Live) -> Result<()> {
        let goes_on = |open: &&mut Open| open.closing.is_none() || open.view.outlives_focus();
        let Some(open) = self.open.as_mut().filter(goes_on) else {
            return Ok(());
        };
        if let Some(until) = open.focusing.filter(|_| open.closing.is_none()) {
            let panel = window::id(open.view.panel().hwnd);
            if window::foreground() == Some(panel) || Instant::now() > until {
                open.focusing = None;
                // It came in front of everything with the keyboard.
                if let Some(dock) = self.dock.as_ref().filter(|_| open.view.leaves_dock()) {
                    window::put_first(window::id(dock.panel.hwnd));
                }
            } else {
                log::debug!("asking for the keyboard again");
                window::focus(panel);
            }
        }
        if let Some((start, length)) = open.fading.as_mut().filter(|_| !open.view.is_ready()) {
            (*start, *length) = (Instant::now(), *length);
        } else if let Some((start, length)) = open.fading {
            let part = start.elapsed().as_secs_f64() / length.as_secs_f64();
            if part >= 1.0 {
                open.fading = None;
            }
            open.view.panel().set_opacity((part.min(1.0) * 255.0) as u8);
        }
        self.canvas()?;
        let (Some(open), Some(canvas)) = (&mut self.open, &self.canvas) else { return Ok(()) };
        open.view.refresh(canvas, live)?;
        if open.view.is_animated() {
            window::wait_for_frame();
        }
        Ok(())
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
        let all = self.desk.places.iter().map(|p| p.bounds).reduce(|a, b| a.union(&b));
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
        let open = self.open.as_ref().filter(|open| open.closing.is_none());
        let command = open.and_then(|open| open.command.as_ref());
        let is_here = open.is_some_and(|open| open.monitor.as_deref() == Some(&*place.monitor));
        // The overview does not cover the place of the bar.
        let is_staged = self.open.as_ref().is_some_and(|open| open.view.choice().is_some());
        let cover = if is_staged { Cover::Nothing } else { place.cover };
        let (bar, options) = (&mut self.bars[index], &config.bar);
        bar.dock(place, options);
        let is_over = bar.come_or_go(cover, is_here);
        let song = live.playing.map(|playing| &playing.song);
        let content =
            collect(options, |module| content(module, options, screen, status, song, live.now));
        let programs = self.programs.as_ref();
        let picture = |icon: &Icon| match icon {
            Icon::Cover(_) => live.playing.and_then(|playing| playing.cover.clone()),
            Icon::Program(id) => programs.and_then(|(catalog, _)| catalog.icon(id)),
            _ => None,
        };
        let shown = bar.show(content);
        bar.set_open(command.filter(|_| is_here));
        let all = all.unwrap_or(place.bounds);
        let behind = self.backing.as_ref().map(|b| b.color(bar.rect(), place.bounds, all));
        let mut colors = options.colors_over(behind.filter(|_| !is_over));
        if is_over {
            // Not to mix with the application that is behind.
            colors = options.colors_over(Some(config.theme.surface));
            colors.background = config.theme.surface.alpha(246);
        }
        let drawn = match &self.canvas {
            Some(canvas) => bar.draw(canvas, shown, &picture, live.levels, (config, colors)),
            None => Ok(()),
        };
        bar.panel.set_visible(cover != Cover::Theirs);
        drawn
    }

    fn refresh_dock(&mut self, config: &Arc<Config>, is_trash_full: bool) -> Result<()> {
        let desk = self.desk.clone();
        let main = desk.places.iter().find(|place| place.is_primary).or(desk.places.first());
        let Some(place) = main.filter(|_| desk.has_dock) else {
            self.dock = None;
            return Ok(());
        };
        self.canvas()?;
        let mut dock = match self.dock.take() {
            Some(dock) => dock,
            None => {
                let dock = Dock::new()?;
                if let Some((_, messages)) = &self.programs {
                    if dock.wants_pins() {
                        let _ = messages.send(catalog::Message::Taskbar);
                    }
                    let side = catalog::side(place.scale);
                    let _ = messages.send(catalog::Message::Need(side, dock.needed()));
                }
                dock
            }
        };
        if let Some((catalog, messages)) = self.programs.as_ref().filter(|_| dock.wants_pins()) {
            if let Some(pins) = catalog.taskbar() {
                dock.import(&pins);
                let side = catalog::side(place.scale);
                let _ = messages.send(catalog::Message::Need(side, dock.needed()));
            }
        }
        let is_open = |open: &Open| {
            open.closing.is_none() && matches!(open.command, Some(Command::Program(..)))
        };
        dock.is_busy = self.open.as_ref().is_some_and(is_open);
        dock.update(place, &desk.apps, is_trash_full, config);
        let all = desk.places.iter().map(|p| p.bounds).reduce(|a, b| a.union(&b));
        let all = all.unwrap_or(place.bounds);
        let backing = self.backing.as_ref().map(|backing| (backing, place.bounds, all));
        let icon = |id: &str| self.programs.as_ref()?.0.icon(id);
        let name = |program: &str| self.name_of(program);
        let result = match &self.canvas {
            Some(canvas) => dock.draw(canvas, &icon, &name, backing),
            None => Ok(()),
        };
        dock.panel.set_visible(place.cover != Cover::Theirs);
        self.dock = Some(dock);
        result
    }

    /// Opens the menu of something in the Dock.
    fn open_dock_menu(&mut self, tile: &Tile, area: Rect) {
        let (Some(program), Some((spot, place))) = (tile.program(), self.spot_of(area)) else {
            return;
        };
        let config = shared().config.clone();
        let items = match &**program {
            DOWNLOADS => menus::folder(menus::DOWNLOADS_FOLDER),
            TRASH => menus::trash(false),
            FULL_TRASH => menus::trash(true),
            _ => {
                let Tile::App { app, is_pinned, .. } = tile else { return };
                let windows = app.as_ref().map_or_else(Vec::new, |app| app.windows.clone());
                let name = dock::label(tile, &|program| self.name_of(program));
                let front = Front { name, program: program.clone(), windows, ..self.front(&place) };
                let context = Context {
                    binds: &config.binds,
                    character: &character,
                    front: &front,
                    state: self.state(),
                };
                context.program(*is_pinned)
            }
        };
        // Above the Dock, whatever the room that windows have is.
        let spot = Spot { work: Rect { h: area.y - place.bounds.y, ..place.bounds }, ..spot };
        let menu = self.canvas().and_then(|canvas| {
            Menu::open("dock", canvas, spot, From::Middle(area), items, &config)
        });
        self.opener = Some((Command::Program(program.clone(), Errand::Activate), area));
        self.show(menu, None, &config);
    }

    /// Asks a question in the middle of the monitor that has the focus.
    fn ask(&mut self, question: Question) {
        let focused = self.desk.places.iter().find(|place| place.screen.focused);
        let area = focused.map_or_else(Rect::default, |place| place.bounds);
        let Some((spot, _)) = self.spot_of(area) else { return };
        let config = shared().config.clone();
        let dialog = self.canvas().and_then(|c| Dialog::open(c, spot, question, &config));
        self.show(dialog, None, &config);
    }

    /// Asks once for the icons and the names of the applications that are open.
    fn need_icons(&mut self, desk: &Desk) {
        let new: Vec<String> = desk
            .apps
            .iter()
            .filter(|app| !app.program.is_empty() && self.asked.insert(app.program.clone()))
            .map(|app| app.program.to_string())
            .collect();
        if let Some((_, messages)) = self.programs.as_ref().filter(|_| !new.is_empty()) {
            let scale = desk.places.iter().map(|place| place.scale).fold(1.0, f64::max);
            let _ = messages.send(catalog::Message::Need(catalog::side(scale), new));
        }
    }

    /// What people call a program.
    fn name_of(&self, program: &str) -> String {
        let known = || self.programs.as_ref()?.0.name(program);
        known_name(program)
            .map(str::to_owned)
            .or_else(known)
            .unwrap_or_else(|| guessed_name(program))
    }

    /// The application in front on a monitor, for its menus.
    fn front(&self, place: &Place) -> Front {
        let Shown { window, is_floating, is_fullscreen, layout, workspace } = place.front;
        let has_window = |app: &&Running| app.windows.iter().any(|open| Some(open.id) == window);
        let app = self.desk.apps.iter().find(has_window);
        let program = app.map_or_else(|| DESKTOP.into(), |app| app.program.clone());
        let mut windows = app.map_or_else(Vec::new, |app| app.windows.clone());
        for open in &mut windows {
            open.focused = Some(open.id) == window;
        }
        let name = self.name_of(&program);
        Front { name, program, windows, is_floating, is_fullscreen, layout, workspace }
    }

    /// What the options of the menus show.
    fn state(&self) -> State {
        State {
            awake: power::is_awake(),
            bar: self.desk.has_bar,
            dock: self.desk.has_dock,
            taskbar: !shared().hides_taskbar,
            suspended: keyboard::is_suspended(),
            starts_with_session: autostart::is_enabled(),
        }
    }

    fn save(&mut self) {
        let bars = self.bars.iter().map(|bar| window::id(bar.panel.hwnd));
        let windows: Vec<WindowId> =
            bars.chain(self.dock.as_ref().and_then(Dock::windows)).collect();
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
        let start = Instant::now();
        self.open_or_close(overlay, spot, live, config);
        log::debug!("a panel was ready in {:.0?}", start.elapsed());
    }

    fn open_or_close(&mut self, overlay: Overlay, spot: Spot, live: &Live, config: &Arc<Config>) {
        let kind = std::mem::discriminant(&overlay);
        if self.open.as_ref().is_some_and(|o| o.closing.is_none() && o.overlay == Some(kind)) {
            return self.react(|view| view.toggled());
        }
        self.opener = match overlay {
            Overlay::Player => Some(Action::ShowPlayer),
            Overlay::Mixer => Some(Action::ShowMixer),
            Overlay::Controls => Some(Action::ShowControls),
            Overlay::Calendar => Some(Action::ShowCalendar),
            Overlay::Power => Some(Action::ShowPowerMenu),
            _ => None,
        }
        .map(|action| (Command::Run(action), spot.work));
        // Any other one is replaced, once the new one has the keyboard.
        match overlay {
            Overlay::Sheet => {
                let sheet = self.canvas().and_then(|canvas| Sheet::open(canvas, spot, config));
                self.show(sheet, Some(kind), config);
            }
            Overlay::Calendar => {
                let anchor = self.anchor(Module::Clock, spot.work);
                let calendar =
                    self.canvas().and_then(|canvas| Calendar::open(canvas, spot, anchor, config));
                self.show(calendar, Some(kind), config);
            }
            Overlay::Power => {
                let anchor = self.anchor(Module::Power, spot.work);
                let (front, state) = (Front::default(), self.state());
                let character = &character;
                let items = Context { binds: &config.binds, character, front: &front, state };
                let (items, from) = (items.power(), From::Middle(anchor));
                let menu = self
                    .canvas()
                    .and_then(|canvas| Menu::open("power", canvas, spot, from, items, config));
                self.show(menu, Some(kind), config);
            }
            Overlay::Mixer => {
                let Some(programs) = self.programs.clone() else { return };
                let anchor = self.anchor(Module::Volume, spot.work);
                let mixer = self.canvas().and_then(|canvas| {
                    MixerPanel::open(canvas, spot, anchor, &programs, live, config)
                });
                self.show(mixer, Some(kind), config);
            }
            Overlay::Controls => {
                let anchor = self.anchor(Module::Controls, spot.work);
                let center = self
                    .canvas()
                    .and_then(|canvas| Center::open(canvas, spot, anchor, live, config));
                self.show(center, Some(kind), config);
            }
            Overlay::Themes => {
                let themes =
                    self.canvas().and_then(|canvas| Themes::open(canvas, spot, live, config));
                self.show(themes, Some(kind), config);
            }
            Overlay::Player => {
                let anchor = self.anchor(Module::Music, spot.work);
                let player = self
                    .canvas()
                    .and_then(|canvas| Player::open(canvas, spot, anchor, live, config));
                self.show(player, Some(kind), config);
            }
            Overlay::Launcher(windows) => {
                let Some((catalog, messages)) = self.programs.clone() else { return };
                let launcher = self.canvas().and_then(|canvas| {
                    Launcher::open(canvas, spot, windows, &catalog, &messages, config)
                });
                self.show(launcher, Some(kind), config);
            }
            Overlay::Launchpad => {
                let Some((catalog, messages)) = self.programs.clone() else { return };
                let desk = self.desk.clone();
                let near = |place: &&Place| place.bounds.distance_sq(spot.work.center());
                let Some(place) = desk.places.iter().min_by_key(near) else { return };
                let all = desk.places.iter().map(|p| p.bounds).reduce(|a, b| a.union(&b));
                let backing = self.backing.as_ref();
                let wallpaper = backing.map(|backing| {
                    Arc::new(backing.out_of_focus(place.bounds, all.unwrap_or(place.bounds)))
                });
                let dock = self.dock.as_ref().filter(|_| place.is_primary && desk.has_dock);
                let room = dock.map_or(0.0, Dock::room);
                let screen = (place.bounds, place.scale);
                let launchpad = self.canvas().and_then(|canvas| {
                    Launchpad::open(canvas, screen, room, wallpaper, &catalog, &messages, config)
                });
                self.show(launchpad, Some(kind), config);
            }
            Overlay::Overview(stages, choice) => {
                let Some((catalog, messages)) = self.programs.clone() else { return };
                let (backing, desk) = (self.backing.clone(), self.desk.clone());
                let all = desk.places.iter().map(|p| p.bounds).reduce(|a, b| a.union(&b));
                let wallpaper = |area: Rect| {
                    let place = desk.places.iter().find(|p| p.bounds.intersects(&area));
                    let bounds = place.map_or(area, |place| place.bounds);
                    let view = backing.as_ref()?.view(area, bounds, all.unwrap_or(bounds), 1);
                    Some(Arc::new(view))
                };
                let overview = self.canvas().and_then(|canvas| {
                    let wallpaper = &wallpaper;
                    Overview::open(canvas, stages, choice, &catalog, &messages, wallpaper, config)
                });
                self.show(overview, Some(kind), config);
            }
        }
    }

    /// Where a module is, for a panel that opens on this part of the screen. Without it, the
    /// panel goes to the top, in the middle.
    fn anchor(&self, module: Module, work: Rect) -> Rect {
        let shown = self.bars.iter().filter_map(|bar| bar.module(module));
        shown.min_by_key(|rect| work.distance_sq(rect.center())).unwrap_or(Rect { h: 0, ..work })
    }

    fn show(
        &mut self,
        opened: Result<impl View + 'static>,
        overlay: Option<Discriminant<Overlay>>,
        config: &Config,
    ) {
        match opened {
            Ok(mut view) => {
                let length = config.animations.duration().min(Duration::from_millis(150));
                let fades = view.fades() && !length.is_zero() || !view.is_ready();
                let fading = fades.then(|| (Instant::now(), length.max(FRAME)));
                if fading.is_some() {
                    view.panel().set_opacity(0);
                }
                // Before it takes the keyboard, for the window manager not to take it back.
                shared().occupied = true;
                view.show();
                self.mouse = window::cursor();
                window::focus(window::id(view.panel().hwnd));
                let focusing = Some(Instant::now() + FOCUS_PATIENCE);
                let view = Box::new(view);
                let mut open = Open {
                    view,
                    overlay,
                    fading,
                    focusing,
                    closing: None,
                    command: None,
                    monitor: None,
                };
                if let Some((command, at)) = self.opener.take() {
                    let near = |place: &&Place| place.bounds.distance_sq(at.center());
                    let place = self.desk.places.iter().min_by_key(near);
                    open.monitor = place.map(|place| place.monitor.clone());
                    open.command = Some(command);
                }
                self.open = Some(open);
            }
            Err(e) => self.fail(&e),
        }
    }

    /// Opens a menu next to an area of the screen, or closes it.
    fn open_menu(&mut self, kind: MenuKind, title: Rect) {
        let command = Command::ShowMenu(kind);
        if self.opened_by(&command) {
            return self.react(|_| Reaction::CLOSE);
        }
        let Some((spot, place)) = self.spot_of(title) else { return };
        let config = shared().config.clone();
        let (front, state) = (self.front(&place), self.state());
        let context = Context { binds: &config.binds, character: &character, front: &front, state };
        let items = menus::items(kind, &context);
        let menu = self.canvas().and_then(|canvas| {
            Menu::open(kind.name(), canvas, spot, From::Title(title), items, &config)
        });
        self.opener = Some((command, title));
        self.show(menu, None, &config);
    }

    /// Whether this is what opened the panel that is open.
    fn opened_by(&self, command: &Command) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.closing.is_none() && open.command.as_ref() == Some(command))
    }

    /// The monitor of an area of the screen, and what is there.
    fn spot_of(&self, area: Rect) -> Option<(Spot, Place)> {
        let monitors = monitors::list();
        let distance = |m: &&MonitorInfo| m.bounds.distance_sq(area.center());
        let monitor = monitors.iter().min_by_key(distance)?;
        let known = self.desk.places.iter().find(|place| place.monitor == monitor.id);
        let spot = Spot { work: monitor.work, scale: monitor.scale };
        Some((spot, known.cloned().unwrap_or_default()))
    }

    /// Goes to the menu on the left or on the right of the one that is open.
    fn next_menu(&mut self, forward: bool) {
        let kinds = [MenuKind::System, MenuKind::App].into_iter();
        let kinds: Vec<MenuKind> = kinds.chain(MenuKind::TITLES.map(|(kind, _)| kind)).collect();
        let current = kinds.iter().position(|kind| self.opened_by(&Command::ShowMenu(*kind)));
        let Some(current) = current else { return };
        let count = kinds.len();
        let next = kinds[(current + if forward { 1 } else { count - 1 }) % count];
        let command = Command::ShowMenu(next);
        // On the monitor where the menus are.
        let at = self.open.as_ref().map(|open| open.view.describe()["rect"].clone());
        let at: Rect = at.and_then(|rect| serde_json::from_value(rect).ok()).unwrap_or_default();
        let titles = self.bars.iter().filter_map(|bar| bar.place_of(&command));
        if let Some(title) = titles.min_by_key(|title| gap_sq(title, &at)) {
            self.open_menu(next, title);
        }
    }

    /// Lets the open panel do something, and does what it wants.
    fn react(&mut self, f: impl FnOnce(&mut dyn View) -> Reaction) {
        let Some(open) = self.open.as_mut() else { return };
        let reaction = f(open.view.as_mut());
        if reaction.close {
            self.close_panel(reaction.run);
        } else {
            self.run(reaction.run, Rect::default());
        }
    }

    fn close_panel(&mut self, run: Option<Command>) {
        if let Some(open) = self.open.as_mut().filter(|open| open.closing.is_none()) {
            open.closing = Some(Instant::now() + open.view.leave());
            // Before the window manager looks at it.
            {
                let mut shared = shared();
                (shared.occupied, shared.choice) = (false, None);
            }
            // First, so that the focus goes straight to the right window.
            self.run(run, Rect::default());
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
        let is_open = |overlay: Overlay| {
            let kind = Some(std::mem::discriminant(&overlay));
            let open = self.open.as_ref();
            open.is_some_and(|open| open.closing.is_none() && open.overlay == kind)
        };
        let controlling = is_open(Overlay::Controls);
        let mixing = controlling || is_open(Overlay::Mixer);
        if mixing != self.mixing {
            self.tell_status(status::Message::WatchMixer(mixing));
            self.mixing = mixing;
        }
        if controlling != self.controlling {
            self.tell_devices(devices::Message::Watch(controlling));
            self.controlling = controlling;
        }
        if !self.prepared {
            self.prepare(config);
        }
        if !same {
            self.commands.watch(wanted.as_ref().map(|config| &config.bar), |name, text| {
                change(|shared| shared.said.entry(name).or_default(), text);
            });
            self.tell_status(status::Message::Watch(wanted.clone()));
            self.watching = wanted;
        }
    }

    /// Listens to the music while it plays in front of someone.
    fn hear(&mut self, config: &Config, live: &Live) {
        let is_playing = live.playing.is_some_and(|playing| playing.song.playing);
        let is_shown = || self.bars.iter().any(|bar| bar.module(Module::Music).is_some());
        let hearing = config.bar.visualizer && is_playing && is_shown();
        if hearing != self.hearing {
            self.hearing = hearing;
            if let Some(visualizer) = &self.visualizer {
                let _ = visualizer.send(hearing);
            }
        }
    }

    /// Lists the programs in advance, if the launcher is likely to be used.
    fn prepare(&mut self, config: &Config) {
        let is_bound = config.binds.values().any(|action| *action == Action::ShowLauncher);
        if let Some((_, messages)) = self.programs.as_ref().filter(|_| is_bound) {
            let scale = monitors::list().iter().map(|m| m.scale).fold(1.0, f64::max);
            let _ = messages.send(catalog::Message::Prepare(catalog::side(scale)));
            self.prepared = true;
        }
    }

    fn tell_status(&self, message: status::Message) {
        if let Some(status) = &self.status {
            let _ = status.send(message);
        }
    }

    fn tell_devices(&self, message: devices::Message) {
        if let Some(devices) = &self.devices {
            let _ = devices.send(message);
        }
    }

    fn tell_media(&self, message: media::Message) {
        if let Some(media) = &self.media {
            let _ = media.send(message);
        }
    }

    // ----- Input -----

    fn handle(&mut self, window: HWND, input: Input) {
        self.clicked = matches!(
            input,
            Input::Click(_) | Input::RightClick(_) | Input::MiddleClick(_) | Input::Wheel(..)
        );
        let offset = self.open.as_ref().and_then(|open| open.view.offset(window));
        if let (Some(open), Some(offset)) = (&mut self.open, offset) {
            let inside = input.offset(offset);
            if inside.point().is_some_and(|at| open.view.is_outside(at)) {
                // The shadow of a panel covers what is around it.
                if let Some((below, input)) = self.below(window, input) {
                    return self.handle_below(below, input);
                }
            }
            let Some(open) = &mut self.open else { return };
            let input = inside;
            if let Input::Hover(_) | Input::Drag(_) = input {
                set_cursor(window, Shape::Arrow);
                // The system also says so when something moves under a still mouse, which
                // must not undo what the keyboard selected.
                if std::mem::replace(&mut self.mouse, window::cursor()) == self.mouse {
                    return;
                }
            }
            return match input {
                Input::Press(at) | Input::RightClick(at) if open.view.is_outside(at) => {
                    self.react(|_| Reaction::CLOSE);
                }
                Input::Deactivated if !open.view.outlives_focus() => self.open = None,
                // Only the window that had the keyboard matters.
                Input::Deactivated if open.view.panel().hwnd != window => {}
                Input::Deactivated | Input::Close => self.react(|_| Reaction::CLOSE),
                _ => self.react(|view| view.handle(input)),
            };
        }
        if let Some(tray) = self.tray.as_mut().filter(|tray| tray.hwnd == window) {
            match input {
                Input::Tray(at) => self.open_menu(MenuKind::Reka, Rect::new(at.x, at.y, 1, 1)),
                Input::ExplorerRestarted => {
                    tray.forget();
                    self.bars.iter_mut().for_each(Bar::forget_place);
                    self.dock.iter_mut().for_each(Dock::forget_place);
                }
                _ => {}
            }
            return;
        }
        if let Some(switcher) = self.switcher.as_mut().filter(|s| s.panel.hwnd == window) {
            let outcome = switcher.handle(input);
            return self.end_switch(outcome);
        }
        if let Input::Rearrange = input {
            self.dock.iter_mut().for_each(Dock::rearrange);
            return self.bars.iter_mut().for_each(Bar::rearrange);
        }
        self.handle_below(window, input);
    }

    /// The bar that is under a point of another window, and what happens there.
    fn below(&self, window: HWND, input: Input) -> Option<(HWND, Input)> {
        let (at, corner) = (input.point()?, window::outer_rect(window::id(window))?);
        let on_screen = Point { x: corner.x + at.x, y: corner.y + at.y };
        let is_there = |bar: &&Bar| bar.panel.is_visible() && bar.rect().contains(on_screen);
        let bar = self.bars.iter().find(is_there)?;
        let by = Point { x: corner.x - bar.rect().x, y: corner.y - bar.rect().y };
        Some((bar.panel.hwnd, input.offset(by)))
    }

    /// What the mouse does to the bars and to the Dock.
    fn handle_below(&mut self, window: HWND, input: Input) {
        if let Some(dock) = self.dock.as_mut().filter(|dock| dock.panel.hwnd == window) {
            match dock.handle(input) {
                dock::Reaction::None => {}
                dock::Reaction::Run(command) => self.run(Some(command), Rect::default()),
                dock::Reaction::Menu(tile, area) => self.open_dock_menu(&tile, area),
            }
            return;
        }
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.panel.hwnd == window) else { return };
        let command = match input {
            Input::Click(at) => bar.click(at),
            Input::RightClick(at) => bar.right_click(at),
            Input::MiddleClick(at) => bar.middle_click(at),
            Input::Wheel(delta, at) => bar.turn_wheel(delta, at),
            Input::Hover(at) => {
                bar.hover(Some(at));
                // Once a menu is open, the others open as soon as the mouse is over their title.
                let command = bar.click(at);
                let is_menu = |command: &Command| matches!(command, Command::ShowMenu(kind) if *kind != MenuKind::Reka);
                let open = self.open.as_ref().filter(|open| open.closing.is_none());
                let open = open.and_then(|open| open.command.as_ref());
                command.filter(|new| {
                    open.is_some_and(|old| is_menu(old) && is_menu(new) && old != new)
                })
            }
            Input::Leave => {
                bar.hover(None);
                None
            }
            _ => None,
        };
        let anchor = match input {
            Input::Click(at) | Input::RightClick(at) | Input::Hover(at) => bar.area(at),
            _ => Rect::default(),
        };
        if command.is_none() && matches!(input, Input::Click(_)) {
            // Nothing there: what is open goes away.
            return self.react(|_| Reaction::CLOSE);
        }
        self.run(command, anchor);
    }

    /// `anchor` is what was clicked.
    fn run(&mut self, command: Option<Command>, anchor: Rect) {
        if let Some(command) = &command {
            log::debug!("command: {command:?}");
        }
        match command {
            None => {}
            Some(Command::Run(action)) if self.clicked => send(Event::Clicked(action)),
            Some(Command::Run(action)) => send(Event::Action(action)),
            Some(Command::PlayPause) => self.tell_media(media::Message::PlayPause),
            Some(Command::NextSong) => self.tell_media(media::Message::Next),
            Some(Command::PreviousSong) => self.tell_media(media::Message::Previous),
            Some(Command::Seek(to)) => self.tell_media(media::Message::Seek(to)),
            Some(Command::ToggleMute) => self.tell_status(status::Message::ToggleMute),
            Some(Command::ChangeVolume(by)) => {
                self.tell_status(status::Message::ChangeVolume(by));
            }
            Some(Command::SetVolume(target, volume)) => {
                self.tell_status(status::Message::SetVolume(target, volume));
            }
            Some(Command::SetOutput(id)) => self.tell_status(status::Message::SetOutput(id)),
            Some(Command::Change(what)) => self.tell_devices(devices::Message::Change(what)),
            Some(Command::SetAutostart(on)) => tray::set_autostart(on),
            Some(Command::ShowMenu(kind)) => self.open_menu(kind, anchor),
            Some(Command::NextMenu(forward)) => self.next_menu(forward),
            Some(Command::Type(combo)) => send(Event::Type(combo)),
            Some(Command::Confirm(what)) => self.ask(Question::power(what)),
            Some(Command::ConfirmEmptyTrash) => self.ask(Question::trash()),
            Some(Command::EmptyTrash) => launch::empty_trash(),
            Some(Command::About(program)) => log::info!("about {program}"),
            Some(Command::Program(program, Errand::Pin(keep))) => {
                self.dock.iter_mut().for_each(|dock| dock.pin(&program, keep));
            }
            Some(Command::Program(program, errand)) => send(Event::Program(program, errand)),
            Some(Command::Launch(launch)) => {
                self.dock.iter_mut().for_each(|dock| dock.announce(&launch.file));
                send(Event::Launch(launch));
            }
            Some(Command::CloseWindow(id)) => send(Event::CloseWindow(id)),
            Some(Command::SendWindow(id, n)) => send(Event::SendWindow(id, n)),
            Some(Command::Copy(text)) => launch::copy(text),
            Some(Command::Refresh(name)) => self.commands.refresh(name),
        }
    }
}
