//! Moving and resizing windows with the mouse, from anywhere inside them.
//!
//! The hook of the mouse only tells when a button is pressed and released. In between,
//! its position is read once per frame, and applications get a new size only once they
//! took the previous one, so that slow ones do not lag further and further behind.

use std::time::{Duration, Instant};

use reka_core::geometry::Edges;
use reka_core::layout::Tiling;
use reka_core::{Action, Point, Rect, WindowId};

use super::{App, Managed, SETTLE};
use crate::ui::borders::{self, Hint};
use crate::window;

/// How far the mouse must go to do anything, in logical pixels. Hands tremble.
const SLACK: f64 = 6.0;
/// How long to wait for an application to take a new size, before giving it another one.
const PATIENCE: Duration = Duration::from_millis(100);
/// Thickness of the outline of the place where a window would go, in logical pixels.
const HINT_WIDTH: f64 = 2.0;

/// What the mouse holds.
pub struct Grab {
    id: WindowId,
    /// Where the mouse and the window were at first.
    from: Point,
    before: Rect,
    /// Where the mouse was the last time.
    at: Point,
    hold: Hold,
    /// Without the hook of the mouse, which would tell us in any case when this ends.
    is_direct: bool,
}

enum Hold {
    /// Maybe it is just a click.
    Pending { resize: bool },
    /// The window is there now.
    Move(Rect),
    /// With the layout as it was at first, if the window is a tile.
    Resize(Edges, Option<Tiling>),
}

impl Grab {
    pub fn is_resizing(&self) -> bool {
        matches!(self.hold, Hold::Resize(..))
    }
}

/// The last request made to an application while resizing.
pub struct Asked {
    when: Instant,
    /// Where the window was then.
    frame: Option<Rect>,
}

impl Managed {
    /// Whether the application did not react yet to the last request. Some never do,
    /// because of the sizes that they accept.
    pub fn is_behind(&self, id: WindowId, now: Instant) -> bool {
        self.asked.as_ref().is_some_and(|asked| {
            now.duration_since(asked.when) < PATIENCE && window::frame_rect(id) == asked.frame
        })
    }

    pub fn ask(&mut self, id: WindowId, now: Instant) {
        self.asked = Some(Asked { when: now, frame: window::frame_rect(id) });
    }
}

impl App {
    /// Runs an action bound to the mouse: on the window under it for a button, and on its
    /// monitor for the wheel.
    pub fn on_mouse(&mut self, action: &Action, at: Point, wheel: bool) {
        let under = window::at(at).filter(|id| !wheel && self.is_shown(*id));
        match under {
            Some(id) => self.wm.focus(id),
            None => self.wm.focus_monitor_at(at),
        }
        self.refocus = true;
        self.dirty = true;
        if !wheel && under.is_none() && action.needs_window() {
            return;
        }
        match under {
            Some(id) if action.needs_mouse() => {
                log::debug!("action: {action}");
                self.grab(id, at, *action == Action::MouseResize);
            }
            _ => self.act(action),
        }
    }

    /// Takes a window from its title bar.
    pub fn hold(&mut self, id: WindowId, at: Point, resize: bool) {
        self.grab(id, at, resize);
        if let Some(grab) = &mut self.grab {
            grab.is_direct = true;
        }
    }

    fn grab(&mut self, id: WindowId, at: Point, resize: bool) {
        self.release(true);
        self.sync();
        let Some(before) = self.frame(id) else { return };
        if self.wm.fullscreen(id).is_none() {
            if self.wm.is_floating(id) {
                borders::raise(id);
            }
            let hold = Hold::Pending { resize };
            self.grab = Some(Grab { id, from: at, before, at, hold, is_direct: false });
        }
    }

    /// Whether the mouse holds this window, or is moving its edges.
    pub fn is_held(&self, id: WindowId) -> bool {
        self.drag.is_some_and(|(dragged, _)| dragged == id)
            || self.grab.as_ref().is_some_and(|grab| grab.id == id)
    }

    /// Makes the window that the mouse holds follow it.
    pub fn follow_mouse(&mut self) {
        let Some(mut grab) = self.grab.take() else { return };
        let id = grab.id;
        if !self.is_shown(id) || self.wm.is_minimized(id) || self.wm.fullscreen(id).is_some() {
            self.grab = Some(grab);
            return self.release(true);
        }
        if grab.is_direct && !window::mouse_button_down() {
            grab.is_direct = false;
            self.grab = Some(grab);
            return self.release(false);
        }
        let cursor = window::cursor();
        let moved = cursor != std::mem::replace(&mut grab.at, cursor);
        let Some(scale) = self.wm.scale_for(id).filter(|_| moved) else {
            self.grab = Some(grab);
            return;
        };

        if let Hold::Pending { resize } = grab.hold {
            let (dx, dy) = (cursor.x - grab.from.x, cursor.y - grab.from.y);
            if f64::from(dx).hypot(f64::from(dy)) >= SLACK * scale {
                self.start_moving(&mut grab, resize);
            }
        }
        let (dx, dy) = (cursor.x - grab.from.x, cursor.y - grab.from.y);
        match &mut grab.hold {
            Hold::Pending { .. } => {}
            Hold::Move(rect) => {
                // Monitors with another DPI change its size.
                if let Some(now) = self.frame(id) {
                    *rect = under_mouse(grab.before, grab.from, now, cursor);
                }
                let Some(m) = self.managed.get_mut(&id) else { return };
                if let Err(e) = window::slide(id, *rect, &m.outer()) {
                    log::debug!("could not move {id:?}: {e}");
                }
                m.ring = Some(*rect);
                self.rings_due = true;
                self.show_hint(id, cursor);
            }
            Hold::Resize(edges, start) => {
                let after = edges.pull(&grab.before, dx, dy, self.wm.min_size(id));
                match start {
                    // Gone if the layout changed: there is nothing left to compare with.
                    Some(start) if !self.wm.resize_from(id, start, grab.before, after) => return,
                    Some(_) => {}
                    None => self.wm.float_moved(id, after),
                }
                self.dirty = true;
            }
        }
        self.grab = Some(grab);
    }

    /// The mouse went far enough: the window follows it from now on.
    fn start_moving(&mut self, grab: &mut Grab, resize: bool) {
        let id = grab.id;
        if resize {
            let edges = Edges::near(&grab.before, grab.from);
            let start = self.wm.layout_of(id);
            // Applications do not always take exactly the size of their tile.
            let tile = self.managed.get(&id).and_then(|m| m.target);
            if let Some(tile) = tile.filter(|_| start.is_some()) {
                grab.before = tile;
            }
            grab.hold = Hold::Resize(edges, start);
        } else {
            self.animator.cancel(id);
            grab.hold = Hold::Move(grab.before);
            // Nothing else moves it from now on.
            self.drag = Some((id, grab.before));
            borders::raise(id);
        }
    }

    /// Shows where a tile would go if it was released now.
    fn show_hint(&mut self, id: WindowId, cursor: Point) {
        let rect = self.wm.drop_hint(id, cursor);
        let scale = self.wm.scale_at(cursor);
        let radius = self.config.border.radius.unwrap_or_else(window::corner_radius);
        borders::hint(rect.map(|rect| Hint {
            rect,
            radius: (f64::from(radius) * scale).round() as i32,
            width: (HINT_WIDTH * scale).round() as i32,
            tint: self.config.theme.accent,
        }));
    }

    /// Lets go of the window: where it is, or back where it was.
    pub fn release(&mut self, canceled: bool) {
        if !canceled {
            // The last movements.
            self.follow_mouse();
        }
        let Some(Grab { id, before, at, hold, .. }) = self.grab.take() else { return };
        borders::hint(None);
        self.dirty = true;
        match hold {
            Hold::Pending { .. } => return,
            Hold::Move(rect) => {
                self.drag = None;
                if let Some(m) = self.managed.get_mut(&id) {
                    // Slides from there to its place.
                    m.target = Some(rect);
                }
                if canceled {
                    // Floating windows still have their previous position too.
                } else if self.wm.is_floating(id) {
                    self.wm.float_dropped(id, rect);
                } else {
                    let after = Rect { w: before.w, h: before.h, ..rect };
                    self.wm.drag_end(id, before, after, at);
                }
                // It is in front of floating windows now.
                self.raised_for = None;
            }
            Hold::Resize(_, Some(start)) if canceled => {
                self.wm.resize_from(id, &start, before, before);
            }
            Hold::Resize(_, None) if canceled => self.wm.float_moved(id, before),
            Hold::Resize(..) => {}
        }
        if let Some(m) = self.managed.get_mut(&id) {
            m.check_at(Instant::now() + SETTLE);
        }
    }
}

/// Where a window of the size of `now` goes, to stay under the mouse where it was taken.
fn under_mouse(before: Rect, from: Point, now: Rect, cursor: Point) -> Rect {
    let along = |taken: i32, old: i32, new: i32| {
        if old == new {
            taken
        } else {
            (i64::from(taken) * i64::from(new) / i64::from(old.max(1))) as i32
        }
    };
    let x = cursor.x - along(from.x - before.x, before.w, now.w);
    let y = cursor.y - along(from.y - before.y, before.h, now.h);
    Rect { x, y, ..now }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_stay_under_the_mouse() {
        let before = Rect::new(100, 100, 400, 200);
        let from = Point { x: 300, y: 150 };
        let to = Point { x: 310, y: 140 };
        assert_eq!(under_mouse(before, from, before, to), Rect::new(110, 90, 400, 200));
        // Twice as large on another monitor: the mouse is still in its middle.
        let large = Rect::new(0, 0, 800, 400);
        let to = Point { x: 2000, y: 500 };
        assert_eq!(under_mouse(before, from, large, to), Rect::new(1600, 400, 800, 400));
    }
}
