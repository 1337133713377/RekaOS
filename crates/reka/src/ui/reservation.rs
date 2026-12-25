//! A place along the edge of a monitor, that maximized windows and other bars leave free.

use std::mem::size_of;

use reka_core::bar::Edge;
use reka_core::Rect;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
};

use super::WM_APPBAR;

/// Given back when it is dropped.
#[derive(Debug, Default)]
pub struct Reservation {
    /// The window that Explorer keeps room for.
    owner: Option<HWND>,
    /// Monitor and size that the current position was computed for.
    docked: Option<(Rect, i32, Edge)>,
    rect: Rect,
}

fn message(owner: HWND, message: u32, edge: u32, rect: Rect) -> (usize, Rect) {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: owner,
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

impl Reservation {
    /// Takes the place, or another one if it is not free.
    pub fn dock(&mut self, window: HWND, bounds: Rect, thickness: i32, edge: Edge) {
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
        if self.owner.is_none() && message(window, ABM_NEW, side, Rect::default()).0 != 0 {
            self.owner = Some(window);
        }
        let mut rect = strip(bounds);
        if self.owner.is_some() {
            // The taskbar may already be on this side.
            let allowed = strip(message(window, ABM_QUERYPOS, side, rect).1);
            if bounds.contains_rect(&allowed) && allowed.w > 0 {
                rect = allowed;
            }
            // Tells every other bar, this one not included: do it for a reason.
            if rect != self.rect {
                message(window, ABM_SETPOS, side, rect);
            }
        }
        self.rect = rect;
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Whether the system knows about it.
    pub fn is_known(&self) -> bool {
        self.owner.is_some()
    }

    /// Other bars moved: this one may have to.
    pub fn rearrange(&mut self) {
        self.docked = None;
    }

    /// Nothing is reserved anymore.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Gives the place back.
    pub fn release(&mut self) {
        if let Some(owner) = self.owner.take() {
            message(owner, ABM_REMOVE, 0, Rect::default());
        }
        self.forget();
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(owner) = self.owner {
            message(owner, ABM_REMOVE, 0, Rect::default());
        }
    }
}
