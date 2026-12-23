//! A window that shows a drawing, with transparency.

use reka_core::config::Rgba;
use reka_core::{Rect, Size};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::borders;
use super::canvas::{Canvas, Surface};

pub const CLASS: PCWSTR = w!("RekaBar");

/// Each pixel has its own transparency.
const BLEND: BLENDFUNCTION = BLENDFUNCTION {
    BlendOp: AC_SRC_OVER as u8,
    BlendFlags: 0,
    SourceConstantAlpha: 255,
    AlphaFormat: AC_SRC_ALPHA as u8,
};

/// How a window behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Above every normal window, and can have the keyboard.
    Focusable,
    /// Above every normal window, for the mouse only.
    Bar,
    /// Among normal windows, which get the clicks through it.
    Border,
    /// Above everything, and clicks go through it.
    Hint,
}

pub struct Panel {
    pub hwnd: HWND,
    kind: Kind,
    surface: Option<Surface>,
    visible: bool,
}

impl Panel {
    /// The class that goes with the kind must be registered.
    pub fn new(kind: Kind) -> Result<Self> {
        let (style, class) = match kind {
            Kind::Focusable => (WS_EX_TOPMOST, CLASS),
            Kind::Bar => (WS_EX_TOPMOST | WS_EX_NOACTIVATE, CLASS),
            Kind::Border => (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, borders::CLASS),
            Kind::Hint => {
                (WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, borders::HINT_CLASS)
            }
        };
        // SAFETY: the class is registered. The window is destroyed on drop.
        let hwnd = unsafe {
            CreateWindowExW(
                style | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                class,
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
        Ok(Self { hwnd, kind, surface: None, visible: false })
    }

    /// Draws the content, and puts the window there.
    pub fn paint<T>(
        &mut self,
        canvas: &Canvas,
        rect: Rect,
        scale: f64,
        background: Rgba,
        draw: impl FnOnce(&Canvas) -> Result<T>,
    ) -> Result<T> {
        let size = Size { w: rect.w, h: rect.h };
        let surface = match self.surface.take().filter(|s| s.size() == size) {
            Some(surface) => surface,
            None => Surface::new(size)?,
        };
        let result = canvas.draw(&surface, scale, background, draw)?;
        let position = POINT { x: rect.x, y: rect.y };
        let extent = SIZE { cx: size.w, cy: size.h };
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
                Some(&BLEND),
                ULW_ALPHA,
            )?;
        }
        self.surface = Some(surface);
        Ok(result)
    }

    /// Changes the transparency of the whole window, from 0 (invisible) to 255.
    pub fn set_opacity(&self, opacity: u8) {
        let blend = BLENDFUNCTION { SourceConstantAlpha: opacity, ..BLEND };
        // SAFETY: `blend` is valid during the call. Everything left out stays as it is.
        let result = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                None,
                None,
                None,
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        if let Err(e) = result {
            log::debug!("could not change the opacity of a window: {e}");
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn set_visible(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        self.visible = visible;
        // SAFETY: no pointers involved.
        unsafe {
            if visible && self.kind == Kind::Border {
                // `ShowWindow` would put it in front of the others.
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, flags | SWP_SHOWWINDOW);
            } else {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: created by this thread, which is also the one dropping it.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}
