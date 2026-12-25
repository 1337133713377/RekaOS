//! A window that shows a drawing, with transparency.

use std::cell::Cell;
use std::mem::size_of;

use reka_core::config::Rgba;
use reka_core::{Point, Rect, Size};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, GetDC, ReleaseDC, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::borders;
use super::canvas::{Area, Canvas, Surface};
use super::pane::{Behind, Pane};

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
    /// The same, for shadows.
    Shadow,
    /// Among normal windows, for the mouse only.
    Title,
    /// Above everything, and clicks go through it.
    Hint,
    /// Like [`Focusable`](Self::Focusable), without transparency: the system can draw
    /// pictures of other windows over the drawing.
    Opaque,
}

pub struct Panel {
    pub hwnd: HWND,
    kind: Kind,
    surface: Option<Surface>,
    /// Of an opaque window.
    rect: Option<Rect>,
    visible: bool,
    opacity: Cell<u8>,
    /// Around the content, for its shadow.
    margin: i32,
    /// Of the content, if it has a shadow.
    glass: Option<Size>,
    /// For what is made of glass.
    pub behind: Behind,
}

impl Panel {
    /// The class that goes with the kind must be registered.
    pub fn new(kind: Kind) -> Result<Self> {
        let (style, class) = match kind {
            Kind::Focusable => (WS_EX_TOPMOST, CLASS),
            Kind::Bar => (WS_EX_TOPMOST | WS_EX_NOACTIVATE, CLASS),
            Kind::Border => (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, borders::CLASS),
            Kind::Shadow => (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, borders::SHADOW_CLASS),
            Kind::Title => (WS_EX_NOACTIVATE, borders::TITLE_CLASS),
            Kind::Hint => {
                (WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, borders::HINT_CLASS)
            }
            Kind::Opaque => (WS_EX_TOPMOST, CLASS),
        };
        let layered = if kind == Kind::Opaque { WINDOW_EX_STYLE(0) } else { WS_EX_LAYERED };
        // SAFETY: the class is registered. The window is destroyed on drop.
        let hwnd = unsafe {
            CreateWindowExW(
                style | layered | WS_EX_TOOLWINDOW,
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
        let opacity = Cell::new(u8::MAX);
        let panel = Self {
            hwnd,
            kind,
            surface: None,
            rect: None,
            visible: false,
            opacity,
            margin: 0,
            glass: None,
            behind: Behind::default(),
        };
        if kind == Kind::Opaque {
            panel.set_flag(DWMWA_TRANSITIONS_FORCEDISABLED, true);
        }
        Ok(panel)
    }

    /// Where the corner of the window is, seen from the one of the content.
    pub fn origin(&self) -> Point {
        Point { x: -self.margin, y: -self.margin }
    }

    /// Whether a point is on the shadow, seen from the corner of the content.
    pub fn is_shadow(&self, at: Point) -> bool {
        self.glass.is_some_and(|size| !Rect::new(0, 0, size.w, size.h).contains(at))
    }

    /// Prepares a panel that will stay in this part of the screen: it can only look at what is
    /// behind it as long as it is not there itself.
    pub fn expect(&mut self, area: Rect, pane: &Pane, scale: f64) {
        self.behind.look(area, pane, scale);
    }

    /// Draws the content on a piece of glass, and puts the window there.
    pub fn paint_glass<T>(
        &mut self,
        canvas: &Canvas,
        rect: Rect,
        scale: f64,
        pane: &Pane,
        draw: impl FnOnce(&Canvas) -> Result<T>,
    ) -> Result<T> {
        if !self.visible && !self.behind.knows(rect) {
            self.behind.look(rect, pane, scale);
        }
        let mut behind = std::mem::take(&mut self.behind);
        let seen = behind.through(rect, pane, scale);
        let margin = pane.margin(scale);
        self.margin = margin;
        self.glass = Some(Size { w: rect.w, h: rect.h });
        let whole = rect.inset(-margin);
        let result = self.paint(canvas, whole, scale, Rgba::default(), |canvas| {
            let small = scale as f32;
            let corner = margin as f32 / small;
            let (w, h) = (rect.w as f32 / small, rect.h as f32 / small);
            canvas.moved(corner, corner, || {
                pane.draw(canvas, Area::new(0.0, 0.0, w, h), seen, small);
                draw(canvas)
            })
        });
        self.behind = behind;
        result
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
        if self.kind == Kind::Opaque {
            self.surface = Some(surface);
            self.place(rect)?;
            self.present();
            return Ok(result);
        }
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
        // For Wine, a drawing that comes with an opacity keeps it for good.
        if self.opacity.get() != u8::MAX {
            self.set_opacity(self.opacity.get());
        }
        self.surface = Some(surface);
        Ok(result)
    }

    /// Draws a part of the content again. `part` starts from the corner of the window, and
    /// coordinates from the corner of `part`.
    pub fn paint_part(
        &self,
        canvas: &Canvas,
        part: Rect,
        scale: f64,
        background: Rgba,
        draw: impl FnOnce(&Canvas) -> Result<()>,
    ) -> Result<()> {
        let Some(surface) = &self.surface else { return Ok(()) };
        canvas.draw_part(surface, part, scale, background, draw)?;
        let size = SIZE { cx: surface.size().w, cy: surface.size().h };
        let (left, top) = (part.x, part.y);
        let changed = RECT { left, top, right: part.right(), bottom: part.bottom() };
        let update = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &size,
            hdcSrc: surface.dc(),
            pptSrc: &POINT::default(),
            pblend: &BLEND,
            dwFlags: ULW_ALPHA,
            prcDirty: &changed,
            ..Default::default()
        };
        // SAFETY: every pointer is valid during the call, and the bitmap has the size of the
        // window.
        unsafe { UpdateLayeredWindowIndirect(self.hwnd, &update).ok() }
    }

    /// Moves an opaque window.
    fn place(&mut self, rect: Rect) -> Result<()> {
        if self.rect != Some(rect) {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: no pointers involved.
            unsafe { SetWindowPos(self.hwnd, None, rect.x, rect.y, rect.w, rect.h, flags)? };
            self.rect = Some(rect);
        }
        Ok(())
    }

    /// Copies the drawing to an opaque window. The system forgets it while it is hidden.
    pub fn present(&self) {
        let Some(surface) = self.surface.as_ref().filter(|_| self.kind == Kind::Opaque) else {
            return;
        };
        let Size { w, h } = surface.size();
        // SAFETY: the window belongs to this thread, and its DC is released after use. The
        // bitmap has this size.
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            if let Err(e) = BitBlt(dc, 0, 0, w, h, Some(surface.dc()), 0, 0, SRCCOPY) {
                log::debug!("could not show a drawing: {e}");
            }
            ReleaseDC(Some(self.hwnd), dc);
        }
    }

    /// Lets a window get ready before anyone sees it.
    pub fn set_cloaked(&self, cloaked: bool) {
        self.set_flag(DWMWA_CLOAK, cloaked);
    }

    fn set_flag(&self, attribute: DWMWINDOWATTRIBUTE, on: bool) {
        let value = BOOL::from(on);
        let size = size_of::<BOOL>() as u32;
        // SAFETY: `value` is valid during the call, and has this size.
        let result = unsafe {
            DwmSetWindowAttribute(self.hwnd, attribute, std::ptr::from_ref(&value).cast(), size)
        };
        if let Err(e) = result {
            log::debug!("could not change {attribute:?} of a window: {e}");
        }
    }

    /// Changes the transparency of the whole window, from 0 (invisible) to 255.
    pub fn set_opacity(&self, opacity: u8) {
        self.opacity.set(opacity);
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
            if visible && matches!(self.kind, Kind::Border | Kind::Shadow | Kind::Title) {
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
