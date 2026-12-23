//! Live pictures of windows, that the system draws itself over one of ours.
//!
//! They cost almost nothing, and also show windows that are hidden.

use reka_core::{Rect, WindowId};
use windows::core::{w, Error, Result, BOOL};
use windows::Win32::Foundation::{E_INVALIDARG, HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, IsWindowVisible};

use crate::window;

/// One picture. The last one created is above the others.
pub struct Thumbnail {
    handle: isize,
    window: WindowId,
    /// The part to show, on the screen. `None` for everything that can be seen of the
    /// window, without its invisible borders.
    area: Option<Rect>,
    /// Where it is, and its opacity.
    shown: Option<(RECT, Rect, u8)>,
}

impl Thumbnail {
    pub fn of_window(on: HWND, id: WindowId) -> Result<Self> {
        Self::new(on, id, None)
    }

    /// Of the wallpaper and the icons, in some area of the screen.
    pub fn of_desktop(on: HWND, area: Rect) -> Result<Self> {
        Self::new(on, desktop().ok_or_else(Error::empty)?, Some(area))
    }

    fn new(on: HWND, window: WindowId, area: Option<Rect>) -> Result<Self> {
        // SAFETY: both windows are only checked by the system. The handle is released on
        // drop.
        let handle = unsafe { DwmRegisterThumbnail(on, window::hwnd(window))? };
        Ok(Self { handle, window, area, shown: None })
    }

    /// The part to show, in the pixels of the window. It changes with its size.
    fn source(&self) -> Result<RECT> {
        let outer = window::outer_rect(self.window).filter(|r| r.w > 0 && r.h > 0);
        let outer = outer.ok_or_else(Error::empty)?;
        let area = self.area.or_else(|| window::frame_rect(self.window)).unwrap_or(outer);
        // SAFETY: the handle is valid until it is dropped.
        let size = unsafe { DwmQueryThumbnailSourceSize(self.handle)? };
        // An application that ignores the scale of its monitor is enlarged afterwards: its
        // own picture is smaller.
        let part = |v: i32, real: i32, seen: i32| {
            (f64::from(v) * f64::from(real) / f64::from(seen)).round() as i32
        };
        let x = |v: i32| part(v - outer.x, size.cx, outer.w).clamp(0, size.cx);
        let y = |v: i32| part(v - outer.y, size.cy, outer.h).clamp(0, size.cy);
        let source = RECT {
            left: x(area.x),
            top: y(area.y),
            right: x(area.right()),
            bottom: y(area.bottom()),
        };
        if source.right <= source.left || source.bottom <= source.top {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        Ok(source)
    }

    /// Shows it there, in pixels from the corner of our window.
    pub fn show(&mut self, rect: Rect, opacity: u8) -> Result<()> {
        let source = self.source()?;
        if self.shown == Some((source, rect, opacity)) {
            return Ok(());
        }
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_VISIBLE,
            rcDestination: RECT {
                left: rect.x,
                top: rect.y,
                right: rect.right(),
                bottom: rect.bottom(),
            },
            rcSource: source,
            opacity,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
        };
        // SAFETY: the structure is fully initialized.
        unsafe { DwmUpdateThumbnailProperties(self.handle, &properties)? };
        self.shown = Some((source, rect, opacity));
        Ok(())
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        // SAFETY: registered by this thread, and released once.
        let _ = unsafe { DwmUnregisterThumbnail(self.handle) };
    }
}

/// The window that has the wallpaper. Programs that animate it put theirs in another one,
/// behind the one that has the icons.
fn desktop() -> Option<WindowId> {
    // SAFETY: every name is null-terminated, and windows are only checked by the system.
    unsafe {
        let mut worker = None;
        while let Ok(next) = FindWindowExW(None, worker, w!("WorkerW"), None) {
            if FindWindowExW(Some(next), None, w!("SHELLDLL_DefView"), None).is_ok() {
                let behind = FindWindowExW(None, Some(next), w!("WorkerW"), None);
                if let Ok(behind) = behind.filter_visible() {
                    return Some(window::id(behind));
                }
            }
            worker = Some(next);
        }
        FindWindowW(w!("Progman"), None).ok().map(window::id)
    }
}

trait FilterVisible {
    fn filter_visible(self) -> Self;
}

impl FilterVisible for Result<HWND> {
    fn filter_visible(self) -> Self {
        // SAFETY: plain query.
        self.and_then(|h| match unsafe { IsWindowVisible(h) }.as_bool() {
            true => Ok(h),
            false => Err(Error::empty()),
        })
    }
}
