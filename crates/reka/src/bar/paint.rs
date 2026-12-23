//! Draws the bar with Direct2D and DirectWrite into a bitmap with transparency.
//!
//! In software, on purpose: the bar is small and rarely changes, and there is no
//! device to lose when the graphics driver restarts.

use std::ffi::c_void;
use std::mem::size_of;

use reka_core::bar::{arrange, BarOptions, Cell, Edge, Group, Highlight, Icon, Module, Tone, Wish};
use reka_core::config::Color;
use reka_core::theme::readable;
use reka_core::{Rect, Size};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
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
use windows_numerics::Vector2;

use crate::window;

/// Around and between the boxes of the modules.
const MARGIN: f32 = 8.0;
const GAP: f32 = 6.0;
/// Inside a box, before the first cell and after the last one.
const BOX_PADDING: f32 = 4.0;
const CELL_PADDING: f32 = 7.0;
const ICON_GAP: f32 = 6.0;
const RADIUS: f32 = 10.0;
/// Between a highlighted cell and the edge of its box.
const INSET: f32 = 4.0;
/// Longest and shortest text of the modules that can be cut.
const LONGEST_TEXT: f32 = 380.0;
const SHORTEST_TEXT: f32 = 60.0;

/// Where a cell was drawn, in pixels from the corner of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub group: usize,
    pub cell: usize,
    pub rect: Rect,
}

/// The groups of the three sections, flattened, and where each section ends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Content {
    pub groups: Vec<Group>,
    pub left_end: usize,
    pub center_end: usize,
}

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

pub struct Painter {
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    fonts: Option<Fonts>,
}

struct Fonts {
    family: String,
    size: f32,
    text: IDWriteTextFormat,
    icons: IDWriteTextFormat,
}

/// A cell with its text measured.
struct Measured {
    icon: Option<(IDWriteTextLayout, f32)>,
    text: Option<(IDWriteTextLayout, f32)>,
    width: f32,
}

impl Painter {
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
            let write = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self { target, brush, write, fonts: None })
        }
    }

    /// Draws the whole bar, and returns where each cell is.
    pub fn draw(
        &mut self,
        surface: &Surface,
        scale: f64,
        content: &Content,
        hovered: Option<(usize, usize)>,
        options: &BarOptions,
    ) -> Result<Vec<Hit>> {
        self.load_fonts(options)?;
        let scale = scale as f32;
        let Size { w, h } = surface.size;
        let (width, height) = (w as f32 / scale, h as f32 / scale);

        let measured = content
            .groups
            .iter()
            .map(|g| g.cells.iter().map(|c| self.measure(c, options)).collect())
            .collect::<Result<Vec<Vec<Measured>>>>()?;
        let wishes: Vec<Wish> = content.groups.iter().zip(&measured).map(wish).collect();
        let (left, rest) = wishes.split_at(content.left_end);
        let (center, right) = rest.split_at(content.center_end - content.left_end);
        let spans = arrange((width - 2.0 * MARGIN).max(0.0), GAP, [left, center, right]);

        // Floating boxes keep away from the edge of the screen, and rely on the gaps
        // of the layout on the other side. On a visible bar, they are centered.
        let margin = MARGIN.min(height / 5.0);
        let (top, box_height) = match (options.colors.background.alpha, options.position) {
            (0, Edge::Top) => (margin, height - margin),
            (0, Edge::Bottom) => (0.0, height - margin),
            _ => (margin / 2.0, height - margin),
        };

        let bounds = RECT { left: 0, top: 0, right: w, bottom: h };
        // SAFETY: the target draws on the bitmap selected in `dc`, which outlives this
        // call and is at least as large as `bounds`.
        unsafe {
            self.target.BindDC(surface.dc, &bounds)?;
            self.target.SetDpi(96.0 * scale, 96.0 * scale);
            self.target.BeginDraw();
            let background =
                color(options.colors.background.color, options.colors.background.alpha);
            self.target.Clear(Some(&background));
        }
        let snap = |v: f32| (v * scale).round() / scale;
        let mut hits = Vec::new();
        let mut result = Ok(());
        for (index, span) in spans.into_iter().flatten().enumerate() {
            let Some(span) = span else { continue };
            let x = snap(MARGIN + span.x);
            let area = Area { x, y: snap(top), w: snap(span.w), h: snap(box_height) };
            let drawn = self.draw_group(
                &content.groups[index],
                &measured[index],
                area,
                hovered.filter(|(group, _)| *group == index).map(|(_, cell)| cell),
                options,
            );
            match drawn {
                Ok(cells) => hits.extend(cells.into_iter().enumerate().map(|(cell, area)| Hit {
                    group: index,
                    cell,
                    rect: area.to_pixels(scale),
                })),
                Err(e) => result = Err(e),
            }
        }
        // SAFETY: paired with `BeginDraw`, whatever happened in between.
        unsafe { self.target.EndDraw(None, None) }?;
        result.map(|()| hits)
    }

    fn load_fonts(&mut self, options: &BarOptions) -> Result<()> {
        let (family, size) = (&options.font, options.font_size);
        if self.fonts.as_ref().is_some_and(|f| f.family == *family && f.size == size) {
            return Ok(());
        }
        let icons = if self.has_font(w!("Segoe Fluent Icons")) {
            w!("Segoe Fluent Icons")
        } else {
            w!("Segoe MDL2 Assets")
        };
        self.fonts = Some(Fonts {
            text: self.format(&HSTRING::from(family), size, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            icons: self.format(icons, size * 1.1, DWRITE_FONT_WEIGHT_NORMAL)?,
            family: family.clone(),
            size,
        });
        Ok(())
    }

    fn has_font(&self, name: PCWSTR) -> bool {
        let mut fonts = None;
        let (mut index, mut exists) = Default::default();
        // SAFETY: the name is null-terminated, and every output is writable.
        unsafe {
            self.write.GetSystemFontCollection(&mut fonts, false).is_ok()
                && fonts.is_some_and(|f| f.FindFamilyName(name, &mut index, &mut exists).is_ok())
                && exists.as_bool()
        }
    }

    fn format(
        &self,
        family: impl windows::core::Param<PCWSTR>,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<IDWriteTextFormat> {
        // SAFETY: strings are null-terminated. An unknown family is replaced by the
        // system, as missing characters are.
        unsafe {
            let format = self.write.CreateTextFormat(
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
            let ellipsis = self.write.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            format.SetTrimming(&trimming, &ellipsis)?;
            Ok(format)
        }
    }

    fn layout(&self, text: &str, format: &IDWriteTextFormat) -> Result<(IDWriteTextLayout, f32)> {
        const UNLIMITED: f32 = 100_000.0;
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `metrics` is writable.
        let layout = unsafe {
            let layout = self.write.CreateTextLayout(&text, format, UNLIMITED, UNLIMITED)?;
            layout.GetMetrics(&mut metrics)?;
            layout
        };
        // Rounded up, or rounding errors would cut texts that fit.
        Ok((layout, metrics.widthIncludingTrailingWhitespace.ceil() + 1.0))
    }

    /// Texts come from anywhere: one that cannot be displayed is left out, rather than
    /// losing the whole bar.
    fn measure(&self, cell: &Cell, options: &BarOptions) -> Result<Measured> {
        let Some(fonts) = &self.fonts else { return Err(windows::core::Error::empty()) };
        let icon = cell.icon.and_then(|(icon, _)| self.layout(glyph(icon), &fonts.icons).ok());
        let whole: String = cell.text.iter().map(|(text, _)| text.as_str()).collect();
        let text = if whole.is_empty() { None } else { self.layout(&whole, &fonts.text).ok() };
        if let Some((layout, _)) = &text {
            let mut start = 0;
            for (text, tone) in &cell.text {
                let length = text.encode_utf16().count() as u32;
                let tint = tone_color(*tone, cell.highlight, options);
                // SAFETY: Direct2D uses the brushes it finds as drawing effects. The
                // layout keeps this one alive.
                unsafe {
                    let brush = self.target.CreateSolidColorBrush(&color(tint, 255), None)?;
                    let range = DWRITE_TEXT_RANGE { startPosition: start, length };
                    layout.SetDrawingEffect(&brush, range)?;
                }
                start += length;
            }
        }
        let width = |part: &Option<(_, f32)>| part.as_ref().map_or(0.0, |(_, w)| *w);
        let gap = if icon.is_some() && text.is_some() { ICON_GAP } else { 0.0 };
        let width = 2.0 * CELL_PADDING + width(&icon) + gap + width(&text);
        Ok(Measured { icon, text, width })
    }

    fn draw_group(
        &self,
        group: &Group,
        cells: &[Measured],
        area: Area,
        hovered: Option<usize>,
        options: &BarOptions,
    ) -> Result<Vec<Area>> {
        let back = options.colors.module_background;
        self.fill(area, RADIUS, back.color, back.alpha);

        // Whatever is missing or left goes to the last cell.
        let mut x = area.x + BOX_PADDING;
        let end = area.x + area.w - BOX_PADDING;
        let mut areas = Vec::with_capacity(cells.len());
        for (index, (cell, measured)) in group.cells.iter().zip(cells).enumerate() {
            let last = index + 1 == cells.len();
            let w = if last { (end - x).max(0.0) } else { measured.width.min((end - x).max(0.0)) };
            let cell_area = Area { x, w, ..area };
            let inner = Area { x: x + 1.0, y: area.y + INSET, w: w - 2.0, h: area.h - 2.0 * INSET };
            match cell.highlight {
                Highlight::Strong => self.fill(inner, RADIUS - INSET, options.colors.accent, 255),
                Highlight::Soft => self.fill(inner, RADIUS - INSET, options.colors.muted, 80),
                Highlight::None if hovered == Some(index) && cell.click.is_some() => {
                    self.fill(inner, RADIUS - INSET, options.colors.foreground, 32);
                }
                Highlight::None => {}
            }

            let content = measured.width - 2.0 * CELL_PADDING;
            let mut at = x + CELL_PADDING.max((w - content) / 2.0);
            if let (Some((layout, width)), Some((_, tone))) = (&measured.icon, cell.icon) {
                let tint = tone_color(tone, cell.highlight, options);
                self.text(layout, at, *width, area, tint)?;
                at += width + ICON_GAP;
            }
            if let Some((layout, width)) = &measured.text {
                let room = (x + w - CELL_PADDING - at).max(0.0);
                self.text(layout, at, width.min(room), area, options.colors.foreground)?;
            }
            areas.push(cell_area);
            x += w;
        }
        Ok(areas)
    }

    fn fill(&self, area: Area, radius: f32, tint: Color, alpha: u8) {
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        let rounded = D2D1_ROUNDED_RECT { rect: area.into(), radiusX: radius, radiusY: radius };
        // SAFETY: called between `BeginDraw` and `EndDraw`.
        unsafe {
            self.brush.SetColor(&color(tint, alpha));
            self.target.FillRoundedRectangle(&rounded, &self.brush);
        }
    }

    fn text(
        &self,
        layout: &IDWriteTextLayout,
        x: f32,
        width: f32,
        area: Area,
        tint: Color,
    ) -> Result<()> {
        // SAFETY: called between `BeginDraw` and `EndDraw`.
        unsafe {
            layout.SetMaxWidth(width)?;
            layout.SetMaxHeight(area.h)?;
            self.brush.SetColor(&color(tint, 255));
            self.target.DrawTextLayout(
                Vector2 { x, y: area.y },
                layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        Ok(())
    }
}

/// In logical pixels.
#[derive(Clone, Copy)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn to_pixels(self, scale: f32) -> Rect {
        let pixel = |v: f32| (v * scale).round() as i32;
        let (x, y) = (pixel(self.x), pixel(self.y));
        Rect::new(x, y, pixel(self.x + self.w) - x, pixel(self.y + self.h) - y)
    }
}

impl From<Area> for D2D_RECT_F {
    fn from(a: Area) -> Self {
        Self { left: a.x, top: a.y, right: a.x + a.w, bottom: a.y + a.h }
    }
}

fn wish((group, cells): (&Group, &Vec<Measured>)) -> Wish {
    let mut ideal = 2.0 * BOX_PADDING + cells.iter().map(|c| c.width).sum::<f32>();
    let text = cells.last().and_then(|c| c.text.as_ref()).map_or(0.0, |(_, width)| *width);
    if !group.elastic {
        return Wish { ideal, least: ideal };
    }
    let fixed = ideal - text;
    ideal = fixed + text.min(LONGEST_TEXT);
    Wish { ideal, least: fixed + text.min(SHORTEST_TEXT) }
}

fn color(c: Color, alpha: u8) -> D2D1_COLOR_F {
    let part = |v: u8| f32::from(v) / 255.0;
    D2D1_COLOR_F { r: part(c.r), g: part(c.g), b: part(c.b), a: part(alpha) }
}

fn tone_color(tone: Tone, highlight: Highlight, options: &BarOptions) -> Color {
    match (tone, highlight) {
        (_, Highlight::Strong) => {
            let colors = &options.colors;
            readable(colors.accent, colors.module_background.color, colors.foreground)
        }
        (Tone::Normal, _) => options.colors.foreground,
        (Tone::Muted, _) => options.colors.muted,
        (Tone::Warning, _) => options.colors.warning,
    }
}

/// Characters shared by Segoe Fluent Icons and Segoe MDL2 Assets.
fn glyph(icon: Icon) -> &'static str {
    const VOLUMES: [&str; 4] = ["\u{e992}", "\u{e993}", "\u{e994}", "\u{e995}"];
    const WIFI: [&str; 4] = ["\u{e872}", "\u{e873}", "\u{e874}", "\u{e701}"];
    const BATTERIES: [&str; 11] = [
        "\u{e850}", "\u{e851}", "\u{e852}", "\u{e853}", "\u{e854}", "\u{e855}", "\u{e856}",
        "\u{e857}", "\u{e858}", "\u{e859}", "\u{e83f}",
    ];
    const CHARGING: [&str; 11] = [
        "\u{e85a}", "\u{e85b}", "\u{e85c}", "\u{e85d}", "\u{e85e}", "\u{e85f}", "\u{e860}",
        "\u{e861}", "\u{e862}", "\u{e83e}", "\u{ea93}",
    ];
    let level = |list: &'static [&'static str], n: u8| list[usize::from(n).min(list.len() - 1)];
    match icon {
        Icon::Previous => "\u{e892}",
        Icon::Play => "\u{e768}",
        Icon::Pause => "\u{e769}",
        Icon::Next => "\u{e893}",
        Icon::Volume(n) => level(&VOLUMES, n),
        Icon::Mute => "\u{e74f}",
        Icon::Wifi(n) => level(&WIFI, n),
        Icon::Ethernet => "\u{e839}",
        Icon::Cellular => "\u{ec3b}",
        Icon::Offline => "\u{f384}",
        Icon::Battery(n) => level(&BATTERIES, n),
        Icon::Charging(n) => level(&CHARGING, n),
    }
}

/// Every module of the options that has something to show.
pub fn collect(options: &BarOptions, show: impl Fn(Module) -> Option<Group>) -> Content {
    let section = |modules: &[Module]| modules.iter().filter_map(|m| show(*m)).collect::<Vec<_>>();
    let mut groups = section(&options.left);
    let left_end = groups.len();
    groups.extend(section(&options.center));
    let center_end = groups.len();
    groups.extend(section(&options.right));
    Content { groups, left_end, center_end }
}
