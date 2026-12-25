//! Window manager state: monitors, workspaces, windows and focus.
//!
//! [`Wm`] is a pure state machine. The platform layer reports what happened and
//! runs user actions, then asks [`Wm::arrange`] where every window belongs and
//! [`Wm::focused_window`] which one should have the keyboard.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::action::{Action, MAX_WORKSPACE};
use crate::config::LayoutOptions;
use crate::geometry::{gap_sq, neighbor, Candidate, Direction, Point, Rect, Size};
use crate::layout::{LayoutCtx, LayoutKind, Place, Tiling};
use crate::overview::{Actor, Scene, Stage};

/// The workspace that appears over the others on demand, and goes away when something else
/// gets the focus. It is never the one that a monitor shows.
pub const SCRATCHPAD: u8 = 0;

/// Opaque window handle (an `HWND` on Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(pub i64);

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    /// Stable identifier, used to give workspaces back to a monitor that returns.
    pub id: String,
    pub bounds: Rect,
    /// Bounds minus the taskbar and other docked bars.
    pub work: Rect,
    /// DPI scale: 1.0 is 96 DPI.
    pub scale: f64,
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fullscreen {
    /// Requested through Reka: we make the window cover its monitor.
    Managed,
    /// Maximized through its title bar or by itself.
    Maximized,
    /// Made fullscreen by the application, such as a game or a video.
    App,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    /// On an active workspace, but scrolled out of view.
    Scrolled,
    /// On a workspace that is not shown.
    Inactive,
}

/// Where a window belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub id: WindowId,
    /// Visible frame, excluding the invisible resize borders.
    pub rect: Rect,
    pub visibility: Visibility,
    pub floating: bool,
    /// In the scratchpad, above everything else.
    pub scratchpad: bool,
    pub fullscreen: Option<Fullscreen>,
    /// Has all the room for itself, and neither gaps nor border.
    pub bare: bool,
    /// Workspaces are one above the other: how much lower it is, seen from the one that its
    /// monitor shows. `None` if it cannot slide there.
    pub away: Option<i32>,
}

impl Placement {
    /// Whether the application currently controls its own position.
    pub fn self_placed(&self) -> bool {
        matches!(self.fullscreen, Some(Fullscreen::Maximized | Fullscreen::App))
    }
}

/// Which workspace a new window goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Focused,
    Workspace(u8),
    /// The active workspace of the monitor under this point.
    MonitorAt(Point),
}

#[derive(Clone, Copy, Debug)]
pub struct NewWindow {
    pub id: WindowId,
    pub rect: Rect,
    pub min_size: Size,
    pub floating: bool,
    pub target: Target,
    /// Column width in scrolling layouts, or the configured default.
    pub share: Option<f64>,
    pub focus: bool,
}

#[derive(Clone, Debug)]
struct Window {
    workspace: u8,
    floating: bool,
    minimized: bool,
    /// Position when floating.
    float_rect: Rect,
    min_size: Size,
    share: f64,
    /// Where it was when it stopped being a tile.
    place: Option<Place>,
    fullscreen: Option<Fullscreen>,
    /// Value of [`Wm::clock`] when last focused.
    last_focus: u64,
}

#[derive(Clone, Debug)]
struct Workspace {
    /// Monitor showing it. Always a connected one.
    monitor: String,
    /// Monitor it returns to after having been moved because of a disconnection.
    home: String,
    tiling: Tiling,
    floating: Vec<WindowId>,
    /// `Some` exactly when the workspace has a window that is not minimized.
    focus: Option<WindowId>,
}

#[derive(Clone, Debug)]
struct Monitor {
    info: MonitorInfo,
    active: u8,
}

#[derive(Clone, Debug)]
pub struct Wm {
    options: LayoutOptions,
    /// Never empty.
    monitors: Vec<Monitor>,
    /// Holds the active workspace of each monitor, plus every one with windows.
    workspaces: BTreeMap<u8, Workspace>,
    windows: BTreeMap<WindowId, Window>,
    focused_monitor: usize,
    /// The scratchpad is over the workspace of the focused monitor, with the focus. Only
    /// when there is something in it.
    scratchpad_open: bool,
    previous_workspace: Option<u8>,
    clock: u64,
}

impl Wm {
    /// Fails when no monitor is usable.
    pub fn new(options: LayoutOptions, monitors: Vec<MonitorInfo>) -> Option<Self> {
        let mut wm = Self {
            options,
            monitors: Vec::new(),
            workspaces: BTreeMap::new(),
            windows: BTreeMap::new(),
            focused_monitor: 0,
            scratchpad_open: false,
            previous_workspace: None,
            clock: 0,
        };
        wm.set_monitors(monitors).then_some(wm)
    }

    pub fn set_options(&mut self, options: LayoutOptions) {
        self.options = options;
        let infos: Vec<_> = self.monitors.iter().map(|m| m.info.clone()).collect();
        self.create_persistent_workspaces(&infos);
        self.prune_workspaces();
    }

    // ----- Queries -----

    pub fn contains(&self, id: WindowId) -> bool {
        self.windows.contains_key(&id)
    }

    pub fn window_ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    /// Including the scratchpad.
    pub fn focused_workspace(&self) -> u8 {
        if self.scratchpad_open {
            SCRATCHPAD
        } else {
            self.shown_workspace()
        }
    }

    /// The one of the focused monitor, maybe with the scratchpad over it.
    fn shown_workspace(&self) -> u8 {
        self.monitors[self.focused_monitor].active
    }

    pub fn is_scratchpad_open(&self) -> bool {
        self.scratchpad_open
    }

    /// Whether the scratchpad is open over this window.
    pub fn is_under_scratchpad(&self, id: WindowId) -> bool {
        self.scratchpad_open && self.windows.get(&id).is_some_and(|w| w.workspace != SCRATCHPAD)
    }

    /// The window that should have the keyboard; `None` on an empty workspace.
    pub fn focused_window(&self) -> Option<WindowId> {
        self.workspaces.get(&self.focused_workspace())?.focus
    }

    /// Every window with its workspace, the last ones that had the focus first.
    pub fn recent_windows(&self) -> Vec<(WindowId, u8)> {
        let mut windows: Vec<_> = self.windows.iter().collect();
        windows.sort_by_key(|(id, w)| (std::cmp::Reverse(w.last_focus), **id));
        windows.into_iter().map(|(id, w)| (*id, w.workspace)).collect()
    }

    pub fn is_floating(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| w.floating)
    }

    pub fn is_minimized(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| w.minimized)
    }

    pub fn fullscreen(&self, id: WindowId) -> Option<Fullscreen> {
        self.windows.get(&id)?.fullscreen
    }

    /// Whether the window is on a workspace that is currently shown.
    pub fn on_active_workspace(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| self.is_shown(w.workspace))
    }

    fn is_shown(&self, n: u8) -> bool {
        n == SCRATCHPAD && self.scratchpad_open || self.monitors.iter().any(|m| m.active == n)
    }

    pub fn monitor_bounds(&self) -> impl Iterator<Item = Rect> + '_ {
        self.monitors.iter().map(|m| m.info.bounds)
    }

    /// Work area and scale of the focused monitor.
    pub fn focused_screen(&self) -> (Rect, f64) {
        let info = &self.monitors[self.focused_monitor].info;
        (info.work, info.scale)
    }

    /// Bounds of the monitor holding the window's workspace.
    pub fn bounds_for(&self, id: WindowId) -> Option<Rect> {
        let ws = self.workspaces.get(&self.windows.get(&id)?.workspace)?;
        self.monitor(&ws.monitor).map(|m| m.info.bounds)
    }

    /// The largest place that a floating window should take: what tiles share on that monitor.
    pub fn room_for(&self, id: WindowId) -> Option<Rect> {
        let ws = self.workspaces.get(&self.windows.get(&id)?.workspace)?;
        let info = &self.monitor(&ws.monitor)?.info;
        let gap = f64::from(self.options.gaps_outer) * info.scale;
        Some(info.work.inset(gap.round() as i32))
    }

    /// Whether the window is on this monitor.
    pub fn is_on(&self, id: WindowId, monitor: &str) -> bool {
        let workspace = self.windows.get(&id).and_then(|w| self.workspaces.get(&w.workspace));
        workspace.is_some_and(|ws| ws.monitor == monitor)
    }

    /// Scale of that monitor.
    pub fn scale_for(&self, id: WindowId) -> Option<f64> {
        let ws = self.workspaces.get(&self.windows.get(&id)?.workspace)?;
        self.monitor(&ws.monitor).map(|m| m.info.scale)
    }

    // ----- Monitors -----

    /// Updates the monitors, moving workspaces off the ones that disappeared and
    /// back to the ones that returned. An empty list, which Windows can report
    /// while screens sleep, is ignored; returns whether the list was usable.
    pub fn set_monitors(&mut self, mut infos: Vec<MonitorInfo>) -> bool {
        infos.retain(|m| {
            m.bounds.w > 0 && m.bounds.h > 0 && m.work.w > 0 && m.work.h > 0 && m.scale > 0.0
        });
        // Primary first, then in reading order, so that numbering is predictable.
        infos.sort_by_key(|m| (!m.primary, m.bounds.x, m.bounds.y));
        let mut seen = Vec::new();
        infos.retain(|m| {
            !seen.contains(&m.id) && {
                seen.push(m.id.clone());
                true
            }
        });
        if infos.is_empty() {
            return false;
        }

        self.create_persistent_workspaces(&infos);
        let old = std::mem::take(&mut self.monitors);
        // They go back to the monitor that was chosen for them, but only when these change.
        let same =
            old.len() == infos.len() && old.iter().zip(&infos).all(|(m, i)| m.info.id == i.id);
        if !same {
            for (n, ws) in &mut self.workspaces {
                let chosen = self.options.monitor_of(*n).and_then(|index| infos.get(index));
                if let Some(info) = chosen {
                    ws.home.clone_from(&info.id);
                }
            }
        }
        let old_focus = old.get(self.focused_monitor).map(|m| m.info.id.clone());
        let present = |id: &str| infos.iter().any(|m| m.id == id);
        let fallback = infos[0].id.clone();

        for (n, ws) in &mut self.workspaces {
            let before = old.iter().find(|m| m.info.id == ws.monitor).map(|m| &m.info);
            if present(&ws.home) {
                ws.monitor.clone_from(&ws.home);
            } else if !present(&ws.monitor) {
                ws.monitor.clone_from(&fallback);
            }
            let after = infos.iter().find(|m| m.id == ws.monitor);
            if let (Some(before), Some(after)) = (before, after) {
                if before.work != after.work {
                    for w in self.windows.values_mut().filter(|w| w.workspace == *n) {
                        w.float_rect = carry_over(w.float_rect, &before.work, &after.work);
                    }
                }
            }
        }

        for info in infos {
            let on_it =
                |wm: &Self, n: &u8| wm.workspaces.get(n).is_some_and(|w| w.monitor == info.id);
            let kept = old
                .iter()
                .find(|m| m.info.id == info.id)
                .map(|m| m.active)
                .filter(|n| on_it(self, n));
            let active = kept
                .or_else(|| self.most_recent_workspace_on(&info.id))
                .unwrap_or_else(|| self.first_workspace(self.monitors.len(), &info.id));
            self.monitors.push(Monitor { info, active });
        }
        self.focused_monitor = old_focus
            .and_then(|id| self.monitors.iter().position(|m| m.info.id == id))
            .unwrap_or(0);
        let focused = &self.monitors[self.focused_monitor].info.id;
        self.scratchpad_open &=
            self.workspaces.get(&SCRATCHPAD).is_some_and(|ws| ws.monitor == *focused);
        self.prune_workspaces();
        true
    }

    fn monitor(&self, id: &str) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.info.id == id)
    }

    /// Index of the monitor containing the point, or the closest one.
    fn monitor_at(&self, p: Point) -> usize {
        (0..self.monitors.len())
            .min_by_key(|&i| self.monitors[i].info.bounds.distance_sq(p))
            .unwrap_or(0)
    }

    fn monitor_towards(&self, dir: Direction, diagonal: bool) -> Option<usize> {
        let from = self.monitors[self.focused_monitor].info.bounds;
        let candidates = self.monitors.iter().enumerate().map(|(item, m)| Candidate {
            item,
            rect: m.info.bounds,
            recency: 0,
        });
        neighbor(from, candidates, dir, diagonal)
    }

    // ----- Workspaces -----

    fn has_windows(&self, n: u8) -> bool {
        self.windows.values().any(|w| w.workspace == n)
    }

    /// Drops the workspaces that are neither shown nor used.
    fn prune_workspaces(&mut self) {
        let dead: Vec<u8> = self
            .workspaces
            .keys()
            .copied()
            .filter(|n| !self.has_windows(*n) && !self.is_shown(*n) && !self.is_persistent(*n))
            .collect();
        for n in dead {
            self.workspaces.remove(&n);
        }
    }

    fn is_persistent(&self, n: u8) -> bool {
        self.options.workspaces.get(&n).is_some_and(|ws| ws.persistent)
    }

    fn create_persistent_workspaces(&mut self, monitors: &[MonitorInfo]) {
        let wanted: Vec<u8> = (1..=MAX_WORKSPACE)
            .filter(|n| self.is_persistent(*n) && !self.workspaces.contains_key(n))
            .collect();
        for n in wanted {
            let chosen = self.options.monitor_of(n).and_then(|index| monitors.get(index));
            if let Some(info) = chosen.or(monitors.first()) {
                self.create_workspace(n, &info.id);
            }
        }
    }

    fn most_recent_workspace_on(&self, monitor: &str) -> Option<u8> {
        let last_use = |n: u8| {
            let used = self.windows.values().filter(|w| w.workspace == n);
            used.map(|w| w.last_focus).max()
        };
        self.workspaces
            .iter()
            .filter(|(n, ws)| **n != SCRATCHPAD && ws.monitor == monitor && !self.is_shown(**n))
            .filter_map(|(n, _)| Some((last_use(*n)?, *n)))
            .max()
            .map(|(_, n)| n)
    }

    fn create_workspace(&mut self, n: u8, monitor: &str) {
        // A window alone takes all of the scratchpad.
        let chosen = self.options.workspaces.get(&n).and_then(|ws| ws.layout);
        let default = if n == SCRATCHPAD { LayoutKind::Dwindle } else { self.options.default };
        let layout = chosen.unwrap_or(default);
        self.workspaces.insert(
            n,
            Workspace {
                monitor: monitor.to_owned(),
                home: monitor.to_owned(),
                tiling: Tiling::new(layout),
                floating: Vec::new(),
                focus: None,
            },
        );
    }

    /// What a monitor shows when none of its workspaces was ever used: the first one meant
    /// for it, or the first one meant for no other.
    fn first_workspace(&mut self, index: usize, monitor: &str) -> u8 {
        let is_free = |n: &u8| match self.workspaces.get(n) {
            Some(ws) => ws.monitor == monitor && !self.is_shown(*n) && !self.has_windows(*n),
            None => true,
        };
        let first = |wanted: &dyn Fn(Option<usize>) -> bool| {
            let is_wanted = |n: &u8| wanted(self.options.monitor_of(*n)) && is_free(n);
            (1..=MAX_WORKSPACE).find(is_wanted)
        };
        let n = first(&|chosen| chosen == Some(index))
            .or_else(|| first(&|chosen| chosen.is_none()))
            // With so many monitors that there is no other choice.
            .unwrap_or_else(|| (1..u8::MAX).find(is_free).unwrap_or(u8::MAX));
        if !self.workspaces.contains_key(&n) {
            self.create_workspace(n, monitor);
        }
        n
    }

    /// The first number after this one that is not used, nor meant for another monitor.
    fn free_workspace(&self, after: u8, index: usize) -> Option<u8> {
        (after + 1..=MAX_WORKSPACE).find(|n| {
            !self.workspaces.contains_key(n)
                && self.options.monitor_of(*n).is_none_or(|chosen| chosen == index)
        })
    }

    /// Creates the workspace if it does not exist: on the monitor chosen for it, or on the
    /// focused one.
    fn ensure_workspace(&mut self, n: u8) {
        if !self.workspaces.contains_key(&n) {
            let chosen = self.options.monitor_of(n).and_then(|index| self.monitors.get(index));
            let monitor = chosen.unwrap_or(&self.monitors[self.focused_monitor]);
            let monitor = monitor.info.id.clone();
            self.create_workspace(n, &monitor);
        }
    }

    /// Shows the scratchpad over the focused monitor, unless there is nothing in it.
    fn open_scratchpad(&mut self) {
        let info = self.monitors[self.focused_monitor].info.clone();
        let Some(ws) = self.workspaces.get_mut(&SCRATCHPAD) else { return };
        let Some(focus) = ws.focus else { return };
        let from = std::mem::replace(&mut ws.monitor, info.id.clone());
        ws.home.clone_from(&info.id);
        if let Some(from) = self.monitor(&from).map(|m| m.info.work) {
            for w in self.windows.values_mut().filter(|w| w.workspace == SCRATCHPAD) {
                w.float_rect = carry_over(w.float_rect, &from, &info.work);
            }
        }
        self.scratchpad_open = true;
        self.touch(focus);
    }

    fn close_scratchpad(&mut self) {
        self.scratchpad_open = false;
        if let Some(id) = self.focused_window() {
            self.touch(id);
        }
    }

    /// Shows a workspace on its monitor and moves the focus there.
    fn focus_workspace(&mut self, n: u8) {
        if n == SCRATCHPAD {
            return self.open_scratchpad();
        }
        self.scratchpad_open = false;
        self.ensure_workspace(n);
        let Some(ws) = self.workspaces.get(&n) else { return };
        let focus = ws.focus;
        let Some(index) = self.monitors.iter().position(|m| m.info.id == ws.monitor) else {
            return;
        };
        let current = self.shown_workspace();
        if current != n {
            self.previous_workspace = Some(current);
        }
        self.monitors[index].active = n;
        self.focused_monitor = index;
        if let Some(id) = focus {
            self.touch(id);
        }
        self.prune_workspaces();
    }

    fn focus_monitor(&mut self, index: usize) {
        self.focus_workspace(self.monitors[index].active);
    }

    fn step_workspace(&mut self, forward: bool) {
        let current = self.shown_workspace();
        let monitor = self.monitors[self.focused_monitor].info.id.clone();
        let mut here = self
            .workspaces
            .iter()
            .filter(|(n, ws)| **n != SCRATCHPAD && ws.monitor == monitor)
            .map(|(n, _)| *n);
        let next = if forward {
            here.find(|n| *n > current).or_else(|| {
                // Past the last one, open a new workspace, unless this one is empty.
                let next = || self.free_workspace(current, self.focused_monitor);
                self.has_windows(current).then(next).flatten()
            })
        } else {
            here.take_while(|n| *n < current).last()
        };
        match next {
            Some(n) => self.focus_workspace(n),
            None => self.leave_scratchpad(),
        }
    }

    fn move_workspace_to_monitor(&mut self, dir: Direction) {
        let Some(target) = self.monitor_towards(dir, true) else { return };
        self.scratchpad_open = false;
        let (from, n) = (self.focused_monitor, self.focused_workspace());
        let from_info = self.monitors[from].info.clone();
        let to_info = self.monitors[target].info.clone();

        if let Some(ws) = self.workspaces.get_mut(&n) {
            ws.monitor.clone_from(&to_info.id);
            ws.home.clone_from(&to_info.id);
        }
        for w in self.windows.values_mut().filter(|w| w.workspace == n) {
            w.float_rect = carry_over(w.float_rect, &from_info.work, &to_info.work);
        }
        self.monitors[target].active = n;
        self.monitors[from].active = self
            .most_recent_workspace_on(&from_info.id)
            .unwrap_or_else(|| self.first_workspace(from, &from_info.id));
        self.focused_monitor = target;
        self.prune_workspaces();
    }

    // ----- Windows -----

    /// Starts managing a window. Ignored if it is already managed.
    pub fn add_window(&mut self, new: NewWindow) {
        if self.contains(new.id) {
            return;
        }
        let n = match new.target {
            Target::Focused => self.focused_workspace(),
            Target::Workspace(n) => n.min(MAX_WORKSPACE),
            Target::MonitorAt(p) => self.monitors[self.monitor_at(p)].active,
        };
        self.ensure_workspace(n);
        self.windows.insert(
            new.id,
            Window {
                workspace: n,
                floating: new.floating,
                minimized: false,
                float_rect: new.rect,
                min_size: new.min_size,
                share: new.share.unwrap_or(self.options.default_column_width),
                place: None,
                fullscreen: None,
                last_focus: 0,
            },
        );
        self.attach(new.id, new.focus);
        if new.focus {
            self.focus(new.id);
        } else {
            self.prune_workspaces();
        }
    }

    /// Stops managing a window.
    pub fn remove_window(&mut self, id: WindowId) {
        self.detach(id);
        self.windows.remove(&id);
        self.prune_workspaces();
    }

    pub fn minimize(&mut self, id: WindowId) {
        if self.contains(id) && !self.is_minimized(id) {
            let place = self.place_of(id);
            self.detach(id);
            if let Some(w) = self.windows.get_mut(&id) {
                w.place = place;
                w.minimized = true;
                w.fullscreen = None;
            }
        }
    }

    /// Puts a minimized window back on its workspace.
    pub fn unminimize(&mut self, id: WindowId) {
        if self.is_minimized(id) {
            if let Some(w) = self.windows.get_mut(&id) {
                w.minimized = false;
            }
            self.put_back(id);
        }
    }

    fn place_of(&self, id: WindowId) -> Option<Place> {
        self.workspaces.get(&self.windows.get(&id)?.workspace)?.tiling.place_of(id)
    }

    /// Puts a window in the lists of its workspace, where it was if that means something.
    fn put_back(&mut self, id: WindowId) {
        let Some(w) = self.windows.get_mut(&id) else { return };
        let (n, share, floating) = (w.workspace, w.share, w.floating);
        // Floating windows keep it until they are tiles again.
        let place = if floating { None } else { w.place.take() };
        let tiling = self.workspaces.get_mut(&n).map(|ws| &mut ws.tiling);
        if place.zip(tiling).is_some_and(|(place, tiling)| tiling.put_back(id, &place, share)) {
            self.set_workspace_focus(n, id);
        } else {
            self.attach(id, true);
        }
    }

    /// The window got the focus: shows its workspace if needed.
    pub fn focus(&mut self, id: WindowId) {
        let Some(n) = self.windows.get(&id).filter(|w| !w.minimized).map(|w| w.workspace) else {
            return;
        };
        self.set_workspace_focus(n, id);
        self.touch(id);
        self.focus_workspace(n);
    }

    /// Every focus change inside a workspace goes through here. Fullscreen and
    /// maximized siblings return to their place, so that they never cover the
    /// focused window, but applications that went fullscreen by themselves are left
    /// alone.
    fn set_workspace_focus(&mut self, n: u8, id: WindowId) {
        for (other, w) in &mut self.windows {
            if w.workspace == n && *other != id && w.fullscreen != Some(Fullscreen::App) {
                w.fullscreen = None;
            }
        }
        if let Some(ws) = self.workspaces.get_mut(&n) {
            ws.focus = Some(id);
            ws.tiling.focus(id);
        }
    }

    fn touch(&mut self, id: WindowId) {
        self.clock += 1;
        if let Some(w) = self.windows.get_mut(&id) {
            w.last_focus = self.clock;
        }
    }

    /// Reports that a window is, or is no longer, maximized or fullscreen by itself.
    pub fn set_self_fullscreen(&mut self, id: WindowId, state: Option<Fullscreen>) {
        if let Some(w) = self.windows.get_mut(&id).filter(|w| !w.minimized) {
            w.fullscreen = state;
        }
    }

    /// Reports that the user moved or resized a floating window. It changes
    /// workspace when it ends up on another monitor.
    pub fn float_moved(&mut self, id: WindowId, rect: Rect) {
        let Some(w) = self.windows.get_mut(&id).filter(|w| w.floating && !w.minimized) else {
            return;
        };
        w.float_rect = rect;
        let n = w.workspace;
        let target = self.workspace_under(n, rect.center());
        if self.on_active_workspace(id) && target != n {
            self.detach(id);
            if let Some(w) = self.windows.get_mut(&id) {
                w.workspace = target;
            }
            self.attach(id, true);
            self.focus(id);
        }
    }

    /// Reports that the user let go of a floating window that followed the mouse: it goes
    /// to the workspace that is under it, even if another one was there before.
    pub fn float_dropped(&mut self, id: WindowId, rect: Rect) {
        let Some(w) = self.windows.get_mut(&id).filter(|w| w.floating && !w.minimized) else {
            return;
        };
        w.float_rect = rect;
        let n = w.workspace;
        let target = self.workspace_under(n, rect.center());
        if target != n {
            self.detach(id);
            if let Some(w) = self.windows.get_mut(&id) {
                w.workspace = target;
            }
            self.attach(id, true);
        }
        self.focus(id);
    }

    /// The workspace where a floating window of the workspace `from` is, given its center.
    fn workspace_under(&self, from: u8, p: Point) -> u8 {
        let monitor = self.monitor_at(p);
        // The scratchpad has no limits for them, other than its monitor.
        let is_over = from == SCRATCHPAD && self.scratchpad_open && monitor == self.focused_monitor;
        if is_over {
            SCRATCHPAD
        } else {
            self.monitors[monitor].active
        }
    }

    /// The workspace displayed at some point, and its tile there.
    fn tile_at(&mut self, p: Point) -> (u8, Option<(WindowId, Rect)>) {
        let area = self.with_layout(SCRATCHPAD, |_, ctx| ctx.area);
        let n = if self.scratchpad_open && area.is_some_and(|area| area.contains(p)) {
            SCRATCHPAD
        } else {
            self.monitors[self.monitor_at(p)].active
        };
        let tiles = self.with_layout(n, |tiling, ctx| tiling.arrange(ctx)).unwrap_or_default();
        (n, tiles.into_iter().find(|(_, r)| r.contains(p)))
    }

    /// Where a tile would go if it was dropped there: `None` if it would not move.
    pub fn drop_hint(&mut self, id: WindowId, cursor: Point) -> Option<Rect> {
        let w = self.windows.get(&id)?;
        if w.floating || w.minimized || w.fullscreen.is_some() {
            return None;
        }
        let from = w.workspace;
        let (to, hit) = self.tile_at(cursor);
        let area = self.with_layout(to, |_, ctx| ctx.area)?;
        match hit {
            Some((target, _)) if target == id => None,
            // Only what can be seen of it.
            Some((_, rect)) => rect.half(closest_side(rect, cursor)).intersection(&area),
            None => (to != from).then_some(area),
        }
    }

    /// The current sizes of the tiles around a tile, for [`resize_from`](Self::resize_from).
    pub fn layout_of(&self, id: WindowId) -> Option<Tiling> {
        let w = self.windows.get(&id).filter(|w| !w.floating && !w.minimized)?;
        w.fullscreen
            .is_none()
            .then(|| self.workspaces.get(&w.workspace))?
            .map(|ws| ws.tiling.clone())
    }

    /// Gives a new size to a tile that was at `before` in the layout `start`. Doing it
    /// from there each time keeps the edge under the mouse, wherever it went meanwhile.
    /// Returns false if the layout is not the same anymore.
    pub fn resize_from(&mut self, id: WindowId, start: &Tiling, before: Rect, after: Rect) -> bool {
        let Some(n) = self.windows.get(&id).map(|w| w.workspace) else { return false };
        let Some(ws) = self.workspaces.get_mut(&n) else { return false };
        let same = ws.tiling.kind() == start.kind() && ws.tiling.windows() == start.windows();
        if !same {
            return false;
        }
        ws.tiling = start.clone();
        if let Some(focus) = ws.focus {
            ws.tiling.focus(focus);
        }
        self.with_layout(n, |tiling, ctx| tiling.resize_to(id, before, after, ctx));
        true
    }

    /// Smallest size that a window accepts.
    pub fn min_size(&self, id: WindowId) -> Size {
        self.windows.get(&id).map_or(Size { w: 1, h: 1 }, |w| w.min_size)
    }

    /// Scale of the monitor at some point.
    pub fn scale_at(&self, p: Point) -> f64 {
        self.monitors[self.monitor_at(p)].info.scale
    }

    /// Goes to the monitor at some point.
    pub fn focus_monitor_at(&mut self, p: Point) {
        let index = self.monitor_at(p);
        if index != self.focused_monitor {
            self.focus_monitor(index);
        }
    }

    /// Hides the scratchpad, if it is there.
    pub fn leave_scratchpad(&mut self) {
        if self.scratchpad_open {
            self.close_scratchpad();
        }
    }

    /// Reports the end of a mouse move or resize of a tiled window, which went
    /// from `before` to `after`.
    pub fn drag_end(&mut self, id: WindowId, before: Rect, after: Rect, cursor: Point) {
        let Some(w) = self.windows.get(&id) else { return };
        if w.floating || w.minimized || w.fullscreen.is_some() {
            return;
        }
        let from = w.workspace;

        // A resize keeps an edge still on both axes. Anything else is a move, even
        // when the size changed too, as Aero Snap does.
        const SLACK: i32 = 2;
        let still = |a: i32, b: i32| (a - b).abs() <= SLACK;
        let anchored = |a1, b1, a2, b2| still(a1, b1) || still(a2, b2);
        let same_size = still(before.w, after.w) && still(before.h, after.h);
        if same_size && still(before.x, after.x) && still(before.y, after.y) {
            return; // Canceled, wherever the cursor ended up.
        }
        if !same_size
            && anchored(before.x, after.x, before.right(), after.right())
            && anchored(before.y, after.y, before.bottom(), after.bottom())
        {
            let mut after = after;
            if still(before.w, after.w) {
                (after.x, after.w) = (before.x, before.w);
            }
            if still(before.h, after.h) {
                (after.y, after.h) = (before.y, before.h);
            }
            self.with_layout(from, |tiling, ctx| tiling.resize_to(id, before, after, ctx));
            return;
        }

        let (to, hit) = self.tile_at(cursor);
        if hit.is_some_and(|(target, _)| target == id) || (hit.is_none() && to == from) {
            return; // Dropped in place: it just snaps back.
        }

        self.detach(id);
        if let Some(w) = self.windows.get_mut(&id) {
            w.workspace = to;
        }
        match hit {
            Some((target, rect)) => {
                let share = self.windows.get(&id).map_or(0.5, |w| w.share);
                let side = closest_side(rect, cursor);
                if let Some(ws) = self.workspaces.get_mut(&to) {
                    ws.tiling.insert_beside(id, target, side, share);
                }
            }
            None => self.attach(id, true),
        }
        self.focus(id);
    }

    /// Puts a window in the lists of its workspace, next to the focused one.
    fn attach(&mut self, id: WindowId, focus: bool) {
        let Some(w) = self.windows.get(&id) else { return };
        let (n, floating, share) = (w.workspace, w.floating, w.share);
        self.ensure_workspace(n);
        if floating {
            if let Some(ws) = self.workspaces.get_mut(&n) {
                ws.floating.push(id);
            }
        } else {
            self.with_layout(n, |tiling, ctx| tiling.insert(id, share, ctx));
        }
        let focused = self.workspaces.get(&n).and_then(|ws| ws.focus);
        // Inserting focused the new tile: give the focus back if it should not have it.
        self.set_workspace_focus(n, focused.filter(|_| !focus).unwrap_or(id));
    }

    /// Takes a window out of the lists of its workspace and moves the focus.
    fn detach(&mut self, id: WindowId) {
        let Some(w) = self.windows.get(&id).filter(|w| !w.minimized) else { return };
        let (n, floating) = (w.workspace, w.floating);
        let Self { workspaces, windows, .. } = self;
        let Some(ws) = workspaces.get_mut(&n) else { return };
        let recency = |w: WindowId| windows.get(&w).map_or(0, |w| w.last_focus);

        let share = match &ws.tiling {
            Tiling::Scrolling(l) => l.own_share(id),
            Tiling::Dwindle(_) | Tiling::Master(_) => None,
        };
        ws.floating.retain(|f| *f != id);
        ws.tiling.remove(id, &recency);
        if ws.focus == Some(id) {
            let last_float = ws.floating.iter().copied().max_by_key(|f| recency(*f));
            ws.focus = match (ws.tiling.focused(), last_float) {
                // A closed dialog gives the focus back to whatever had it before.
                (Some(t), Some(f)) if floating && recency(f) > recency(t) => Some(f),
                (Some(t), _) => Some(t),
                (None, f) => f,
            };
            if n == SCRATCHPAD && ws.focus.is_none() {
                self.scratchpad_open = false;
            }
        }
        if let (Some(share), Some(w)) = (share, windows.get_mut(&id)) {
            w.share = share;
        }
    }

    fn move_to_workspace(&mut self, n: u8, follow: bool) {
        if let Some(id) = self.focused_window() {
            self.send(id, n, follow);
        }
    }

    /// Moves any window to a workspace, and goes there with it if `follow` is set.
    pub fn send(&mut self, id: WindowId, n: u8, follow: bool) {
        let Some(from) = self.windows.get(&id).filter(|w| !w.minimized).map(|w| w.workspace) else {
            return;
        };
        if n == from || n > MAX_WORKSPACE {
            return;
        }
        self.ensure_workspace(n);
        let work = |wm: &Self, n: u8| {
            let ws = wm.workspaces.get(&n)?;
            wm.monitor(&ws.monitor).map(|m| m.info.work)
        };
        let areas = (work(self, from), work(self, n));

        self.detach(id);
        if let Some(w) = self.windows.get_mut(&id) {
            w.workspace = n;
            if w.fullscreen == Some(Fullscreen::Managed) {
                w.fullscreen = None;
            }
            if let (Some(a), Some(b)) = areas {
                w.float_rect = carry_over(w.float_rect, &a, &b);
            }
        }
        self.attach(id, true);
        if follow {
            self.focus(id);
        }
        self.prune_workspaces();
    }

    fn toggle_floating(&mut self) {
        let Some(id) = self.focused_window() else { return };
        let work = self.monitors[self.focused_monitor].info.work;
        let place = self.place_of(id);
        self.detach(id);
        if let Some(w) = self.windows.get_mut(&id) {
            w.floating = !w.floating;
            w.fullscreen = None;
            if w.floating {
                w.float_rect = w.float_rect.fit_into(&work);
                w.place = place;
            }
        }
        self.put_back(id);
        self.touch(id);
    }

    // ----- Actions -----

    /// Runs an action on the focused window or workspace. Returns false for the
    /// ones that are up to the platform, such as `spawn`.
    pub fn run(&mut self, action: &Action) -> bool {
        match *action {
            Action::Focus(dir) => self.focus_towards(dir),
            Action::FocusColumnFirst => self.focus_column(false),
            Action::FocusColumnLast => self.focus_column(true),
            Action::FocusMonitor(dir) => {
                if let Some(index) = self.monitor_towards(dir, true) {
                    self.focus_monitor(index);
                }
            }
            Action::SwitchFocusFloating => self.switch_focus_floating(),
            Action::FocusWindowLast => {
                let current = self.focused_window();
                let others = self
                    .windows
                    .iter()
                    .filter(|(id, w)| Some(**id) != current && !w.minimized && w.last_focus > 0);
                if let Some((id, _)) = others.max_by_key(|(_, w)| w.last_focus) {
                    self.focus(*id);
                }
            }
            Action::Move(dir) => self.move_towards(dir),
            Action::ConsumeOrExpelLeft => self.with_scrolling(|l| l.consume_or_expel(false)),
            Action::ConsumeOrExpelRight => self.with_scrolling(|l| l.consume_or_expel(true)),
            Action::MoveToMonitor(dir) => {
                if let Some(index) = self.monitor_towards(dir, true) {
                    self.move_to_workspace(self.monitors[index].active, true);
                }
            }
            Action::CycleWidth => {
                let presets = self.options.preset_column_widths.clone();
                self.with_scrolling(|l| l.cycle_width(&presets));
            }
            Action::MaximizeColumn => self.with_scrolling(|l| l.toggle_maximized()),
            Action::ExpandColumn => {
                let n = self.focused_workspace();
                if self.tile_focused() {
                    self.with_layout(n, |tiling, ctx| {
                        if let Tiling::Scrolling(l) = tiling {
                            l.expand(ctx);
                        }
                    });
                }
            }
            Action::CenterWindow => {
                let work = self.monitors[self.focused_monitor].info.work;
                let floating = self.focused_window().filter(|id| self.is_floating(*id));
                match floating.and_then(|id| self.windows.get_mut(&id)) {
                    Some(w) => {
                        let Rect { w: width, h: height, .. } = w.float_rect.fit_into(&work);
                        w.float_rect = work.centered(Size { w: width, h: height });
                    }
                    None => self.with_scrolling(|l| l.center()),
                }
            }
            Action::ResetSizes => {
                let (n, share) = (self.focused_workspace(), self.options.default_column_width);
                if let Some(ws) = self.workspaces.get_mut(&n) {
                    ws.tiling.reset_sizes(share);
                }
            }
            Action::ResizeWidth(delta) => self.resize(true, delta),
            Action::ResizeHeight(delta) => self.resize(false, delta),
            Action::ToggleSplit => {
                let n = self.focused_workspace();
                if let (true, Some(ws)) = (self.tile_focused(), self.workspaces.get_mut(&n)) {
                    match &mut ws.tiling {
                        Tiling::Dwindle(l) => l.toggle_split(),
                        Tiling::Master(l) => l.toggle_split(),
                        Tiling::Scrolling(_) => {}
                    }
                }
            }
            Action::ToggleLayout => {
                let current =
                    self.workspaces.get(&self.focused_workspace()).map(|ws| ws.tiling.kind());
                self.set_layout(match current {
                    Some(LayoutKind::Scrolling) => LayoutKind::Dwindle,
                    Some(LayoutKind::Dwindle) => LayoutKind::Master,
                    _ => LayoutKind::Scrolling,
                });
            }
            Action::SetLayout(kind) => self.set_layout(kind),
            Action::ToggleFloating => self.toggle_floating(),
            Action::ToggleFullscreen => {
                let id = self.focused_window();
                if let Some(w) = id.and_then(|id| self.windows.get_mut(&id)) {
                    w.fullscreen = match w.fullscreen {
                        None | Some(Fullscreen::Maximized) => Some(Fullscreen::Managed),
                        Some(Fullscreen::Managed) => None,
                        // Only the application can leave its own fullscreen mode.
                        Some(Fullscreen::App) => Some(Fullscreen::App),
                    };
                }
            }
            Action::FocusWindow(id) => self.focus(id),
            Action::FocusWorkspace(n) => self.focus_workspace(n),
            Action::FocusWorkspaceNext => self.step_workspace(true),
            Action::FocusWorkspacePrev => self.step_workspace(false),
            Action::FocusWorkspaceLast => {
                if let Some(n) = self.previous_workspace {
                    self.focus_workspace(n);
                }
            }
            Action::ToggleScratchpad if self.scratchpad_open => self.close_scratchpad(),
            Action::ToggleScratchpad => self.open_scratchpad(),
            // Or out of it, in front of us.
            Action::MoveToScratchpad if self.scratchpad_open => {
                self.move_to_workspace(self.shown_workspace(), true);
            }
            Action::MoveToScratchpad => self.move_to_workspace(SCRATCHPAD, false),
            Action::MoveToWorkspace(n) => self.move_to_workspace(n, true),
            Action::MoveToWorkspaceSilent(n) => self.move_to_workspace(n, false),
            Action::MoveWorkspaceToMonitor(dir) => self.move_workspace_to_monitor(dir),
            Action::CloseWindow
            | Action::MinimizeWindow
            | Action::HideApp
            | Action::HideOthers
            | Action::ShowAll
            | Action::QuitApp
            | Action::SwitchApp
            | Action::SwitchAppBack
            | Action::Spawn(_)
            | Action::OpenConfig
            | Action::ReloadConfig
            | Action::ToggleBinds
            | Action::ToggleBar
            | Action::ToggleDock
            | Action::ToggleTaskbar
            | Action::ToggleAppearance
            | Action::ShowBinds
            | Action::ShowCalendar
            | Action::ShowControls
            | Action::ShowLaunchpad
            | Action::ShowMixer
            | Action::ShowThemes
            | Action::SetTheme(_)
            | Action::ShowLauncher
            | Action::ShowOverview
            | Action::ShowPlayer
            | Action::ShowPowerMenu
            | Action::ToggleAwake
            | Action::VolumeUp
            | Action::VolumeDown
            | Action::ToggleMute
            | Action::Power(_)
            | Action::MouseMove
            | Action::MouseResize
            | Action::Quit => return false,
        }
        true
    }

    /// Whether the focused window is a tile, as opposed to floating or absent.
    fn tile_focused(&self) -> bool {
        self.focused_window().is_some_and(|id| !self.is_floating(id))
    }

    /// Runs `f` on the focused workspace if its layout is scrolling and the focused
    /// window belongs to it.
    fn with_scrolling(&mut self, f: impl FnOnce(&mut crate::layout::Scrolling)) {
        let n = self.focused_workspace();
        if self.tile_focused() {
            if let Some(Tiling::Scrolling(l)) = self.workspaces.get_mut(&n).map(|ws| &mut ws.tiling)
            {
                f(l);
            }
        }
    }

    fn with_layout<R>(&mut self, n: u8, f: impl FnOnce(&mut Tiling, &LayoutCtx) -> R) -> Option<R> {
        let Self { options, monitors, workspaces, windows, .. } = self;
        let ws = workspaces.get_mut(&n)?;
        let info = &monitors.iter().find(|m| m.info.id == ws.monitor)?.info;
        let px = |logical: u16| (f64::from(logical) * info.scale).round() as i32;
        let area = info.work.inset(px(options.gaps_outer));
        let ctx = LayoutCtx {
            area: match n {
                SCRATCHPAD => {
                    let part = |length| (f64::from(length) * options.scratchpad_size) as i32;
                    area.centered(Size { w: part(area.w).max(1), h: part(area.h).max(1) })
                }
                _ if options.smart_gaps && ws.tiling.is_filled_by_one() => info.work,
                _ => area,
            },
            gap: px(options.gaps_inner),
            center_focused: options.center_focused_column,
            center_single: options.center_single_column,
            min_size: &|id| windows.get(&id).map_or(Size { w: 1, h: 1 }, |w| w.min_size),
            recency: &|id| windows.get(&id).map_or(0, |w| w.last_focus),
        };
        Some(f(&mut ws.tiling, &ctx))
    }

    fn focus_towards(&mut self, dir: Direction) {
        let n = self.focused_workspace();
        let target = match self.focused_window() {
            Some(id) if self.is_floating(id) => self.neighbor_of_floating(id, dir),
            Some(_) => self.with_layout(n, |tiling, ctx| tiling.neighbor(dir, ctx)).flatten(),
            None => None,
        };
        if let Some(id) = target {
            self.focus(id);
        } else if let Some(index) = self.monitor_towards(dir, false) {
            self.focus_monitor(index);
        }
    }

    /// From a floating window, any window on screen is reachable.
    fn neighbor_of_floating(&mut self, id: WindowId, dir: Direction) -> Option<WindowId> {
        let n = self.focused_workspace();
        let from = self.windows.get(&id)?.float_rect;
        let bounds = self.monitors[self.focused_monitor].info.bounds;
        let tiles = self.with_layout(n, |tiling, ctx| tiling.arrange(ctx)).unwrap_or_default();
        let floating = &self.workspaces.get(&n)?.floating;
        let floats = floating.iter().filter_map(|f| Some((*f, self.windows.get(f)?.float_rect)));
        let candidates = tiles
            .into_iter()
            .filter(|(_, r)| r.intersects(&bounds))
            .chain(floats.filter(|(f, _)| *f != id))
            .map(|(item, rect)| Candidate {
                item,
                rect,
                recency: self.windows.get(&item).map_or(0, |w| w.last_focus),
            });
        neighbor(from, candidates, dir, true)
    }

    fn focus_column(&mut self, last: bool) {
        let ws = self.workspaces.get(&self.focused_workspace());
        if let Some(Tiling::Scrolling(l)) = ws.map(|ws| &ws.tiling) {
            if let Some(id) = if last { l.last() } else { l.first() } {
                self.focus(id);
            }
        }
    }

    fn switch_focus_floating(&mut self) {
        let Some(ws) = self.workspaces.get(&self.focused_workspace()) else { return };
        let target = if self.tile_focused() {
            let last_focus = |id: &WindowId| self.windows.get(id).map_or(0, |w| w.last_focus);
            ws.floating.iter().copied().max_by_key(last_focus)
        } else {
            ws.tiling.focused()
        };
        if let Some(id) = target {
            self.focus(id);
        }
    }

    fn move_towards(&mut self, dir: Direction) {
        let Some(id) = self.focused_window() else { return };
        if self.is_floating(id) {
            let work = self.monitors[self.focused_monitor].info.work;
            let (dx, dy) = match dir {
                Direction::Left => (-work.w / 20, 0),
                Direction::Right => (work.w / 20, 0),
                Direction::Up => (0, -work.h / 20),
                Direction::Down => (0, work.h / 20),
            };
            if let Some(w) = self.windows.get_mut(&id) {
                w.float_rect.x += dx;
                w.float_rect.y += dy;
                w.float_rect = w.float_rect.fit_into(&work);
            }
            return;
        }
        let n = self.focused_workspace();
        let moved = self.with_layout(n, |tiling, ctx| tiling.move_focused(dir, ctx));
        if moved != Some(true) {
            if let Some(index) = self.monitor_towards(dir, false) {
                self.move_to_workspace(self.monitors[index].active, true);
            }
        }
    }

    fn resize(&mut self, horizontal: bool, delta: f64) {
        let Some(id) = self.focused_window() else { return };
        if self.is_floating(id) {
            let work = self.monitors[self.focused_monitor].info.work;
            let Some(w) = self.windows.get_mut(&id) else { return };
            let r = &mut w.float_rect;
            let min = w.min_size;
            let grow = |len: i32, area: i32, min: i32| {
                let wanted = len + (f64::from(area) * delta).round() as i32;
                wanted.max(min).max(area / 10).min(area)
            };
            // Keep the center in place.
            if horizontal {
                let new = grow(r.w, work.w, min.w);
                r.x -= (new - r.w) / 2;
                r.w = new;
            } else {
                let new = grow(r.h, work.h, min.h);
                r.y -= (new - r.h) / 2;
                r.h = new;
            }
            *r = r.fit_into(&work);
            return;
        }
        let n = self.focused_workspace();
        if let Some(ws) = self.workspaces.get_mut(&n) {
            if horizontal {
                ws.tiling.resize_width(delta);
            } else {
                ws.tiling.resize_height(delta);
            }
        }
    }

    fn set_layout(&mut self, kind: LayoutKind) {
        let n = self.focused_workspace();
        let Some(ws) = self.workspaces.get_mut(&n) else { return };
        if ws.tiling.kind() == kind {
            return;
        }
        let old = std::mem::replace(&mut ws.tiling, Tiling::new(kind));
        for id in old.windows() {
            let share = self.windows.get(&id).map_or(0.5, |w| w.share);
            self.with_layout(n, |tiling, ctx| tiling.insert(id, share, ctx));
        }
        if let (Some(id), Some(ws)) = (old.focused(), self.workspaces.get_mut(&n)) {
            ws.tiling.focus(id);
        }
    }

    // ----- Output -----

    /// Where every window that is not minimized belongs.
    pub fn arrange(&mut self) -> Vec<Placement> {
        let mut out = Vec::with_capacity(self.windows.len());
        let numbers: Vec<u8> = self.workspaces.keys().copied().collect();
        for n in numbers {
            let tiles = self.with_layout(n, |tiling, ctx| tiling.arrange(ctx)).unwrap_or_default();
            let Some(ws) = self.workspaces.get(&n) else { continue };
            let Some(monitor) = self.monitor(&ws.monitor) else { continue };
            let bounds = monitor.info.bounds;
            let shown = self.is_shown(n);
            let scratchpad = n == SCRATCHPAD;
            let bare = self.options.smart_gaps && ws.tiling.is_filled_by_one() && !scratchpad;

            let floats = ws.floating.iter().map(|id| (*id, Rect::default()));
            for (id, tile) in tiles.into_iter().chain(floats) {
                let Some(w) = self.windows.get(&id) else { continue };
                let rect = match w.fullscreen {
                    Some(Fullscreen::Managed) => bounds,
                    _ if w.floating => w.float_rect,
                    _ => tile,
                };
                // A column sticking out of its monitor must not leak onto the next
                // one. The focused column is always entirely inside.
                let in_view = w.floating
                    || w.fullscreen.is_some()
                    || (rect.intersects(&bounds)
                        && !self.monitors.iter().any(|m| {
                            m.info.id != monitor.info.id && m.info.bounds.intersects(&rect)
                        }));
                let away = if n < monitor.active { -bounds.h } else { bounds.h };
                let slides = !shown && w.fullscreen.is_none();
                let away = (slides && self.can_slide(monitor, rect, away)).then_some(away);
                out.push(Placement {
                    id,
                    rect,
                    visibility: match (shown, in_view) {
                        (false, _) => Visibility::Inactive,
                        (true, false) => Visibility::Scrolled,
                        (true, true) => Visibility::Visible,
                    },
                    floating: w.floating,
                    scratchpad,
                    fullscreen: w.fullscreen,
                    bare: bare && !w.floating && w.fullscreen.is_none(),
                    away,
                });
            }
        }
        out
    }

    /// Whether a window can slide vertically out of its monitor.
    fn can_slide(&self, monitor: &Monitor, rect: Rect, dy: i32) -> bool {
        let end = rect.offset(0, dy);
        let path = rect.union(&end);
        let own = gap_sq(&end, &monitor.info.bounds);
        let others = self.monitors.iter().filter(|m| m.info.id != monitor.info.id);
        // Out of sight, a window belongs to the closest monitor, and takes its scale.
        others.into_iter().all(|m| {
            !m.info.bounds.intersects(&path)
                && (m.info.scale == monitor.info.scale || own < gap_sq(&end, &m.info.bounds))
        })
    }

    /// What the overview shows. The focused monitor also has an empty workspace after the
    /// others, to go or to send windows there.
    pub fn stages(&mut self) -> Vec<Stage> {
        let placements = self.arrange();
        let stage = |index: usize, monitor: &Monitor| {
            let here = |n: u8, ws: &Workspace| n != SCRATCHPAD && ws.monitor == monitor.info.id;
            let scene = |(n, _): (&u8, &Workspace)| {
                let mut windows = Vec::new();
                for p in &placements {
                    let Some(w) = self.windows.get(&p.id).filter(|w| w.workspace == *n) else {
                        continue;
                    };
                    let above = p.floating || p.fullscreen.is_some();
                    let rect = if p.fullscreen.is_some() { monitor.info.work } else { p.rect };
                    windows.push((above, Actor { id: p.id, rect, recency: w.last_focus }));
                }
                windows.sort_by_key(|(above, w)| (*above, w.recency));
                let windows = windows.into_iter().map(|(_, w)| w).collect();
                Scene { number: *n, active: monitor.active == *n, windows }
            };
            let mut workspaces: Vec<Scene> =
                self.workspaces.iter().filter(|(n, ws)| here(**n, ws)).map(scene).collect();
            if let Some(last) = workspaces.last().filter(|last| !last.windows.is_empty()) {
                let next = self.free_workspace(last.number, index);
                let next = next.filter(|_| index == self.focused_monitor);
                let empty = |number| Scene { number, active: false, windows: Vec::new() };
                workspaces.extend(next.map(empty));
            }
            Stage { area: monitor.info.work, scale: monitor.info.scale, workspaces }
        };
        self.monitors.iter().enumerate().map(|(index, m)| stage(index, m)).collect()
    }

    /// The windows to bring to the front, one after the other, given the ones displayed with
    /// the frontmost first. Floating windows are in front of the tiles of their workspace,
    /// and the scratchpad is in front of everything, including while it goes away. The
    /// system takes care of the focused window, but not of what must be in front of it.
    pub fn to_raise(&self, displayed: &[WindowId]) -> Vec<WindowId> {
        let focused = self.focused_window();
        let is_on_tile = focused
            .and_then(|id| self.windows.get(&id))
            .is_some_and(|w| !w.floating && w.fullscreen.is_none() && w.workspace != SCRATCHPAD);
        let here = self.focused_workspace();
        // From the lowest to the highest, without changing more than needed.
        let mut wanted: Vec<(WindowId, &Window)> = displayed
            .iter()
            .rev()
            .filter_map(|id| Some((*id, self.windows.get(id)?)))
            .filter(|(_, w)| {
                w.workspace == SCRATCHPAD || is_on_tile && w.floating && w.workspace == here
            })
            .collect();
        wanted.sort_by_key(|(id, w)| {
            let is_first = focused == Some(*id) && (w.floating || w.fullscreen.is_some());
            (w.workspace == SCRATCHPAD, is_first, w.floating)
        });
        let mut wanted: Vec<WindowId> = wanted.into_iter().map(|(id, _)| id).collect();
        // The lowest ones may already be in front of everything else.
        let are_right = |count: &usize| {
            let (right, others) = wanted.split_at(*count);
            let rest = displayed.iter().filter(|id| !others.contains(id));
            rest.take(*count).eq(right.iter().rev())
        };
        let count = (0..=wanted.len()).rev().find(are_right).unwrap_or(0);
        wanted.split_off(count)
    }

    /// Serializable view of the state, for `rekactl get`.
    pub fn snapshot(&mut self) -> Snapshot {
        let placements = self.arrange();
        let focused = self.focused_window();
        let current = self.focused_workspace();
        Snapshot {
            monitors: self
                .monitors
                .iter()
                .enumerate()
                .map(|(i, m)| MonitorState {
                    id: m.info.id.clone(),
                    bounds: m.info.bounds,
                    work_area: m.info.work,
                    scale: m.info.scale,
                    active_workspace: m.active,
                    primary: m.info.primary,
                    focused: i == self.focused_monitor,
                })
                .collect(),
            workspaces: self
                .workspaces
                .iter()
                .map(|(n, ws)| WorkspaceState {
                    id: *n,
                    name: self.options.workspaces.get(n).and_then(|ws| ws.name.clone()),
                    monitor: ws.monitor.clone(),
                    layout: ws.tiling.kind(),
                    active: self.is_shown(*n),
                    focused: *n == current,
                    focused_window: ws.focus,
                    windows: ws
                        .tiling
                        .windows()
                        .into_iter()
                        .chain(ws.floating.iter().copied())
                        .collect(),
                })
                .collect(),
            windows: self
                .windows
                .iter()
                .map(|(id, w)| {
                    let placement = placements.iter().find(|p| p.id == *id);
                    WindowState {
                        id: *id,
                        workspace: w.workspace,
                        floating: w.floating,
                        minimized: w.minimized,
                        fullscreen: w.fullscreen,
                        focused: focused == Some(*id),
                        visible: placement.is_some_and(|p| p.visibility == Visibility::Visible),
                        rect: placement.map(|p| p.rect),
                    }
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub monitors: Vec<MonitorState>,
    pub workspaces: Vec<WorkspaceState>,
    pub windows: Vec<WindowState>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MonitorState {
    pub id: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub scale: f64,
    pub active_workspace: u8,
    pub primary: bool,
    pub focused: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceState {
    /// 0 is the scratchpad.
    pub id: u8,
    pub name: Option<String>,
    pub monitor: String,
    pub layout: LayoutKind,
    pub active: bool,
    pub focused: bool,
    pub focused_window: Option<WindowId>,
    pub windows: Vec<WindowId>,
}

#[derive(Clone, Debug, Serialize)]
pub struct WindowState {
    pub id: WindowId,
    pub workspace: u8,
    pub floating: bool,
    pub minimized: bool,
    pub fullscreen: Option<Fullscreen>,
    pub focused: bool,
    pub visible: bool,
    pub rect: Option<Rect>,
}

/// Moves a floating window from one monitor to another, keeping its offset.
fn carry_over(rect: Rect, from: &Rect, to: &Rect) -> Rect {
    if from == to {
        return rect;
    }
    Rect { x: rect.x - from.x + to.x, y: rect.y - from.y + to.y, ..rect }.fit_into(to)
}

/// Side of `rect` the point is closest to, relative to its size.
fn closest_side(rect: Rect, p: Point) -> Direction {
    let fx = f64::from(p.x - rect.x) / f64::from(rect.w.max(1));
    let fy = f64::from(p.y - rect.y) / f64::from(rect.h.max(1));
    let sides = [
        (fx, Direction::Left),
        (1.0 - fx, Direction::Right),
        (fy, Direction::Up),
        (1.0 - fy, Direction::Down),
    ];
    sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(Direction::Right, |(_, dir)| dir)
}

#[cfg(test)]
mod tests;
