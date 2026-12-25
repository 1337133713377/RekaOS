//! The window manager thread: turns events into state changes, and state into
//! window positions.
//!
//! Two rules keep it reliable. Events are only hints: they come late, and can get
//! lost when the system is busy. So the real state of a window is always read again
//! before acting on it, and everything is checked once per second anyway. And nothing
//! here waits for another application, so a frozen one cannot freeze the rest.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::anim::{path_is_clear, Animator};
use reka_core::bar::{self, BarOptions, Scratchpad, Screen, Space};
use reka_core::config::{Color, HideMethod, Rgba, RuleMode};
use reka_core::launcher::Launch;
use reka_core::overview::Choice;
use reka_core::ring::Ring;
use reka_core::theme::{Around, Theme};
use reka_core::tints::Tints;
use reka_core::wm::{Snapshot, Target, WorkspaceState, SCRATCHPAD};
use reka_core::{
    Action, Config, Fullscreen, MonitorInfo, NewWindow, Placement, Point, Rect, Visibility,
    WindowId, Wm,
};
use serde_json::{json, Value};
use windows::core::HSTRING;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::UI::Shell::{
    AssocQueryStringW, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_EXECUTABLE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
};

use crate::files::{self, Stamp};
use crate::ipc::{Request, Response, Topic};
use crate::session::{self, Original};
use crate::shell::Shell;
use crate::ui::borders::{self, Border};
use crate::ui::{Overlay, Spot};
use crate::window::{self, Class, Margins};
use crate::{
    appearance, keyboard, launch, monitors, mouse, power, ui, wallpaper, Event, WindowEvent,
};

mod grab;

use grab::{Asked, Grab};

/// Time given to applications to act on a position change.
const SETTLE: Duration = Duration::from_millis(100);
/// How long a cloaking change may take to be reported.
const CLOAK_DELAY: Duration = Duration::from_millis(500);
/// A window hidden on another workspace got the focus: time to find out why.
const JUMP_DELAY: Duration = Duration::from_millis(30);
/// After the focused window went away, the system chooses another one: for this long, a new
/// foreground window is not what the user wants, unless Alt+Tab or the like chose it.
const FALLBACK_DELAY: Duration = Duration::from_millis(400);
/// The same as long as nobody uses the mouse either: the system may be slow.
const LONGEST_FALLBACK_DELAY: Duration = Duration::from_secs(1);
/// The foreground window is about to change: when to look again, the first time.
const FOREGROUND_DELAY: Duration = Duration::from_millis(10);
/// The focus was given to a window: when to check that it stays there, the first time.
const FOCUS_DELAY: Duration = Duration::from_millis(40);
/// Windows are changing places in front of each other: when to look again, the first time.
const STACK_DELAY: Duration = Duration::from_millis(15);
/// Windows sends several notifications for one display change.
const DISPLAY_DELAY: Duration = Duration::from_millis(300);
/// Interval between two checks of everything, including the configuration file.
const SWEEP: Duration = Duration::from_secs(1);
/// Windows opened this soon after a `spawn` get the focus.
const SPAWN_GRACE: Duration = Duration::from_secs(5);
/// Longest time spent waiting for the colors of the wallpaper before starting without them.
const WALLPAPER_DELAY: Duration = Duration::from_millis(700);
/// Attempts at moving a window that does not go where it is told.
const MAX_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hidden {
    /// Still in place, but not displayed.
    Cloaked,
    /// Below every monitor. Holds the rectangle it came from.
    Offscreen(Rect),
}

/// What we know about, and did to, a managed window.
struct Managed {
    /// When it appeared.
    since: Instant,
    /// What the shell gives its icon for.
    program: Arc<str>,
    original: Original,
    margins: Margins,
    /// Visible frame we last asked for; `None` when it must be placed again.
    target: Option<Rect>,
    last: Option<Placement>,
    hidden: Option<Hidden>,
    /// Sliding out of view, to be hidden on arrival.
    leaving: bool,
    /// Cloaking had no effect on this window.
    uncloakable: bool,
    /// Last time we showed or hid it.
    changed: Instant,
    /// When to compare its real state with the wanted one.
    check: Option<Instant>,
    attempts: u8,
    /// Position the application insists on, despite our attempts.
    accepted: Option<Rect>,
    /// To give applications time while the mouse resizes them.
    asked: Option<Asked>,
    /// The line that the system draws around it.
    border: Option<u32>,
    square: bool,
    /// Where its visible frame is on the screen, for the border that we draw. `None`
    /// when it must have none.
    ring: Option<Rect>,
    marked_fullscreen: bool,
}

impl Managed {
    fn check_at(&mut self, when: Instant) {
        self.check = Some(self.check.map_or(when, |c| c.min(when)));
    }

    /// Whether it appeared so recently that the system may not have given it the focus yet.
    fn is_new(&self, now: Instant) -> bool {
        now.duration_since(self.since) < FOCUS_DELAY
    }
}

pub struct App {
    events: Receiver<Event>,
    config: Arc<Config>,
    config_path: PathBuf,
    loaded_stamp: Stamp,
    /// Stamp of the previous poll: the file is read once it stopped changing.
    seen_stamp: Stamp,
    /// There was no configuration file before us.
    first_run: bool,
    next_sweep: Instant,
    wm: Wm,
    managed: HashMap<WindowId, Managed>,
    /// Windows we are not allowed to control.
    refused: HashSet<WindowId>,
    animator: Animator,
    shell: Shell,
    /// Managed window that has the keyboard, as far as we know.
    os_focus: Option<WindowId>,
    /// An action ran: make sure that the focus really is where it should be.
    refocus: bool,
    /// Focused window at the time the others were last brought to the front.
    raised_for: Option<WindowId>,
    /// Window that something else than us is moving or resizing, or that the mouse holds,
    /// and its initial frame.
    drag: Option<(WindowId, Rect)>,
    /// The window that the mouse holds, thanks to a binding.
    grab: Option<Grab>,
    jump: Option<(WindowId, Instant)>,
    displays_due: Option<Instant>,
    /// The foreground window was changing: when to look again, after how long.
    foreground_due: Option<(Instant, Duration)>,
    /// The same after giving the focus.
    focus_due: Option<(Instant, Duration)>,
    /// The window that had it before.
    focus_before: Option<WindowId>,
    /// The windows in front may not be there yet: when to look again, after how long.
    stack_due: Option<(Instant, Duration)>,
    /// When the window that had the focus was closed or minimized.
    focus_lost: Option<Instant>,
    /// Checks in a row that found no foreground window.
    unfocused: u8,
    spawned: Option<Instant>,
    /// A minimized window that the user wants to see.
    restoring: Option<WindowId>,
    borders_supported: bool,
    /// Something with a border moved without us.
    rings_due: bool,
    /// The theme of the configuration file, while another one may be tried.
    kept_theme: Theme,
    /// What the wallpaper was when its colors were asked for.
    wallpaper: Option<wallpaper::Source>,
    around: Around,
    /// Toggled by the user, until the next start.
    bar_shown: bool,
    hides_taskbar: bool,
    /// Something that the bar shows may have changed.
    bar_due: bool,
    dirty: bool,
    quit: bool,
}

impl App {
    /// Must be called on the thread that will [`run`](Self::run) it.
    pub fn new(events: Receiver<Event>, config_path: PathBuf) -> Result<Self, String> {
        let shell = Shell::connect();
        let recovered = session::recover(&shell);
        if recovered > 0 {
            log::warn!("restored {recovered} windows left by a previous session");
        }

        let loaded_stamp = files::stamp(&config_path);
        let config = files::load_config(&config_path).unwrap_or_else(|e| {
            report(format!("{e}\n\nLa configuration par défaut est utilisée en attendant."));
            Config::default()
        });
        // Loading creates the missing file.
        let first_run = loaded_stamp.is_none();
        let loaded_stamp = loaded_stamp.or_else(|| files::stamp(&config_path));
        let wm = Wm::new(config.tiling(), usable_monitors(&config.bar, true))
            .ok_or("no usable monitor")?;
        let now = Instant::now();
        let mut app = Self {
            events,
            hides_taskbar: config.hide_taskbar,
            kept_theme: config.theme_name,
            wallpaper: None,
            around: Around { is_light: appearance::is_light(), tints: None },
            config: Arc::new(config),
            config_path,
            loaded_stamp,
            seen_stamp: loaded_stamp,
            first_run,
            next_sweep: now + SWEEP,
            wm,
            managed: HashMap::new(),
            refused: HashSet::new(),
            animator: Animator::default(),
            shell,
            os_focus: None,
            refocus: false,
            raised_for: None,
            drag: None,
            grab: None,
            jump: None,
            displays_due: None,
            foreground_due: None,
            focus_due: None,
            focus_before: None,
            stack_due: None,
            focus_lost: None,
            unfocused: 0,
            spawned: None,
            restoring: None,
            borders_supported: true,
            rings_due: false,
            bar_shown: true,
            bar_due: true,
            dirty: true,
            quit: false,
        };
        if app.kept_theme.is_from_wallpaper() {
            // Not to begin with other colors, unless this takes too long.
            let tints = app.look_at_wallpaper().and_then(|t| t.recv_timeout(WALLPAPER_DELAY).ok());
            app.around.tints = tints;
        }
        app.wear(app.kept_theme);
        app.configure();
        app.adopt_open_windows();
        for command in app.config.startup.clone() {
            app.launch(Launch::command(&command));
        }
        Ok(app)
    }

    /// Runs until the user quits, then puts every window back.
    pub fn run(mut self) {
        self.sync();
        if self.first_run {
            self.toggle_panel(Overlay::Sheet);
        }
        while !self.quit {
            let first = if self.is_still() {
                self.events.recv_timeout(self.time_to_next_deadline()).ok()
            } else {
                self.events.try_recv().ok()
            };
            // Bounded, so that a flood of events cannot starve the animations.
            let batch: Vec<Event> =
                first.into_iter().chain(self.events.try_iter().take(1000)).collect();
            for event in batch {
                self.handle(event);
                self.bar_due = true;
            }
            self.run_timers();
            self.follow_mouse();
            if self.dirty {
                self.sync();
            }
            if std::mem::take(&mut self.rings_due) {
                self.publish_rings();
            }
            if std::mem::take(&mut self.bar_due) {
                self.publish_bar();
            }
            if !self.is_still() {
                self.animate();
                window::wait_for_frame();
            }
        }
        self.shut_down();
    }

    /// Whether nothing moves from one frame to the next.
    fn is_still(&self) -> bool {
        self.animator.is_idle() && self.grab.is_none()
    }

    fn shut_down(mut self) {
        // First, so that maximized windows get the whole screen back.
        ui::stop();
        log::info!("restoring {} windows", self.managed.len());
        for (id, m) in &mut self.managed {
            if std::mem::take(&mut m.marked_fullscreen) {
                self.shell.mark_fullscreen(*id, false);
            }
        }
        session::restore(&self.shell, &self.originals());
        session::clear();
    }

    // ----- Configuration -----

    fn configure(&mut self) {
        keyboard::set_binds(self.config.binds.clone());
        mouse::set_followed(self.config.behavior.focus_follows_mouse);
        self.animator.duration = self.config.animations.duration();
        self.animator.curve = self.config.animations.curve;
        self.wm.set_options(self.config.tiling());
        self.dirty = true;
    }

    fn reload(&mut self) {
        self.loaded_stamp = files::stamp(&self.config_path);
        match files::load_config(&self.config_path) {
            Ok(config) => {
                log::info!("configuration reloaded");
                self.kept_theme = config.theme_name;
                let old = std::mem::replace(&mut self.config, Arc::new(config));
                self.wear(self.kept_theme);
                if self.kept_theme.is_from_wallpaper() {
                    self.look_at_wallpaper();
                }
                self.configure();
                if old.bar != self.config.bar {
                    self.on_displays_changed();
                }
                if old.hide_taskbar != self.config.hide_taskbar {
                    self.hides_taskbar = self.config.hide_taskbar;
                }
            }
            Err(e) => report(format!("{e}\n\nLa configuration précédente reste active.")),
        }
    }

    /// Shows everything with the colors of a theme.
    fn wear(&mut self, theme: Theme) {
        Arc::make_mut(&mut self.config).wear(theme, &self.around);
        ui::set_around(self.around);
        self.dirty = true;
    }

    /// Follows the setting of Windows.
    fn check_appearance(&mut self) {
        let is_light = appearance::is_light();
        if is_light != self.around.is_light {
            self.around.is_light = is_light;
            self.wear(self.config.theme_name);
        }
    }

    fn set_theme(&mut self, theme: Theme) {
        match files::set_theme(&self.config_path, theme) {
            Ok(()) => self.reload(),
            Err(e) => {
                self.wear(self.kept_theme);
                report(format!("Le thème n'a pas pu être changé dans la configuration.\n\n{e}"));
            }
        }
    }

    /// Asks for the colors of the wallpaper, unless it is still the same. They come with
    /// [`Event::Wallpaper`] too.
    fn look_at_wallpaper(&mut self) -> Option<Receiver<Tints>> {
        let source = wallpaper::current();
        if self.wallpaper.as_ref() == Some(&source) {
            return None;
        }
        self.wallpaper = Some(source.clone());
        Some(wallpaper::look(source))
    }

    fn poll_config(&mut self) {
        let stamp = files::stamp(&self.config_path);
        // Editors may delete the file before writing it again: wait for it.
        if stamp.is_some() && stamp != self.loaded_stamp && stamp == self.seen_stamp {
            self.reload();
        }
        self.seen_stamp = stamp;
    }

    // ----- Events -----

    fn handle(&mut self, event: Event) {
        match event {
            Event::Window(event, id) => self.on_window(event, id),
            Event::DisplaysChanged => self.displays_due = Some(Instant::now() + DISPLAY_DELAY),
            Event::ExplorerRestarted => self.on_explorer_restarted(),
            Event::Action(action) => self.act_with_mouse(&action),
            Event::Clicked(action) => self.act(&action),
            Event::Mouse { action, at, wheel } => self.on_mouse(&action, at, wheel),
            Event::Release { canceled } => self.release(canceled),
            Event::MouseOver(id) => self.on_mouse_over(id),
            Event::Launch(launch) => self.launch(launch),
            Event::CloseWindow(id) => self.close(id),
            Event::SendWindow(id, n) => {
                self.wm.send(id, n, false);
                self.dirty = true;
            }
            Event::PanelClosed => {
                // Unless the user already went somewhere else, including another panel.
                if !ui::has_panel() && window::foreground().is_none_or(window::is_ours) {
                    (self.refocus, self.dirty) = (true, true);
                }
            }
            Event::TryTheme(theme) => {
                let theme = theme.unwrap_or(self.kept_theme);
                if theme != self.config.theme_name {
                    self.wear(theme);
                }
            }
            Event::Wallpaper(tints) => {
                self.around.tints = Some(tints);
                ui::set_around(self.around);
                if self.config.theme_name.is_from_wallpaper() {
                    self.wear(self.config.theme_name);
                }
            }
            Event::Request(request, reply) => {
                let response = self.answer(request);
                // The client may have given up.
                let _ = reply.send(response);
            }
        }
    }

    fn on_window(&mut self, event: WindowEvent, id: WindowId) {
        log::trace!("{event:?} {id:?}");
        let now = Instant::now();
        // Often announced a little early, when no window has the foreground.
        if event == WindowEvent::Foreground {
            let foreground = window::foreground();
            if foreground != Some(id) {
                log::debug!("{id:?} got the foreground, but now it is {foreground:?}");
                self.foreground_due = Some((now + FOREGROUND_DELAY, FOREGROUND_DELAY));
            }
        }
        if !self.managed.contains_key(&id) {
            match event {
                WindowEvent::Appeared => {
                    self.manage(id, Target::Focused, false);
                }
                WindowEvent::Foreground if window::foreground() == Some(id) => {
                    if self.manage(id, Target::Focused, true) {
                        self.os_focus = Some(id);
                    }
                }
                WindowEvent::Vanished => {
                    self.refused.remove(&id);
                }
                _ => {}
            }
            return;
        }

        match event {
            WindowEvent::Foreground => self.on_foreground(id, now),
            WindowEvent::Vanished if self.is_gone(id) => self.unmanage(id),
            WindowEvent::Minimized if window::is_minimized(id) => self.on_minimized(id),
            WindowEvent::Appeared => self.on_restored(id),
            WindowEvent::DragStart if self.is_shown(id) && !self.is_held(id) => {
                if let Some(frame) = window::frame_rect(id) {
                    self.animator.cancel(id);
                    self.drag = Some((id, frame));
                }
            }
            WindowEvent::DragEnd => self.on_drag_end(id),
            WindowEvent::Moved | WindowEvent::Cloaked => {
                let free = self.wm.is_floating(id) || self.drag.is_some_and(|(d, _)| d == id);
                let Some(m) = self.managed.get_mut(&id) else { return };
                m.check_at(now + SETTLE);
                // The border cannot wait for that check.
                if event == WindowEvent::Cloaked && m.hidden.is_none() {
                    self.rings_due |= m.ring.take_if(|_| window::is_cloaked(id)).is_some();
                } else if free && m.ring.is_some() && self.animator.current(id, now).is_none() {
                    m.ring = window::frame_rect(id);
                    self.rings_due = true;
                }
            }
            _ => {}
        }
    }

    fn is_shown(&self, id: WindowId) -> bool {
        self.managed.get(&id).is_some_and(|m| m.hidden.is_none())
    }

    /// Whether a managed window was closed, or hidden by its application.
    fn is_gone(&self, id: WindowId) -> bool {
        let same_owner = |m: &Managed| window::pid(id) == m.original.pid;
        !self.managed.get(&id).is_some_and(same_owner) || !window::is_visible(id)
    }

    fn on_foreground(&mut self, id: WindowId, now: Instant) {
        // Events are late: only the current foreground window matters.
        if window::foreground() != Some(id) {
            return;
        }
        self.on_restored(id);
        if self.wm.is_minimized(id) {
            return;
        }
        let is_fallback = self.is_fallback(id, now);
        if is_fallback || self.wm.on_active_workspace(id) {
            self.jump = None;
            self.follow(id, is_fallback);
        } else {
            self.jump = Some((id, now + JUMP_DELAY));
        }
    }

    /// A window on a hidden workspace got the focus. Either the user picked it from
    /// the taskbar or Alt+Tab, and we go there, or the focused window was closed and
    /// the system fell back to this one, in which case we stay.
    fn on_jump(&mut self, id: WindowId, now: Instant) {
        if window::foreground() == Some(id) && self.managed.contains_key(&id) {
            let is_fallback = self.is_fallback(id, now);
            self.follow(id, is_fallback);
        }
    }

    /// Goes to the window that has the foreground, unless the system chose it by itself:
    /// then the focus goes back to the one that we want.
    fn follow(&mut self, id: WindowId, is_fallback: bool) {
        log::debug!(
            "{id:?} got the focus{}",
            if is_fallback { ", but nobody chose it" } else { "" }
        );
        if !is_fallback {
            self.wm.focus(id);
        }
        self.os_focus = Some(id);
        self.dirty = true;
    }

    /// Whether the system gave the focus to a window only because the one that had it went
    /// away.
    fn is_fallback(&mut self, id: WindowId, now: Instant) -> bool {
        let previous = self.os_focus.filter(|previous| *previous != id);
        if let Some(previous) = previous.filter(|p| self.managed.contains_key(p)) {
            // What happened to it may be announced later. What replaces it depends on that.
            if self.is_gone(previous) {
                self.unmanage(previous);
            } else if window::is_minimized(previous) {
                self.on_minimized(previous);
            }
        }
        self.focus_lost.is_some_and(|when| {
            let elapsed = now.duration_since(when);
            let chosen = window::chosen_since(when);
            elapsed < FALLBACK_DELAY && !chosen.chord
                || elapsed < LONGEST_FALLBACK_DELAY && !chosen.any
        })
    }

    fn on_minimized(&mut self, id: WindowId) {
        if !self.wm.is_minimized(id) {
            if self.os_focus == Some(id) {
                self.focus_lost = Some(Instant::now());
            }
            self.wm.minimize(id);
            self.animator.cancel(id);
            self.dirty = true;
        }
    }

    fn on_restored(&mut self, id: WindowId) {
        if self.wm.is_minimized(id) && !window::is_minimized(id) {
            self.wm.unminimize(id);
            if self.restoring.take_if(|wanted| *wanted == id).is_some() {
                self.wm.focus(id);
                self.refocus = true;
            }
            if let Some(m) = self.managed.get_mut(&id) {
                m.target = None;
            }
            self.dirty = true;
        }
    }

    fn on_drag_end(&mut self, id: WindowId) {
        if self.grab.is_some() {
            return; // The mouse is still holding a window.
        }
        let Some((dragged, before)) = self.drag.take() else { return };
        self.raised_for = None;
        let (Some(after), true) = (window::frame_rect(id), dragged == id) else { return };
        self.dirty = true;
        if !window::is_maximized(id) {
            if self.wm.is_floating(id) {
                self.wm.float_moved(id, after);
            } else {
                self.wm.drag_end(id, before, after, window::cursor());
            }
        }
        if let Some(m) = self.managed.get_mut(&id) {
            // Slides from there to its place.
            m.target = Some(after);
            m.check_at(Instant::now() + SETTLE);
        }
    }

    fn on_mouse_over(&mut self, id: WindowId) {
        // Leave menus, the Start menu and other transient windows alone.
        let settled = window::foreground().is_none_or(|f| {
            self.managed.contains_key(&f)
                || matches!(window::class_name(f).as_str(), "Progman" | "WorkerW")
        });
        // The scratchpad stays there until something else is really chosen.
        let can_have_it = self.is_shown(id) && !self.wm.is_under_scratchpad(id);
        if settled && can_have_it && self.drag.is_none() && self.grab.is_none() {
            self.wm.focus(id);
            self.dirty = true;
        }
    }

    fn on_explorer_restarted(&mut self) {
        log::info!("Explorer restarted");
        self.shell.reconnect();
        let cloaked: Vec<WindowId> = self
            .managed
            .iter()
            .filter(|(_, m)| m.hidden == Some(Hidden::Cloaked))
            .map(|(id, _)| *id)
            .collect();
        for id in cloaked {
            self.hide(id);
        }
        self.displays_due = Some(Instant::now() + DISPLAY_DELAY);
    }

    fn on_displays_changed(&mut self) {
        self.bar_due = true;
        if !self.wm.set_monitors(usable_monitors(&self.config.bar, self.bar_shown)) {
            return;
        }
        // The system moved windows around on its own.
        for m in self.managed.values_mut().filter(|m| m.hidden.is_none()) {
            m.target = None;
        }
        // Including, maybe, the hidden ones.
        let now = Instant::now();
        for m in self.managed.values_mut() {
            m.check_at(now);
        }
        self.dirty = true;
    }

    // ----- Timers -----

    fn time_to_next_deadline(&self) -> Duration {
        let checks = self.managed.values().filter_map(|m| m.check);
        let next = checks
            .chain(self.jump.map(|(_, when)| when))
            .chain(self.displays_due)
            .chain(self.foreground_due.map(|(when, _)| when))
            .chain(self.focus_due.map(|(when, _)| when))
            .chain(self.stack_due.map(|(when, _)| when))
            .fold(self.next_sweep, Instant::min);
        next.saturating_duration_since(Instant::now())
    }

    fn run_timers(&mut self) {
        let now = Instant::now();
        if now >= self.next_sweep {
            self.next_sweep = now + SWEEP;
            self.bar_due = true;
            self.poll_config();
            self.check_appearance();
            if self.config.theme_name.is_from_wallpaper() {
                self.look_at_wallpaper();
            }
            self.sweep(now);
        }
        if self.displays_due.is_some_and(|when| now >= when) {
            self.displays_due = None;
            self.on_displays_changed();
        }
        if let Some((_, delay)) = self.foreground_due.take_if(|(when, _)| now >= *when) {
            // After a while, leave it to the sweep: there may be none at all.
            if window::foreground().is_none() && delay < SWEEP / 4 {
                self.foreground_due = Some((now + delay * 2, delay * 2));
            }
            self.check_foreground(now);
        }
        if let Some((_, delay)) = self.focus_due.take_if(|(when, _)| now >= *when) {
            self.check_focus(now, delay);
        }
        if let Some((_, delay)) = self.stack_due.take_if(|(when, _)| now >= *when) {
            self.check_stack(now, delay);
        }
        if let Some((id, _)) = self.jump.take_if(|(_, when)| now >= *when) {
            self.on_jump(id, now);
        }
        let due: Vec<WindowId> = self
            .managed
            .iter()
            .filter(|(_, m)| m.check.is_some_and(|when| now >= when))
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.verify(id, now);
        }
    }

    /// Catches up with whatever happened without us being told.
    fn sweep(&mut self, now: Instant) {
        if let Some((id, _)) = self.drag.filter(|(id, _)| !window::is_being_dragged(*id)) {
            self.on_drag_end(id);
        }
        self.refused.retain(|id| window::exists(*id));
        for id in window::all() {
            if !self.managed.contains_key(&id) {
                self.manage(id, Target::Focused, false);
            }
        }
        for m in self.managed.values_mut() {
            m.check_at(now);
        }
        self.check_foreground(now);
        // The window that had the keyboard may have closed while getting it. This is tried
        // once: there is no foreground window either while the session is locked.
        let is_unfocused = window::foreground().is_none_or(window::is_interface);
        self.unfocused = if is_unfocused { self.unfocused.saturating_add(1) } else { 0 };
        if self.unfocused == 2 && self.wm.focused_window().is_some() && !ui::has_panel() {
            log::info!("nobody had the focus");
            (self.refocus, self.dirty) = (true, true);
        }
        borders::restack();
    }

    fn check_foreground(&mut self, now: Instant) {
        let foreground = window::foreground().filter(|f| self.managed.contains_key(f));
        if let Some(id) = foreground.filter(|_| foreground != self.os_focus) {
            log::trace!("{id:?} has the foreground");
            self.on_foreground(id, now);
        }
    }

    /// A window that closes can still drag the focus away, just after it was given to
    /// another one: then nobody has it, or the desktop. The system also refuses to give it
    /// at times: it stays where it was, and nobody says so.
    fn check_focus(&mut self, now: Instant, delay: Duration) {
        let Some(want) = self.wm.focused_window().filter(|id| self.os_focus == Some(*id)) else {
            return;
        };
        // Without a panel, nothing of ours should have it: neither bars nor borders.
        let is_lost = window::foreground().is_none_or(|id| {
            window::is_desktop(id)
                || window::is_interface(id)
                || id != want && Some(id) == self.focus_before
        });
        if is_lost && !ui::has_panel() {
            log::debug!("{want:?} lost the focus");
            window::focus(want);
        }
        if delay < SWEEP / 4 {
            self.focus_due = Some((now + delay * 2, delay * 2));
        }
    }

    /// Compares a window with what it should be, and corrects one or the other.
    fn verify(&mut self, id: WindowId, now: Instant) {
        let gone = self.is_gone(id);
        let Some(m) = self.managed.get_mut(&id) else { return };
        m.check = None;
        if gone {
            return self.unmanage(id);
        }
        if window::is_minimized(id) {
            return self.on_minimized(id);
        }
        self.on_restored(id);
        let Some(m) = self.managed.get_mut(&id) else { return };

        let cloaked = window::is_cloaked(id);
        match m.hidden {
            Some(Hidden::Cloaked) if !cloaked => {
                if now.duration_since(m.changed) < CLOAK_DELAY {
                    m.check_at(m.changed + CLOAK_DELAY);
                } else {
                    log::info!("cloaking does not work on {id:?}");
                    m.uncloakable = true;
                    self.hide(id);
                }
                return;
            }
            Some(Hidden::Cloaked) => return,
            Some(Hidden::Offscreen(_)) => {
                let astray = window::outer_rect(id)
                    .is_some_and(|r| self.wm.monitor_bounds().any(|b| r.intersects(&b)));
                // Requests would pile up in an application that does not respond.
                if astray && !window::is_hung(id) {
                    self.hide(id);
                }
                return;
            }
            None if cloaked => {
                if now.duration_since(m.changed) < CLOAK_DELAY {
                    m.check_at(m.changed + CLOAK_DELAY);
                } else {
                    // Sent to another virtual desktop, or suspended.
                    self.unmanage(id);
                }
                return;
            }
            None => {}
        }

        if self.is_held(id) {
            return;
        }
        if self.grab.as_ref().is_some_and(Grab::is_resizing) {
            // Everything is moving: later.
            if let Some(m) = self.managed.get_mut(&id) {
                m.check_at(now + SETTLE);
            }
            return;
        }
        let Some(frame) = window::frame_rect(id) else { return };
        if self.animator.current(id, now).is_some() {
            return; // Checked again on arrival.
        }
        self.detect_fullscreen(id, frame);

        let own_place =
            matches!(self.wm.fullscreen(id), Some(Fullscreen::Maximized | Fullscreen::App));
        let floating = self.wm.is_floating(id);
        let Some(m) = self.managed.get_mut(&id) else { return };
        let Some(target) = m.target.filter(|_| !own_place) else { return };
        // Around the window as it is, unless it is about to move.
        let moving = frame != target && m.accepted != Some(frame) && !floating;
        let ring = Some(if moving { target } else { frame });
        if m.ring != ring {
            m.ring = ring;
            self.rings_due = true;
        }
        if frame == target {
            m.attempts = 0;
        } else if self.wm.is_floating(id) && self.wm.fullscreen(id).is_none() {
            // Floating windows are free to move by themselves.
            self.wm.float_moved(id, frame);
            m.target = Some(frame);
            self.dirty = true;
        } else if m.attempts < MAX_ATTEMPTS {
            // Typically a change of DPI, to which applications react by resizing.
            m.attempts += 1;
            m.margins = Margins::of(id);
            let _ = window::place(id, target, &m.margins);
            m.check_at(now + SETTLE * u32::from(m.attempts));
        } else if m.accepted != Some(frame) {
            log::debug!("{id:?} insists on {frame:?} instead of {target:?}");
            m.accepted = Some(frame);
            m.ring = Some(frame);
            self.rings_due = true;
        }
    }

    /// Notices windows that were maximized, or made fullscreen, without us.
    fn detect_fullscreen(&mut self, id: WindowId, frame: Rect) {
        let current = self.wm.fullscreen(id);
        let Some(m) = self.managed.get_mut(&id) else { return };
        // A lone tile without gaps can cover the monitor too.
        let covers = self.wm.monitor_bounds().any(|b| frame.contains_rect(&b))
            && (self.wm.is_floating(id) || m.target != Some(frame));
        let new = if window::is_maximized(id) {
            Some(Fullscreen::Maximized)
        } else if current == Some(Fullscreen::Managed) {
            current
        } else {
            covers.then_some(Fullscreen::App)
        };
        if new != current {
            log::debug!("{id:?} went from {current:?} to {new:?}");
            self.wm.set_self_fullscreen(id, new);
            if new.is_none() {
                m.target = None;
            }
            self.dirty = true;
        }
    }

    // ----- Managing windows -----

    /// Takes over the windows that were open before us.
    fn adopt_open_windows(&mut self) {
        let foreground = window::foreground();
        let mut open: Vec<(WindowId, Rect)> = window::all()
            .into_iter()
            .filter_map(|id| Some((id, window::outer_rect(id)?)))
            .collect();
        // Keep the order in which they appear on screen.
        open.sort_by_key(|(_, r)| (r.x, r.y));
        for (id, rect) in open {
            self.manage(id, Target::MonitorAt(rect.center()), true);
        }
        if let Some(id) = foreground.filter(|id| self.managed.contains_key(id)) {
            self.wm.focus(id);
            self.os_focus = Some(id);
        }
        self.dirty = true;
        log::info!("managing {} windows", self.managed.len());
    }

    /// Starts managing a window if it is a suitable one.
    fn manage(&mut self, id: WindowId, target: Target, focus: bool) -> bool {
        let class = window::classify(id);
        if class == Class::Never || self.refused.contains(&id) {
            return false;
        }
        let (exe, class_name, title) =
            (window::exe_name(id), window::class_name(id), window::title(id));
        let rule = self.config.rules_for(&exe, &class_name, &title);
        let floating = match (rule.mode, class) {
            (Some(RuleMode::Ignore), _) | (None, Class::Unlikely | Class::Never) => return false,
            (Some(RuleMode::Float), _) | (None, Class::Float) => true,
            (Some(RuleMode::Tile), _) | (None, Class::Tile) => false,
        };
        if !window::is_controllable(id) {
            log::warn!("{exe} runs as administrator: run Reka as administrator to manage it");
            self.refused.insert(id);
            return false;
        }
        let (Some(rect), Some(frame)) = (window::normal_rect(id), window::frame_rect(id)) else {
            return false;
        };

        let maximized = window::is_maximized(id);
        let margins = Margins::of(id);
        let original = Original {
            id,
            pid: window::pid(id),
            process_start: window::process_start(id),
            rect,
            maximized,
        };
        let expected = self.spawned.is_some_and(|when| when.elapsed() < SPAWN_GRACE);
        let focus = focus
            || expected
            || window::foreground() == Some(id)
            || self.wm.focused_window().is_none();
        if floating {
            self.raised_for = None; // In front of the tiles, even without the focus.
        }
        self.wm.add_window(NewWindow {
            id,
            rect: if maximized { rect } else { frame },
            min_size: window::min_size(id, &margins),
            floating,
            target: rule.workspace.map_or(target, Target::Workspace),
            share: rule.column_width,
            focus,
        });
        self.managed.insert(
            id,
            Managed {
                since: Instant::now(),
                program: window::program(id).into(),
                original,
                margins,
                // Floating windows stay where they opened.
                target: (floating && !maximized).then_some(frame),
                last: None,
                hidden: None,
                leaving: false,
                uncloakable: false,
                changed: Instant::now(),
                check: None,
                attempts: 0,
                accepted: None,
                asked: None,
                border: None,
                square: false,
                ring: None,
                marked_fullscreen: false,
            },
        );
        // Before anything else happens to the window.
        self.save_session();
        if maximized && !floating {
            window::unmaximize(id);
        } else if maximized {
            self.wm.set_self_fullscreen(id, Some(Fullscreen::Maximized));
        }
        log::info!(
            "managing {id:?} {exe} [{class_name}] floating={floating} focus={focus} {title:?}"
        );
        self.dirty = true;
        true
    }

    fn unmanage(&mut self, id: WindowId) {
        let Some(m) = self.managed.remove(&id) else { return };
        log::info!("released {id:?}");
        if self.os_focus == Some(id) {
            self.focus_lost = Some(Instant::now());
        }
        self.rings_due = true;
        self.animator.cancel(id);
        if self.is_held(id) {
            self.release(true);
            self.drag = None;
        }
        if window::pid(id) == m.original.pid {
            // Still exists: do not leave it somewhere it cannot be found.
            if m.hidden.is_some() {
                session::restore(&self.shell, &[m.original]);
            } else {
                let _ = window::set_border(id, window::DEFAULT_BORDER);
                let _ = window::set_square(id, false);
            }
        }
        self.wm.remove_window(id);
        self.save_session();
        self.dirty = true;
    }

    fn originals(&self) -> Vec<Original> {
        self.managed.values().map(|m| m.original).collect()
    }

    fn save_session(&self) {
        if let Err(e) = session::save(self.originals()) {
            log::error!("could not write the recovery file: {e}");
        }
    }

    // ----- Actions and requests -----

    /// Runs an action that does not come from the mouse, which goes where the focus does if
    /// the user likes it.
    fn act_with_mouse(&mut self, action: &Action) {
        let (screen, before) = (self.wm.focused_screen().0, self.focused_place());
        self.act(action);
        // Seen from the overview, windows are not there.
        let is_free = self.grab.is_none() && self.drag.is_none() && ui::choice().is_none();
        if !self.config.behavior.mouse_follows_focus || !is_free {
            return;
        }
        let (at, after) = (window::cursor(), self.focused_place());
        let is_elsewhere = after.0 != before.0 || self.wm.focused_screen().0 != screen;
        // When only the window moves, the mouse may have been left out of it on purpose.
        if (is_elsewhere || before.1.contains(at)) && !after.1.contains(at) {
            mouse::lead(after.1.attract(at), self.animator.duration + SETTLE);
        }
    }

    /// The window that has the focus, and where it is once it stops moving. Without any, this
    /// is its monitor.
    fn focused_place(&self) -> (Option<WindowId>, Rect) {
        let id = self.wm.focused_window();
        let place = id.and_then(|id| {
            let place = self.managed.get(&id)?.last?;
            if place.self_placed() {
                self.wm.bounds_for(id)
            } else {
                Some(place.rect)
            }
        });
        (id, place.unwrap_or_else(|| self.wm.focused_screen().0))
    }

    fn act(&mut self, action: &Action) {
        log::debug!("action: {action}");
        if let Some(choice) = ui::choice() {
            if ui::steer(action) {
                return;
            }
            // It is about what the user sees chosen.
            if let Some(id) = choice.window.filter(|_| action.needs_window()) {
                self.wm.focus(id);
            }
        }
        if let Action::FocusWindow(id) = action {
            if self.wm.is_minimized(*id) {
                self.restoring = Some(*id);
                window::restore(*id);
            }
        }
        if self.wm.run(action) {
            self.refocus = true;
        } else {
            match action {
                Action::CloseWindow => {
                    if let Some(id) = self.wm.focused_window() {
                        self.close(id);
                    }
                }
                Action::Spawn(command) => self.launch(Launch::command(command)),
                Action::OpenConfig => {
                    // Files of this kind may have no editor.
                    let path = self.config_path.display();
                    let editor = if has_program_for("toml") { "" } else { "notepad.exe " };
                    self.launch(Launch::command(&format!("{editor}\"{path}\"")));
                }
                Action::ReloadConfig => self.reload(),
                Action::ToggleBinds => keyboard::toggle_suspended(),
                Action::ToggleBar => {
                    self.bar_shown = !self.bar_shown;
                    self.on_displays_changed();
                }
                Action::ToggleTaskbar => {
                    self.hides_taskbar = !self.hides_taskbar;
                    ui::hide_taskbar(self.hides_taskbar);
                }
                Action::ShowBinds => self.toggle_panel(Overlay::Sheet),
                Action::ShowLauncher => {
                    let windows = self.wm.recent_windows();
                    self.toggle_panel(Overlay::Launcher(windows));
                }
                Action::ShowOverview => {
                    let (workspace, window) =
                        (self.wm.focused_workspace(), self.wm.focused_window());
                    let choice = Choice { workspace, window };
                    let stages = self.wm.stages();
                    self.toggle_panel(Overlay::Overview(stages, choice));
                }
                Action::ShowPlayer => self.toggle_panel(Overlay::Player),
                Action::ShowMixer => self.toggle_panel(Overlay::Mixer),
                Action::ShowCalendar => self.toggle_panel(Overlay::Calendar),
                Action::ShowPowerMenu => self.toggle_panel(Overlay::Power),
                Action::ShowThemes => {
                    self.look_at_wallpaper();
                    self.toggle_panel(Overlay::Themes);
                }
                Action::SetTheme(theme) => self.set_theme(*theme),
                Action::ToggleAwake => {
                    power::toggle_awake();
                    ui::wake();
                }
                Action::Power(what) => power::run(*what),
                Action::Quit => self.quit = true,
                other => log::error!("unhandled action: {other}"),
            }
        }
        // Right away, so that later events of the same batch see the new focus.
        self.sync();
    }

    /// Opens or closes a panel on the focused monitor.
    fn toggle_panel(&mut self, overlay: Overlay) {
        let (work, scale) = self.wm.focused_screen();
        ui::toggle(overlay, Spot { work, scale });
    }

    fn close(&self, id: WindowId) {
        if let Err(e) = window::close(id) {
            log::warn!("could not close {id:?}: {e}");
        }
    }

    fn launch(&mut self, launch: Launch) {
        self.spawned = Some(Instant::now());
        launch::start(launch);
    }

    fn answer(&mut self, request: Request) -> Response {
        match request {
            Request::Action(text) => match text.parse() {
                Ok(action) => {
                    self.act_with_mouse(&action);
                    Response::Ok(Value::Null)
                }
                Err(e) => Response::Error(e),
            },
            Request::Get(topic) => self.describe(topic),
        }
    }

    fn describe(&mut self, topic: Topic) -> Response {
        let snapshot = self.wm.snapshot();
        let value = match topic {
            Topic::Version => Ok(json!(env!("CARGO_PKG_VERSION"))),
            Topic::Monitors => serde_json::to_value(snapshot.monitors),
            Topic::Bar => Ok(ui::view()),
            Topic::Panel => Ok(ui::panel_view()),
            Topic::Theme => Ok(json!({
                "name": self.config.theme_name.to_string(),
                "colors": self.config.theme,
            })),
            Topic::Workspaces => serde_json::to_value(snapshot.workspaces),
            Topic::Windows => snapshot
                .windows
                .iter()
                .map(|w| {
                    let mut value = serde_json::to_value(w)?;
                    value["title"] = window::title(w.id).into();
                    value["class"] = window::class_name(w.id).into();
                    value["exe"] = window::exe_name(w.id).into();
                    Ok(value)
                })
                .collect(),
        };
        value.map_or_else(|e| Response::Error(e.to_string()), Response::Ok)
    }

    // ----- Status bar -----

    /// The windows of a workspace, for the bar.
    fn icons(&self, workspace: &WorkspaceState, snapshot: &Snapshot) -> Vec<bar::App> {
        if !self.config.bar.window_icons {
            return Vec::new();
        }
        let icon = |id: WindowId, minimized| {
            Some(bar::App {
                window: id,
                program: self.managed.get(&id)?.program.clone(),
                focused: workspace.focused_window == Some(id),
                minimized,
            })
        };
        // Those that are minimized have no place in the layout.
        let shown = workspace.windows.iter().filter_map(|id| icon(*id, false));
        let minimized =
            snapshot.windows.iter().filter(|w| w.workspace == workspace.id && w.minimized);
        shown.chain(minimized.filter_map(|w| icon(w.id, true))).collect()
    }

    fn publish_bar(&mut self) {
        ui::hide_taskbar(self.hides_taskbar);
        if !self.config.bar.enabled || !self.bar_shown {
            return ui::publish(&self.config, Vec::new());
        }
        // Games, videos and other windows that are not ours can be fullscreen too.
        let foreign = window::foreground()
            .filter(|id| !self.managed.contains_key(id))
            .filter(|id| !window::is_shell(*id) && !window::is_ours(*id))
            .and_then(window::outer_rect);
        let snapshot = self.wm.snapshot();
        let places = snapshot.monitors.iter().map(|m| {
            let mut screen =
                Screen { focused: m.focused, active: m.active_workspace, ..Screen::default() };
            // The last one that is there is above: the scratchpad has the lowest number.
            for workspace in snapshot.workspaces.iter().rev().filter(|w| w.monitor == m.id) {
                let windows = self.icons(workspace, &snapshot);
                if workspace.id == SCRATCHPAD {
                    screen.scratchpad = Some(Scratchpad { open: workspace.active, windows });
                } else {
                    let (number, name) = (workspace.id, self.config.workspace_name(workspace.id));
                    screen.workspaces.insert(0, Space { number, name, windows });
                }
                if workspace.active {
                    screen.title = workspace.focused_window.map(window::title).unwrap_or_default();
                }
            }
            let is_here = |n: u8| {
                snapshot.workspaces.iter().any(|w| w.id == n && w.active && w.monitor == m.id)
            };
            let covered = snapshot.windows.iter().any(|w| {
                w.visible
                    && is_here(w.workspace)
                    && matches!(w.fullscreen, Some(Fullscreen::Managed | Fullscreen::App))
            });
            ui::Place {
                monitor: m.id.clone(),
                bounds: m.bounds,
                scale: m.scale,
                covered: covered || foreign.is_some_and(|f| f.contains_rect(&m.bounds)),
                screen,
            }
        });
        ui::publish(&self.config, places.collect());
    }

    // ----- Applying the state -----

    /// Makes the screen match the state.
    fn sync(&mut self) {
        self.dirty = false;
        let now = Instant::now();
        let placements = self.wm.arrange();
        // Show before hiding, so that the desktop does not flash in between.
        for p in placements.iter().filter(|p| p.visibility == Visibility::Visible) {
            self.show(p, now);
        }
        for p in placements.iter().filter(|p| p.visibility != Visibility::Visible) {
            self.conceal(p, now);
        }
        self.sync_focus();
        if let Some((id, _)) = self.drag.filter(|_| self.grab.is_some()) {
            // The mouse can take a window to another workspace.
            if placements.iter().any(|p| p.id == id && p.visibility != Visibility::Visible) {
                window::raise(id);
            }
        }
        self.sync_borders();
        self.publish_rings();
        borders::restack();
        ui::update_stages(|| self.wm.stages());
    }

    fn other_monitors(&self, id: WindowId) -> Vec<Rect> {
        let own = self.wm.bounds_for(id);
        self.wm.monitor_bounds().filter(|b| Some(*b) != own).collect()
    }

    fn show(&mut self, p: &Placement, now: Instant) {
        if self.drag.is_some_and(|(id, _)| id == p.id) {
            return;
        }
        let others = self.other_monitors(p.id);
        let resizing = self.grab.as_ref().is_some_and(Grab::is_resizing);
        let workspaces_slide = self.workspaces_slide();
        let Some(m) = self.managed.get_mut(&p.id) else { return };
        let previous = m.last.replace(*p);
        m.leaving = false;

        let fullscreen = p.fullscreen == Some(Fullscreen::Managed);
        if m.marked_fullscreen != fullscreen {
            m.marked_fullscreen = fullscreen;
            self.shell.mark_fullscreen(p.id, fullscreen);
        }

        let hidden = m.hidden;
        if p.self_placed() {
            self.animator.cancel(p.id);
            (m.target, m.ring) = (None, None);
            if let Some(Hidden::Offscreen(rect)) = hidden {
                let _ = window::set_outer_rect(p.id, rect);
            }
        } else if hidden.is_some() || m.target != Some(p.rect) {
            if resizing && hidden.is_none() {
                if m.is_behind(p.id, now) {
                    // At the next frame, maybe.
                    self.dirty = true;
                    return;
                }
                m.ask(p.id, now);
            }
            if window::is_maximized(p.id) {
                window::unmaximize(p.id);
            }
            // Tiles slide from wherever they are, including from out of view.
            let current = self.animator.current(p.id, now);
            let from = match (hidden, previous, m.target) {
                _ if fullscreen || resizing => None,
                // With the rest of its workspace.
                (Some(_), Some(old), _) if old.visibility == Visibility::Inactive => {
                    old.away.filter(|_| workspaces_slide).map(|dy| p.rect.offset(0, dy))
                }
                _ if p.floating => current,
                (Some(_), Some(old), _) if old.visibility == Visibility::Scrolled => Some(old.rect),
                (None, _, Some(target)) => Some(current.unwrap_or(target)),
                _ => None,
            };
            let from = from.filter(|from| path_is_clear(from, &p.rect, &others));
            let start = match from {
                Some(from) if self.animator.start(p.id, from, p.rect, now) => {
                    Rect { x: from.x, y: from.y, ..p.rect }
                }
                _ => {
                    self.animator.cancel(p.id);
                    p.rect
                }
            };
            if let Err(e) = window::place(p.id, start, &m.margins) {
                log::debug!("could not place {:?}: {e}", p.id);
            }
            (m.target, m.ring) = (Some(p.rect), Some(start));
            m.attempts = 0;
            m.accepted = None;
            m.check = Some(now + self.animator.duration + SETTLE);
        }

        if !p.self_placed() && m.ring.is_none() {
            m.ring = m.target;
        }

        if hidden.is_some() {
            m.hidden = None;
            m.changed = now;
            if hidden == Some(Hidden::Cloaked) {
                self.uncloak(p.id);
            }
        }
    }

    fn uncloak(&mut self, id: WindowId) {
        if self.shell.set_cloaked(id, false).is_err() {
            // Explorer may have restarted, which breaks the connection.
            self.shell.reconnect();
            if let Err(e) = self.shell.set_cloaked(id, false) {
                log::error!("could not show {id:?}: {e}");
            }
        }
    }

    fn conceal(&mut self, p: &Placement, now: Instant) {
        if self.drag.is_some_and(|(id, _)| id == p.id) {
            return;
        }
        let others = self.other_monitors(p.id);
        let resizing = self.grab.as_ref().is_some_and(Grab::is_resizing);
        let workspaces_slide = self.workspaces_slide();
        let Some(m) = self.managed.get_mut(&p.id) else { return };
        m.last = Some(*p);
        if m.hidden.is_some() {
            return;
        }
        // Slides out of view before being hidden.
        let goal = match p.visibility {
            _ if p.self_placed() || resizing => None,
            Visibility::Scrolled => Some(p.rect),
            // Already on its way.
            _ if m.leaving => return,
            // With the rest of its workspace, from where it is.
            _ => {
                let away = p.away.filter(|_| workspaces_slide);
                away.and_then(|dy| Some(m.target?.offset(0, dy)))
            }
        };
        if m.leaving && m.target == goal {
            return;
        }
        let from = self.animator.current(p.id, now).or(m.target);
        if let (Some(from), Some(goal)) = (from, goal) {
            if path_is_clear(&from, &goal, &others) && self.animator.start(p.id, from, goal, now) {
                let start = Rect { x: from.x, y: from.y, ..goal };
                let _ = window::place(p.id, start, &m.margins);
                (m.target, m.ring) = (Some(goal), Some(start));
                m.leaving = true;
                return;
            }
        }
        self.hide(p.id);
    }

    /// Whether windows slide with their workspace. Not behind the overview, which has its
    /// own way to go there.
    fn workspaces_slide(&self) -> bool {
        self.config.animations.workspaces && !ui::is_staged()
    }

    fn hide(&mut self, id: WindowId) {
        self.animator.cancel(id);
        let left = self.wm.bounds_for(id).map_or(0, |b| b.x);
        let bottom = self.wm.monitor_bounds().map(|b| b.bottom()).max().unwrap_or(0);
        let Some(m) = self.managed.get_mut(&id) else { return };
        // Where it was before leaving.
        let home = std::mem::take(&mut m.leaving).then_some(m.last).flatten();
        (m.target, m.ring) = (None, None);
        m.changed = Instant::now();

        let may_cloak = self.config.behavior.hide_method == HideMethod::Auto
            && !m.uncloakable
            && self.shell.can_cloak();
        if may_cloak && self.shell.set_cloaked(id, true).is_ok() {
            m.hidden = Some(Hidden::Cloaked);
            m.check_at(m.changed + CLOAK_DELAY);
            return;
        }
        let from = match (m.hidden, home) {
            (Some(Hidden::Offscreen(rect)), _) => rect,
            (_, Some(home)) => m.margins.outer(home.rect),
            _ => window::outer_rect(id).unwrap_or(m.original.rect),
        };
        m.hidden = Some(Hidden::Offscreen(from));
        m.check = None;
        // Under its own monitor, so that its DPI does not change.
        if let Err(e) = window::move_outer_to(id, Point { x: left, y: bottom + 100 }) {
            log::debug!("could not hide {id:?}: {e}");
        }
    }

    fn sync_focus(&mut self) {
        if ui::choice().is_some() {
            // The overview has the keyboard, and shows where it will go.
            return;
        }
        let want = self.wm.focused_window();
        let astray = std::mem::take(&mut self.refocus) && window::foreground() != want;
        if want != self.os_focus || astray {
            self.focus_before = window::foreground().or(self.os_focus);
            let now = Instant::now();
            let is_new = |id: WindowId| self.managed.get(&id).is_some_and(|m| m.is_new(now));
            let done = match want {
                // The system is about to do it by itself, and does not like to be disturbed.
                Some(id) if is_new(id) => true,
                Some(id) => window::focus(id),
                None => window::focus_desktop(),
            };
            if !done {
                log::debug!("the system refused to focus {want:?}");
            }
            self.os_focus = want;
            self.focus_due = want.map(|_| (now + FOCUS_DELAY, FOCUS_DELAY));
        }

        if want != self.raised_for {
            self.raised_for = want;
            self.check_stack(Instant::now(), STACK_DELAY);
        }
    }

    /// Brings to the front what must be there. Applications do that when they want, and so
    /// does the one of the focused window: this is checked several times.
    fn check_stack(&mut self, now: Instant, delay: Duration) {
        // The window that the mouse holds stays in front.
        if self.drag.is_none() {
            let can_move = |id: &WindowId| {
                self.is_shown(*id) && !self.wm.is_minimized(*id) && !window::is_topmost(*id)
            };
            let displayed: Vec<WindowId> = window::all().into_iter().filter(can_move).collect();
            let low = self.wm.to_raise(&displayed);
            if !low.is_empty() {
                low.into_iter().for_each(window::raise);
                borders::restack();
            }
        }
        self.stack_due = (delay < SWEEP / 4).then(|| (now + delay, delay * 2));
    }

    fn sync_borders(&mut self) {
        if !self.borders_supported {
            return;
        }
        let focused = self.wm.focused_window();
        let border = &self.config.border;
        for (id, m) in &mut self.managed {
            let is_bare = m.last.is_some_and(|p| p.bare);
            let square = is_bare || border.enabled && border.radius == Some(0);
            if m.square != square {
                m.square = square;
                let _ = window::set_square(*id, square);
            }
            let color = match (border.enabled, border.width, focused == Some(*id)) {
                (false, ..) => window::DEFAULT_BORDER,
                (true, 0, true) => colorref(border.colors.active.from),
                (true, 0, false) => colorref(border.colors.inactive.from),
                // We draw it ourselves.
                (true, ..) => window::NO_BORDER,
            };
            if m.border.unwrap_or(window::DEFAULT_BORDER) == color {
                continue;
            }
            m.border = Some(color);
            if let Err(e) = window::set_border(*id, color) {
                if e.code() == E_INVALIDARG {
                    log::info!("this version of Windows does not draw colored borders itself");
                    self.borders_supported = false;
                    return;
                }
            }
        }
    }

    /// Tells which windows have a border, and where they are.
    fn publish_rings(&mut self) {
        self.rings_due = false;
        let options = &self.config.border;
        let focused = self.wm.focused_window();
        let border = |(id, m): (&WindowId, &Managed)| {
            let frame = m.ring.filter(|_| m.hidden.is_none() && !self.wm.is_minimized(*id))?;
            if self.wm.fullscreen(*id).is_some() || m.last.is_some_and(|p| p.bare) {
                return None;
            }
            let scale = self.wm.scale_for(*id)?;
            let pixels = |length: u16| (f64::from(length) * scale).round() as i32;
            let width = pixels(options.drawn_width());
            let radius = pixels(options.radius.unwrap_or_else(window::corner_radius));
            let colors = &options.colors;
            (width > 0).then_some(Border {
                window: *id,
                ring: Ring { frame, width, radius },
                paint: if focused == Some(*id) { colors.active } else { colors.inactive },
                angle: options.angle,
            })
        };
        let mut borders: Vec<Border> = self.managed.iter().filter_map(border).collect();
        borders.sort_by_key(|b| b.window);
        borders::show(borders);
    }

    /// Moves everything to where it must be now.
    fn animate(&mut self) {
        for frame in self.animator.tick(Instant::now()) {
            let Some(m) = self.managed.get_mut(&frame.id) else { continue };
            m.ring = Some(frame.rect);
            if frame.done && m.leaving {
                self.hide(frame.id);
            } else if frame.done {
                let _ = window::place(frame.id, frame.rect, &m.margins);
            } else {
                let _ = window::slide(frame.id, frame.rect, &m.margins);
            }
        }
        self.publish_rings();
    }
}

/// Connected monitors, without the room taken by the bar.
fn usable_monitors(bar: &BarOptions, shown: bool) -> Vec<MonitorInfo> {
    let mut monitors = monitors::list();
    if bar.enabled && shown {
        monitors.iter_mut().for_each(|m| bar.reserve(m));
    }
    monitors
}

fn colorref(c: Rgba) -> u32 {
    let Rgba { color: Color { r, g, b }, alpha } = c;
    if alpha == 0 {
        window::NO_BORDER
    } else {
        u32::from_le_bytes([r, g, b, 0])
    }
}

/// Whether the user chose what opens files with this extension.
fn has_program_for(extension: &str) -> bool {
    let extension = HSTRING::from(format!(".{extension}"));
    let mut length = 0;
    // SAFETY: the strings are null-terminated. Without a buffer, only the length is
    // written, and the call succeeds with S_FALSE if there is a program.
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_EXECUTABLE,
            &extension,
            None,
            None,
            &mut length,
        )
    };
    result.is_ok() && length > 0
}

/// Shows an error without blocking the caller. Skipped if one is already on screen.
pub fn report(message: String) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    log::error!("{message}");
    if OPEN.swap(true, Ordering::Relaxed) {
        return;
    }
    let show = move || {
        show_error(&message);
        OPEN.store(false, Ordering::Relaxed);
    };
    if std::thread::Builder::new().name("error".into()).spawn(show).is_err() {
        OPEN.store(false, Ordering::Relaxed);
    }
}

/// Shows an error and waits for it to be dismissed.
pub fn show_error(message: &str) {
    let style = MB_OK | MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND;
    // SAFETY: both strings are null-terminated and outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(message), &HSTRING::from("Reka"), style) };
}
