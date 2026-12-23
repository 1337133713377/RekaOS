//! Tiling layouts: an infinite scrolling strip (niri), a binary tree (Hyprland), and a large
//! window next to a stack (dwm).

mod dwindle;
mod master;
mod scrolling;

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::geometry::{neighbor, Candidate, Direction, Rect, Size};
use crate::wm::WindowId;

pub use dwindle::Dwindle;
pub use master::Master;
pub use scrolling::Scrolling;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutKind {
    #[default]
    Scrolling,
    Dwindle,
    Master,
}

impl fmt::Display for LayoutKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Scrolling => "scrolling",
            Self::Dwindle => "dwindle",
            Self::Master => "master",
        })
    }
}

impl FromStr for LayoutKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "scrolling" => Ok(Self::Scrolling),
            "dwindle" => Ok(Self::Dwindle),
            "master" => Ok(Self::Master),
            _ => Err(format!("unknown layout `{s}` (use `scrolling`, `dwindle` or `master`)")),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CenterFocused {
    /// Scroll just enough to make the focused column entirely visible.
    #[default]
    Never,
    /// Always keep the focused column in the middle.
    Always,
}

/// Everything a layout needs to turn its structure into pixels.
pub struct LayoutCtx<'a> {
    /// Monitor work area minus the outer gap, in physical pixels.
    pub area: Rect,
    /// Gap between two windows, in physical pixels.
    pub gap: i32,
    pub center_focused: CenterFocused,
    pub center_single: bool,
    /// Smallest size a window accepts.
    pub min_size: &'a dyn Fn(WindowId) -> Size,
    /// How recently a window was focused; higher is more recent.
    pub recency: &'a dyn Fn(WindowId) -> u64,
}

/// Where a window is among the others, to put it back there.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// What is next to it, the closest first.
    beside: Vec<WindowId>,
    /// On which side of the others it is.
    side: Direction,
    /// Its part of the room that they take together.
    share: f64,
}

/// The closest tile to that of `id` in a direction.
fn closest(
    tiles: Vec<(WindowId, Rect)>,
    id: WindowId,
    dir: Direction,
    ctx: &LayoutCtx,
) -> Option<WindowId> {
    let from = tiles.iter().find(|(other, _)| *other == id)?.1;
    let others = tiles.into_iter().filter(|(other, _)| *other != id);
    let recency = ctx.recency;
    let others = others.map(|(item, rect)| Candidate { item, rect, recency: recency(item) });
    neighbor(from, others, dir, false)
}

/// Bounds for user-adjustable proportions.
const MIN_SHARE: f64 = 0.1;
const MAX_SHARE: f64 = 0.9;
/// However many times the others grow, a window keeps some weight.
const MIN_WEIGHT: f64 = 1e-4;

#[derive(Clone, Debug)]
pub enum Tiling {
    Scrolling(Scrolling),
    Dwindle(Dwindle),
    Master(Master),
}

macro_rules! dispatch {
    ($self:expr, $layout:ident => $body:expr) => {
        match $self {
            Tiling::Scrolling($layout) => $body,
            Tiling::Dwindle($layout) => $body,
            Tiling::Master($layout) => $body,
        }
    };
}

impl Tiling {
    pub fn new(kind: LayoutKind) -> Self {
        match kind {
            LayoutKind::Scrolling => Self::Scrolling(Scrolling::default()),
            LayoutKind::Dwindle => Self::Dwindle(Dwindle::default()),
            LayoutKind::Master => Self::Master(Master::default()),
        }
    }

    pub fn kind(&self) -> LayoutKind {
        match self {
            Self::Scrolling(_) => LayoutKind::Scrolling,
            Self::Dwindle(_) => LayoutKind::Dwindle,
            Self::Master(_) => LayoutKind::Master,
        }
    }

    /// Windows in reading order.
    pub fn windows(&self) -> Vec<WindowId> {
        dispatch!(self, l => l.windows())
    }

    pub fn focused(&self) -> Option<WindowId> {
        dispatch!(self, l => l.focused())
    }

    /// Focuses a window of this layout; ignored if it is not part of it.
    pub fn focus(&mut self, id: WindowId) {
        dispatch!(self, l => l.focus(id));
    }

    /// Adds a window next to the focused one, and focuses it. `share` is the
    /// column width used by the scrolling layout.
    pub fn insert(&mut self, id: WindowId, share: f64, ctx: &LayoutCtx) {
        match self {
            Self::Scrolling(l) => l.insert(id, share),
            Self::Dwindle(l) => l.insert(id, ctx),
            Self::Master(l) => l.insert(id),
        }
    }

    /// Adds a window on the given side of `target`, and focuses it.
    pub fn insert_beside(&mut self, id: WindowId, target: WindowId, side: Direction, share: f64) {
        match self {
            Self::Scrolling(l) => l.insert_beside(id, target, side, share),
            Self::Dwindle(l) => l.insert_beside(id, target, side),
            Self::Master(l) => l.insert_beside(id, target, side),
        }
    }

    /// Where a window is. `None` if there is nothing else.
    pub fn place_of(&self, id: WindowId) -> Option<Place> {
        dispatch!(self, l => l.place_of(id))
    }

    /// Puts a window back where it was, and focuses it. Returns false if none of the
    /// windows that were around it are there.
    pub fn put_back(&mut self, id: WindowId, place: &Place, share: f64) -> bool {
        match self {
            Self::Scrolling(l) => l.put_back(id, place, share),
            Self::Dwindle(l) => l.put_back(id, place),
            Self::Master(l) => l.put_back(id, place),
        }
    }

    /// Whether a single window takes all the room.
    pub fn is_filled_by_one(&self) -> bool {
        dispatch!(self, l => l.is_filled_by_one())
    }

    /// Removes a window. If it was focused, a neighbor takes the focus.
    pub fn remove(&mut self, id: WindowId, recency: &dyn Fn(WindowId) -> u64) {
        dispatch!(self, l => l.remove(id, recency));
    }

    /// Computes every tile. Scrolling layouts return tiles outside `ctx.area` for
    /// the columns that are scrolled away. Takes `&mut self` to scroll the focused
    /// column into view.
    pub fn arrange(&mut self, ctx: &LayoutCtx) -> Vec<(WindowId, Rect)> {
        match self {
            Self::Scrolling(l) => l.arrange(ctx),
            Self::Dwindle(l) => l.arrange(ctx),
            Self::Master(l) => l.arrange(ctx),
        }
    }

    /// The window to focus when moving in `dir`, or `None` at the edge.
    pub fn neighbor(&mut self, dir: Direction, ctx: &LayoutCtx) -> Option<WindowId> {
        match self {
            Self::Scrolling(l) => l.neighbor(dir),
            Self::Dwindle(l) => l.neighbor(dir, ctx),
            Self::Master(l) => l.neighbor(dir, ctx),
        }
    }

    /// Moves the focused window or column; false when it is already at the edge.
    pub fn move_focused(&mut self, dir: Direction, ctx: &LayoutCtx) -> bool {
        match self {
            Self::Scrolling(l) => l.move_focused(dir),
            Self::Dwindle(l) => l.move_focused(dir, ctx),
            Self::Master(l) => l.move_focused(dir, ctx),
        }
    }

    pub fn resize_width(&mut self, delta: f64) {
        match self {
            Self::Scrolling(l) => l.resize_width(delta),
            Self::Dwindle(l) => l.resize(true, delta),
            Self::Master(l) => l.resize(true, delta),
        }
    }

    pub fn resize_height(&mut self, delta: f64) {
        match self {
            Self::Scrolling(l) => l.resize_height(delta),
            Self::Dwindle(l) => l.resize(false, delta),
            Self::Master(l) => l.resize(false, delta),
        }
    }

    /// Back to the sizes of new windows, `share` being the width of columns.
    pub fn reset_sizes(&mut self, share: f64) {
        match self {
            Self::Scrolling(l) => l.reset_sizes(share),
            Self::Dwindle(l) => l.reset_sizes(),
            Self::Master(l) => l.reset_sizes(),
        }
    }

    /// Applies a mouse resize of `id` from `old` to `new`.
    pub fn resize_to(&mut self, id: WindowId, old: Rect, new: Rect, ctx: &LayoutCtx) {
        match self {
            Self::Scrolling(l) => l.resize_to(id, old, new, ctx),
            Self::Dwindle(l) => l.resize_to(id, old, new, ctx),
            Self::Master(l) => l.resize_to(id, old, new, ctx),
        }
    }
}
