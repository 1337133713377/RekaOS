//! Draws with Direct2D and DirectWrite into bitmaps with transparency.
//!
//! In software, on purpose: what Reka shows is small or rarely changes, and there is no
//! device to lose when the graphics driver restarts. Shapes are drawn by `raster`, so they are
//! the same with every version of Windows.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;

use reka_core::config::{Color, Paint, Rgba};
use reka_core::glass::Shadow;
use reka_core::image::Image;
use reka_core::path::Path;
use reka_core::raster::{self, Drawing, Ink};
use reka_core::symbols::{self, Symbol};
use reka_core::{Rect, Size};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_numerics::{Matrix3x2, Vector2};

use super::letters::Writer;
pub use super::letters::{Align, Font, Text, Weight, OWN_FONT};
use crate::window;

/// Memory bitmap that both GDI and Direct2D can use.
pub struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *const u8,
    size: Size,
}

impl Surface {
    pub fn new(size: Size) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.w,
                // Negative: the first line is the top one.
                biHeight: -size.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a valid bitmap. Everything created here is released
        // on failure or on drop.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(window::last_error());
            }
            match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) => {
                    let previous = SelectObject(dc, bitmap.into());
                    Ok(Self { dc, bitmap, previous, bits: bits.cast(), size })
                }
                Err(e) => {
                    let _ = DeleteDC(dc);
                    Err(e)
                }
            }
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Lines from top to bottom, in premultiplied BGRA.
    pub fn pixels(&self) -> &[u8] {
        // SAFETY: the bitmap has exactly this size, and lives as long as `self`.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, (self.size.w * self.size.h * 4) as usize)
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: created in `new`, and nothing else uses them.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_pixels(rect: Rect, scale: f32) -> Self {
        let logical = |v: i32| v as f32 / scale;
        Self::new(logical(rect.x), logical(rect.y), logical(rect.w), logical(rect.h))
    }

    /// Without `by` on each side.
    pub fn inset(self, by: f32) -> Self {
        let (w, h) = ((self.w - 2.0 * by).max(0.0), (self.h - 2.0 * by).max(0.0));
        Self { x: self.x + by, y: self.y + by, w, h }
    }

    /// The same, somewhere else.
    pub fn offset(self, x: f32, y: f32) -> Self {
        Self { x: self.x + x, y: self.y + y, ..self }
    }

    /// A square of this side, in the middle.
    pub fn square(self, side: f32) -> Self {
        let (x, y) = (self.x + (self.w - side) / 2.0, self.y + (self.h - side) / 2.0);
        Self { x, y, w: side, h: side }
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn to_pixels(self, scale: f32) -> Rect {
        let pixel = |v: f32| (v * scale).round() as i32;
        let (x, y) = (pixel(self.x), pixel(self.y));
        Rect::new(x, y, pixel(self.right()) - x, pixel(self.bottom()) - y)
    }
}

impl From<Area> for D2D_RECT_F {
    fn from(a: Area) -> Self {
        Self { left: a.x, top: a.y, right: a.right(), bottom: a.bottom() }
    }
}

/// What a drawing of a symbol depends on: its kind, its side in parts of a pixel, its colors.
type Kind = (Symbol, u32, [u8; 8]);
/// A symbol that was drawn: where it is from the corner of its square, in pixels.
type Stamp = Option<(i32, i32, ID2D1Bitmap)>;

pub struct Canvas {
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    /// Opened for the first text. The borders of windows have none.
    writer: OnceCell<Writer>,
    /// A logical pixel is this large, and the corner is there.
    place: Cell<(f32, f32, f32)>,
    images: RefCell<Pictures>,
    symbols: RefCell<HashMap<Kind, Stamp>>,
    /// By radius, softness and opacity, in hundredths.
    shadows: RefCell<HashMap<[u32; 3], Rc<Shadow>>>,
}

/// Pictures that are likely to be drawn again, by content and size.
#[derive(Default)]
struct Pictures {
    known: HashMap<(u64, Size), (ID2D1Bitmap, u64)>,
    /// How much memory they take.
    bytes: usize,
    /// Goes up each time one of them is used.
    clock: u64,
}

fn bytes(size: Size) -> usize {
    size.w as usize * size.h as usize * 4
}

impl Pictures {
    /// Enough for the icons and the wallpaper of a large screen.
    const MOST: usize = 64 << 20;

    fn get(&mut self, key: &(u64, Size)) -> Option<ID2D1Bitmap> {
        self.clock += 1;
        let (bitmap, used) = self.known.get_mut(key)?;
        *used = self.clock;
        Some(bitmap.clone())
    }

    fn insert(&mut self, key: (u64, Size), bitmap: ID2D1Bitmap) {
        self.bytes += bytes(key.1);
        self.known.insert(key, (bitmap, self.clock));
        // Those that were not used for the longest time make room for the others.
        while self.bytes > Self::MOST && self.known.len() > 1 {
            let oldest = self.known.iter().min_by_key(|(_, (_, used))| *used);
            let Some(key) = oldest.map(|(key, _)| *key) else { break };
            self.known.remove(&key);
            self.bytes -= bytes(key.1);
        }
    }
}

impl Canvas {
    pub fn new() -> Result<Self> {
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            ..Default::default()
        };
        // SAFETY: the structures are fully initialized, and the target keeps its
        // factory alive.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&properties)?;
            // Subpixel rendering needs an opaque background.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            Ok(Self {
                target,
                brush,
                writer: OnceCell::new(),
                place: Cell::new((1.0, 0.0, 0.0)),
                images: RefCell::default(),
                symbols: RefCell::default(),
                shadows: RefCell::default(),
            })
        }
    }

    fn writer(&self) -> Result<&Writer> {
        if let Some(writer) = self.writer.get() {
            return Ok(writer);
        }
        let writer = Writer::new()?;
        if let Ok(rendering) = writer.rendering() {
            // SAFETY: no preconditions.
            unsafe { self.target.SetTextRenderingParams(&rendering) };
        }
        Ok(self.writer.get_or_init(|| writer))
    }

    /// Runs `draw` on a surface filled with one color. The surface may be larger than
    /// needed: coordinates start from its corner, in logical pixels.
    pub fn draw<T>(
        &self,
        surface: &Surface,
        scale: f64,
        background: Rgba,
        draw: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let Size { w, h } = surface.size;
        self.draw_part(surface, Rect::new(0, 0, w, h), scale, background, draw)
    }

    /// The same for a part of a surface, in pixels, and without a change to the rest.
    /// Coordinates start from the corner of this part.
    pub fn draw_part<T>(
        &self,
        surface: &Surface,
        part: Rect,
        scale: f64,
        background: Rgba,
        draw: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let Size { w, h } = surface.size;
        let bounds = RECT {
            left: part.x.clamp(0, w),
            top: part.y.clamp(0, h),
            right: part.right().clamp(0, w),
            bottom: part.bottom().clamp(0, h),
        };
        let dpi = 96.0 * scale as f32;
        self.place.set((scale as f32, 0.0, 0.0));
        // SAFETY: the target draws on the bitmap selected in the DC, which outlives this
        // call and contains `bounds`.
        unsafe {
            self.target.BindDC(surface.dc, &bounds)?;
            self.target.SetDpi(dpi, dpi);
            self.target.BeginDraw();
            self.target.Clear(Some(&color(background)));
        }
        let result = draw(self);
        // SAFETY: paired with `BeginDraw`, whatever happened in between.
        unsafe { self.target.EndDraw(None, None) }?;
        result
    }

    // ----- Texts -----

    /// Prepares a line of text. Texts come from anywhere: `None` for the ones that
    /// cannot be displayed, which are better left out than losing everything else.
    pub fn text(&self, text: &str, font: Font) -> Option<Text> {
        if text.is_empty() {
            return None;
        }
        self.writer().and_then(|writer| writer.text(text, font)).ok()
    }

    /// A character of the icon font of Windows.
    pub fn icon(&self, glyph: &str, size: f32) -> Option<Text> {
        self.text(glyph, Font { family: "", size, weight: Weight::Normal })
    }

    /// Colors a part of a text, given in characters of its UTF-16 form.
    pub fn tint(&self, text: &Text, start: u32, length: u32, tint: Color) -> Result<()> {
        // SAFETY: Direct2D uses the brushes it finds as drawing effects.
        let brush = unsafe { self.target.CreateSolidColorBrush(&color(tint.into()), None)? };
        text.color(start, length, &brush.cast()?)
    }

    /// Writes a text in the middle of the height of the area, cut if it is too long.
    pub fn write(&self, text: &Text, area: Area, align: Align, tint: impl Into<Rgba>) {
        let width = text.width.min(area.w).max(0.0);
        let x = match align {
            Align::Left => area.x,
            Align::Center => area.x + (area.w - width) / 2.0,
            Align::Right => area.right() - width,
        };
        // SAFETY: called between `BeginDraw` and `EndDraw`.
        unsafe {
            let layout = &text.layout;
            if layout.SetMaxWidth(width).and_then(|()| layout.SetMaxHeight(area.h)).is_err() {
                return;
            }
            self.brush.SetColor(&color(tint.into()));
            self.target.DrawTextLayout(
                Vector2 { x, y: area.y },
                layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    /// The same for a text that was not prepared.
    pub fn print(&self, text: &str, font: Font, area: Area, align: Align, tint: impl Into<Rgba>) {
        if let Some(text) = self.text(text, font) {
            self.write(&text, area, align, tint);
        }
    }

    // ----- Shapes: only inside `draw`, like everything below -----

    /// In pixels of the surface.
    fn to_pixels(&self, area: Area) -> Area {
        /// The same thing drawn from another corner must look exactly the same.
        const FINEST: f32 = 64.0;
        let round = |v: f32| (v * FINEST).round() / FINEST;
        let (zoom, x, y) = self.place.get();
        Area {
            x: round(area.x * zoom + x),
            y: round(area.y * zoom + y),
            w: round(area.w * zoom),
            h: round(area.h * zoom),
        }
    }

    /// `to` is in pixels of the surface, and `from` in those of the picture.
    fn copy(
        &self,
        bitmap: &ID2D1Bitmap,
        from: Option<Area>,
        to: Area,
        opacity: f32,
        sampling: D2D1_BITMAP_INTERPOLATION_MODE,
    ) {
        let (mut before, mut dpi, mut unused) = (Matrix3x2::identity(), 96.0, 0.0);
        let (from, to) = (from.map(D2D_RECT_F::from), D2D_RECT_F::from(to));
        let from = from.as_ref().map(std::ptr::from_ref);
        // SAFETY: called between `BeginDraw` and `EndDraw`, with valid structures. Everything
        // is put back afterwards.
        unsafe {
            self.target.GetTransform(&mut before);
            self.target.GetDpi(&mut dpi, &mut unused);
            // As if there was one real pixel in each logical one.
            let part = 96.0 / dpi;
            let place = Matrix3x2 { m11: part, m12: 0.0, m21: 0.0, m22: part, m31: 0.0, m32: 0.0 };
            self.target.SetTransform(&place);
            self.target.DrawBitmap(bitmap, Some(&to), opacity, sampling, from);
            self.target.SetTransform(&before);
        }
    }

    /// Draws a picture as it is, from a whole pixel.
    fn put(&self, bitmap: &ID2D1Bitmap, x: i32, y: i32) {
        // SAFETY: no preconditions.
        let size = unsafe { bitmap.GetPixelSize() };
        let to = Area::new(x as f32, y as f32, size.width as f32, size.height as f32);
        self.copy(bitmap, None, to, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR);
    }

    pub fn fill_path(&self, path: &Path, ink: &Ink) {
        let (zoom, x, y) = self.place.get();
        let Some(Drawing { x, y, image }) = raster::draw(path, (zoom, zoom), (x, y), ink) else {
            return;
        };
        match self.upload(&image) {
            Ok(bitmap) => self.put(&bitmap, x, y),
            Err(e) => log::debug!("could not draw a shape: {e}"),
        }
    }

    pub fn fill(&self, area: Area, radius: f32, tint: impl Into<Rgba>) {
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        if radius <= 0.0 {
            // SAFETY: called between `BeginDraw` and `EndDraw`.
            unsafe {
                self.brush.SetColor(&color(tint.into()));
                self.target.FillRectangle(&area.into(), &self.brush);
            }
            return;
        }
        let path = Path::rounded(area.x, area.y, area.w, area.h, radius);
        self.fill_path(&path, &Ink::plain(tint));
    }

    /// A line of the given width, inside the area.
    pub fn outline(&self, area: Area, radius: f32, width: f32, tint: impl Into<Rgba>) {
        let ink = Ink { even_odd: true, ..Ink::plain(tint) };
        self.fill_path(&frame(area, radius, width, Path::rounded), &ink);
    }

    /// The same, from one color to another across the whole area. The angle is in degrees:
    /// 0 goes to the right, 90 to the bottom.
    pub fn outline_gradient(
        &self,
        area: Area,
        radius: f32,
        width: f32,
        paint: Paint,
        angle: f32,
    ) -> Result<()> {
        let ink = Ink { paint, angle, even_odd: true };
        self.fill_path(&frame(area, radius, width, Path::rounded), &ink);
        Ok(())
    }

    /// Like [`fill`](Self::fill), with corners that turn smoothly.
    pub fn pebble(&self, area: Area, radius: f32, tint: impl Into<Rgba>) {
        self.shade(area, radius, &Ink::plain(tint));
    }

    /// The same, from one color to another.
    pub fn shade(&self, area: Area, radius: f32, ink: &Ink) {
        if area.w > 0.0 && area.h > 0.0 {
            self.fill_path(&Path::pebble(area.x, area.y, area.w, area.h, radius), ink);
        }
    }

    /// A line inside its edge.
    pub fn edge(&self, area: Area, radius: f32, width: f32, tint: impl Into<Rgba>) {
        let ink = Ink { even_odd: true, ..Ink::plain(tint) };
        self.fill_path(&frame(area, radius, width, Path::pebble), &ink);
    }

    /// Draws a symbol in the middle of an area, as large as possible.
    pub fn symbol(&self, symbol: Symbol, area: Area, tint: impl Into<Rgba>) {
        self.symbol_with(symbol, area, &Ink::plain(tint));
    }

    /// The same, from one color to another.
    pub fn symbol_with(&self, symbol: Symbol, area: Area, ink: &Ink) {
        /// Of the known ones, before starting over.
        const MOST: usize = 600;
        let place = self.to_pixels(area.square(area.w.min(area.h)));
        let Rgba { color: from, alpha: from_alpha } = ink.paint.from;
        let Rgba { color: to, alpha: to_alpha } = ink.paint.to;
        let colors = [from.r, from.g, from.b, from_alpha, to.r, to.g, to.b, to_alpha];
        let key = (symbol, (place.w * 16.0).round() as u32, colors);
        let known = self.symbols.borrow().get(&key).cloned();
        let stamp = known.unwrap_or_else(|| {
            let (path, even_odd) = symbol.shape();
            let zoom = place.w / symbols::SIDE;
            let ink = Ink { even_odd, ..*ink };
            let drawing = raster::draw(&path, (zoom, zoom), (0.0, 0.0), &ink);
            let stamp =
                drawing.and_then(|Drawing { x, y, image }| Some((x, y, self.upload(&image).ok()?)));
            let mut symbols = self.symbols.borrow_mut();
            if symbols.len() >= MOST {
                symbols.clear();
            }
            symbols.insert(key, stamp.clone());
            stamp
        });
        if let Some((x, y, bitmap)) = stamp {
            // On whole pixels, for it to always look the same.
            self.put(&bitmap, place.x.round() as i32 + x, place.y.round() as i32 + y);
        }
    }

    /// What `draw` draws is moved, in logical pixels.
    pub fn moved<T>(&self, x: f32, y: f32, draw: impl FnOnce() -> T) -> T {
        self.zoomed(1.0, x, y, draw)
    }

    /// The same, and it is that many times larger.
    pub fn zoomed<T>(&self, zoom: f32, x: f32, y: f32, draw: impl FnOnce() -> T) -> T {
        let place = self.place.get();
        let shown = Matrix3x2 { m11: zoom, m12: 0.0, m21: 0.0, m22: zoom, m31: x, m32: y };
        let mut before = Matrix3x2::identity();
        // SAFETY: `before` is writable, and it is put back afterwards.
        unsafe {
            self.target.GetTransform(&mut before);
            self.target.SetTransform(&(shown * before));
        }
        self.place.set((place.0 * zoom, place.1 + x * place.0, place.2 + y * place.0));
        let result = draw();
        self.place.set(place);
        // SAFETY: no preconditions.
        unsafe { self.target.SetTransform(&before) };
        result
    }

    /// Nothing that `draw` draws goes out of the area.
    pub fn clipped<T>(&self, area: Area, draw: impl FnOnce() -> T) -> T {
        // SAFETY: called between `BeginDraw` and `EndDraw`. What is pushed is popped.
        unsafe {
            self.target.PushAxisAlignedClip(&area.into(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let result = draw();
        // SAFETY: pushed just above.
        unsafe { self.target.PopAxisAlignedClip() };
        result
    }

    /// The shadow of a shape with round corners, in logical pixels like the rest.
    pub fn soft_shadow(&self, area: Area, radius: f32, sigma: f32, opacity: f32) {
        let scale = self.place.get().0;
        let (radius, sigma) = (radius * scale, sigma * scale);
        let key = [radius, sigma, opacity].map(|v| (v * 100.0).round() as u32);
        let known = self.shadows.borrow().get(&key).cloned();
        let shadow = known.unwrap_or_else(|| {
            let new = Rc::new(Shadow::new(radius, sigma, opacity));
            self.shadows.borrow_mut().insert(key, new.clone());
            new
        });
        let Ok(bitmap) = self.bitmap(&shadow.image, shadow.image.size()) else { return };
        // On whole pixels, for its parts to be next to each other.
        let area = self.to_pixels(area);
        let (x, y) = (area.x.round(), area.y.round());
        let whole = Area::new(x, y, area.right().round() - x, area.bottom().round() - y);
        let whole = whole.inset(-shadow.reach as f32);
        // Small shapes only have corners, which take what there is.
        let (corner, side) = (shadow.corner as f32, shadow.image.size().w as f32);
        let parts = |start: f32, length: f32| {
            let cut = corner.min((length / 2.0).floor());
            [
                (0.0, cut, start, cut),
                (corner, 1.0, start + cut, length - 2.0 * cut),
                (side - cut, cut, start + length - cut, cut),
            ]
        };
        for (top, height, y, h) in parts(whole.y, whole.h) {
            for (left, width, x, w) in parts(whole.x, whole.w) {
                if w > 0.0 && h > 0.0 {
                    let (from, to) = (Area::new(left, top, width, height), Area::new(x, y, w, h));
                    let sampling = D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR;
                    self.copy(&bitmap, Some(from), to, 1.0, sampling);
                }
            }
        }
    }

    // ----- Pictures -----

    /// Draws a picture over the whole area, with rounded corners.
    pub fn image(&self, image: &Image, area: Area, radius: f32) {
        self.faded_image(image, area, radius, 1.0);
    }

    /// The same, from 0 for an invisible picture to 1.
    pub fn faded_image(&self, image: &Image, area: Area, radius: f32, opacity: f32) {
        // On whole pixels, or it would be blurred.
        let place = self.to_pixels(area);
        let (x, y) = (place.x.round(), place.y.round());
        let (w, h) = (place.right().round() - x, place.bottom().round() - y);
        if w < 1.0 || h < 1.0 {
            return;
        }
        let size = Size { w: w as i32, h: h as i32 };
        let bitmap = if radius > 0.0 {
            self.rounded(image, size, radius * self.place.get().0)
        } else {
            self.bitmap(image, size)
        };
        let sampling = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
        match bitmap {
            Ok(bitmap) => self.copy(&bitmap, None, Area::new(x, y, w, h), opacity, sampling),
            Err(e) => log::debug!("could not draw a picture: {e}"),
        }
    }

    /// Draws a picture whose size changes all the time: quicker, and hardly less sharp.
    pub fn moving_image(&self, image: &Image, area: Area, opacity: f32) {
        let place = self.to_pixels(area);
        // Those that are up to twice as large are enough for any size.
        let mut size = image.size();
        while size.w as f32 >= 2.0 * place.w && size.w > 2 {
            size = Size { w: size.w / 2, h: size.h / 2 };
        }
        if let Ok(bitmap) = self.bitmap(image, size) {
            self.copy(&bitmap, None, place, opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
        }
    }

    /// The picture with round corners, in this size.
    fn rounded(&self, image: &Image, size: Size, radius: f32) -> Result<ID2D1Bitmap> {
        let key = (image.id() ^ u64::from(radius.to_bits()).rotate_left(32), size);
        self.known(key, || image.stretched(size).with_corners(radius))
    }

    /// The picture in this size, unless it is smaller.
    fn bitmap(&self, image: &Image, size: Size) -> Result<ID2D1Bitmap> {
        self.known((image.id(), size), || image.shrunk(size))
    }

    fn known(&self, key: (u64, Size), make: impl FnOnce() -> Image) -> Result<ID2D1Bitmap> {
        let mut images = self.images.borrow_mut();
        if let Some(bitmap) = images.get(&key) {
            return Ok(bitmap);
        }
        let bitmap = self.upload(&make())?;
        images.insert(key, bitmap.clone());
        Ok(bitmap)
    }

    /// Draws a picture as it is, from this corner, without remembering it: it is not likely to
    /// come back.
    pub fn passing_image(&self, image: &Image, x: f32, y: f32) {
        let corner = self.to_pixels(Area::new(x, y, 0.0, 0.0));
        match self.upload(image) {
            Ok(bitmap) => self.put(&bitmap, corner.x.round() as i32, corner.y.round() as i32),
            Err(e) => log::debug!("could not draw a picture: {e}"),
        }
    }

    fn upload(&self, image: &Image) -> Result<ID2D1Bitmap> {
        let Size { w, h } = image.size();
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let extent = D2D_SIZE_U { width: w as u32, height: h as u32 };
        let pixels = Some(image.pixels().as_ptr().cast());
        // SAFETY: the picture has exactly this size, and its pixels are copied.
        unsafe { self.target.CreateBitmap(extent, pixels, w as u32 * 4, &properties) }
    }
}

/// The part of the area that is close to its edge.
fn frame(area: Area, radius: f32, width: f32, shape: fn(f32, f32, f32, f32, f32) -> Path) -> Path {
    let inner = area.inset(width);
    shape(area.x, area.y, area.w.max(0.0), area.h.max(0.0), radius).and(shape(
        inner.x,
        inner.y,
        inner.w,
        inner.h,
        (radius - width).max(0.0),
    ))
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    let part = |v: u8| f32::from(v) / 255.0;
    D2D1_COLOR_F { r: part(c.color.r), g: part(c.color.g), b: part(c.color.b), a: part(c.alpha) }
}
