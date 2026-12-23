//! Draws with Direct2D and DirectWrite into bitmaps with transparency.
//!
//! In software, on purpose: what Reka shows is small or rarely changes, and there is no
//! device to lose when the graphics driver restarts.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use reka_core::config::{Color, Paint, Rgba};
use reka_core::image::Image;
use reka_core::{Rect, Size};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_BRUSH_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_numerics::{Matrix3x2, Vector2};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Normal,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font<'a> {
    pub family: &'a str,
    pub size: f32,
    pub weight: Weight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A line of text, measured and ready to be drawn.
pub struct Text {
    layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
}

pub struct Canvas {
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    /// Opened for the first text. The borders of windows have none.
    writer: OnceCell<Writer>,
    /// By picture and size.
    images: RefCell<HashMap<(u64, Size), ID2D1Bitmap>>,
}

/// What texts need.
struct Writer {
    factory: IDWriteFactory,
    icons: PCWSTR,
    /// By family, size in hundredths, and weight.
    formats: RefCell<HashMap<(String, u32, Weight), IDWriteTextFormat>>,
}

impl Writer {
    fn new() -> Result<Self> {
        // SAFETY: no preconditions.
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        // Windows 11, then Windows 10. The characters are the same.
        let fluent = w!("Segoe Fluent Icons");
        let icons = if has_font(&factory, fluent) { fluent } else { w!("Segoe MDL2 Assets") };
        Ok(Self { factory, icons, formats: RefCell::default() })
    }

    fn create_format(
        &self,
        family: impl windows::core::Param<PCWSTR>,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<IDWriteTextFormat> {
        // SAFETY: strings are null-terminated. An unknown family is replaced by the
        // system, as missing characters are.
        unsafe {
            let format = self.factory.CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let ellipsis = self.factory.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            format.SetTrimming(&trimming, &ellipsis)?;
            Ok(format)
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
            Ok(Self { target, brush, writer: OnceCell::new(), images: RefCell::default() })
        }
    }

    fn writer(&self) -> Result<&Writer> {
        if let Some(writer) = self.writer.get() {
            return Ok(writer);
        }
        let writer = Writer::new()?;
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
        let format = self.format(font.family, font.size, font.weight).ok()?;
        self.layout(text, &format).ok()
    }

    /// A character of the icon font of Windows.
    pub fn icon(&self, glyph: &str, size: f32) -> Option<Text> {
        if glyph.is_empty() {
            return None;
        }
        // An empty family stands for the icon font.
        let format = self.format("", size, Weight::Normal).ok()?;
        self.layout(glyph, &format).ok()
    }

    fn layout(&self, text: &str, format: &IDWriteTextFormat) -> Result<Text> {
        const UNLIMITED: f32 = 100_000.0;
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let factory = &self.writer()?.factory;
        // SAFETY: `metrics` is writable.
        let layout = unsafe {
            let layout = factory.CreateTextLayout(&text, format, UNLIMITED, UNLIMITED)?;
            layout.GetMetrics(&mut metrics)?;
            layout
        };
        // Rounded up, or rounding errors would cut texts that fit.
        let width = metrics.widthIncludingTrailingWhitespace.ceil() + 1.0;
        Ok(Text { layout, width, height: metrics.height })
    }

    /// Colors a part of a text, given in characters of its UTF-16 form.
    pub fn tint(&self, text: &Text, start: u32, length: u32, tint: Color) -> Result<()> {
        let range = DWRITE_TEXT_RANGE { startPosition: start, length };
        // SAFETY: Direct2D uses the brushes it finds as drawing effects. The layout
        // keeps this one alive.
        unsafe {
            let brush = self.target.CreateSolidColorBrush(&color(tint.into()), None)?;
            text.layout.SetDrawingEffect(&brush, range)
        }
    }

    fn format(&self, family: &str, size: f32, weight: Weight) -> Result<IDWriteTextFormat> {
        let key = (family.to_owned(), (size * 100.0).round() as u32, weight);
        let writer = self.writer()?;
        if let Some(format) = writer.formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        let weight = match weight {
            Weight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
            Weight::Bold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        };
        let format = if family.is_empty() {
            writer.create_format(writer.icons, size, weight)?
        } else {
            writer.create_format(&HSTRING::from(family), size, weight)?
        };
        writer.formats.borrow_mut().insert(key, format.clone());
        Ok(format)
    }

    // ----- Drawing: only inside `draw` -----

    pub fn fill(&self, area: Area, radius: f32, tint: impl Into<Rgba>) {
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        let rounded = D2D1_ROUNDED_RECT { rect: area.into(), radiusX: radius, radiusY: radius };
        // SAFETY: called between `BeginDraw` and `EndDraw`.
        unsafe {
            self.brush.SetColor(&color(tint.into()));
            self.target.FillRoundedRectangle(&rounded, &self.brush);
        }
    }

    /// A line of the given width, inside the area.
    pub fn outline(&self, area: Area, radius: f32, width: f32, tint: impl Into<Rgba>) {
        // Lines are drawn on both sides of the path.
        let area = area.inset(width / 2.0);
        let radius = (radius - width / 2.0).max(0.0);
        let rounded = D2D1_ROUNDED_RECT { rect: area.into(), radiusX: radius, radiusY: radius };
        // SAFETY: called between `BeginDraw` and `EndDraw`.
        unsafe {
            self.brush.SetColor(&color(tint.into()));
            self.target.DrawRoundedRectangle(&rounded, &self.brush, width, None);
        }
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
        // The colors reach the ends exactly in the corners.
        let (y, x) = angle.to_radians().sin_cos();
        let half = (area.w * x.abs() + area.h * y.abs()) / 2.0;
        let middle = Vector2 { x: area.x + area.w / 2.0, y: area.y + area.h / 2.0 };
        let end =
            |side: f32| Vector2 { x: middle.x + side * x * half, y: middle.y + side * y * half };
        let ends =
            D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: end(-1.0), endPoint: end(1.0) };
        let stops = [(0.0, paint.from), (1.0, paint.to)]
            .map(|(position, c)| D2D1_GRADIENT_STOP { position, color: color(c) });

        let area = area.inset(width / 2.0);
        let radius = (radius - width / 2.0).max(0.0);
        let rounded = D2D1_ROUNDED_RECT { rect: area.into(), radiusX: radius, radiusY: radius };
        // SAFETY: called between `BeginDraw` and `EndDraw`, with valid structures.
        unsafe {
            let stops = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let brush = self.target.CreateLinearGradientBrush(&ends, None, &stops)?;
            self.target.DrawRoundedRectangle(&rounded, &brush, width, None);
        }
        Ok(())
    }

    /// Draws a picture over the whole area, with rounded corners.
    pub fn image(&self, image: &Image, area: Area, radius: f32) {
        self.faded_image(image, area, radius, 1.0);
    }

    /// The same, from 0 for an invisible picture to 1.
    pub fn faded_image(&self, image: &Image, area: Area, radius: f32, opacity: f32) {
        if let Err(e) = self.try_image(image, area, radius, opacity) {
            log::debug!("could not draw a picture: {e}");
        }
    }

    fn try_image(&self, image: &Image, area: Area, radius: f32, opacity: f32) -> Result<()> {
        let (mut dpi, mut unused) = (0.0, 0.0);
        // SAFETY: both outputs are writable.
        unsafe { self.target.GetDpi(&mut dpi, &mut unused) };
        // On whole pixels, or it would be blurred.
        let scale = dpi / 96.0;
        let snap = |v: f32| (v * scale).round() / scale;
        let area = Area { x: snap(area.x), y: snap(area.y), w: snap(area.w), h: snap(area.h) };
        let pixels = area.to_pixels(scale);
        if pixels.w <= 0 || pixels.h <= 0 {
            return Ok(());
        }

        let bitmap = self.bitmap(image, Size { w: pixels.w, h: pixels.h })?;
        let rounded = D2D1_ROUNDED_RECT { rect: area.into(), radiusX: radius, radiusY: radius };
        // SAFETY: called between `BeginDraw` and `EndDraw`, with valid structures.
        unsafe {
            let size = bitmap.GetSize();
            let place = Matrix3x2 {
                m11: area.w / size.width,
                m12: 0.0,
                m21: 0.0,
                m22: area.h / size.height,
                m31: area.x,
                m32: area.y,
            };
            let sampling = D2D1_BITMAP_BRUSH_PROPERTIES {
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                ..Default::default()
            };
            let look = D2D1_BRUSH_PROPERTIES { opacity, transform: place };
            let brush = self.target.CreateBitmapBrush(&bitmap, Some(&sampling), Some(&look))?;
            self.target.FillRoundedRectangle(&rounded, &brush);
        }
        Ok(())
    }

    /// The picture for this target, in the given size unless it is smaller.
    fn bitmap(&self, image: &Image, size: Size) -> Result<ID2D1Bitmap> {
        const MOST: usize = 200;
        let key = (image.id(), size);
        let mut images = self.images.borrow_mut();
        if let Some(bitmap) = images.get(&key) {
            return Ok(bitmap.clone());
        }
        let small = image.shrunk(size);
        let Size { w, h } = small.size();
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let extent = D2D_SIZE_U { width: w as u32, height: h as u32 };
        let pixels = small.pixels().as_ptr().cast();
        // SAFETY: `small` has exactly this size, and its pixels are copied.
        let bitmap =
            unsafe { self.target.CreateBitmap(extent, Some(pixels), w as u32 * 4, &properties)? };
        if images.len() >= MOST {
            images.clear();
        }
        images.insert(key, bitmap.clone());
        Ok(bitmap)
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
}

fn has_font(write: &IDWriteFactory, name: PCWSTR) -> bool {
    let mut fonts = None;
    let (mut index, mut exists) = Default::default();
    // SAFETY: the name is null-terminated, and every output is writable.
    unsafe {
        write.GetSystemFontCollection(&mut fonts, false).is_ok()
            && fonts.is_some_and(|f| f.FindFamilyName(name, &mut index, &mut exists).is_ok())
            && exists.as_bool()
    }
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    let part = |v: u8| f32::from(v) / 255.0;
    D2D1_COLOR_F { r: part(c.color.r), g: part(c.color.g), b: part(c.color.b), a: part(c.alpha) }
}
