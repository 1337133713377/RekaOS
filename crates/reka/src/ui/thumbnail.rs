//! Live pictures of windows, that the system draws itself over one of ours.
//!
//! They cost almost nothing, and also show windows that are hidden.

use reka_core::{Rect, WindowId};
use windows::core::{Error, Result, BOOL};
use windows::Win32::Foundation::{E_INVALIDARG, HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
};

use crate::window;

/// One picture. The last one created is above the others.
pub struct Thumbnail {
    handle: isize,
    window: WindowId,
    /// Where it is, and its opacity.
    shown: Option<(RECT, Rect, u8)>,
}

impl Thumbnail {
    pub fn new(on: HWND, window: WindowId) -> Result<Self> {
        // SAFETY: both windows are only checked by the system. The handle is released on
        // drop.
        let handle = unsafe { DwmRegisterThumbnail(on, window::hwnd(window))? };
        Ok(Self { handle, window, shown: None })
    }

    /// Until it is shown again.
    pub fn hide(&mut self) {
        if self.shown.take().is_some() {
            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE,
                fVisible: false.into(),
                ..Default::default()
            };
            // SAFETY: the handle is valid until it is dropped, and so is the structure during
            // the call.
            if let Err(e) = unsafe { DwmUpdateThumbnailProperties(self.handle, &properties) } {
                log::debug!("could not hide a picture: {e}");
            }
        }
    }

    /// The part to show, in the pixels of the window, without its first lines. It changes with
    /// its size.
    fn source(&self, cut: i32) -> Result<RECT> {
        let outer = window::outer_rect(self.window).filter(|r| r.w > 0 && r.h > 0);
        let outer = outer.ok_or_else(Error::empty)?;
        let area = window::frame_rect(self.window).unwrap_or(outer);
        let area = Rect { y: area.y + cut, h: (area.h - cut).max(1), ..area };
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

    /// Shows it there, in pixels from the corner of our window, without the first lines of the
    /// real one: as many as `cut`.
    pub fn show(&mut self, rect: Rect, cut: i32, opacity: u8) -> Result<()> {
        let source = self.source(cut)?;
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
