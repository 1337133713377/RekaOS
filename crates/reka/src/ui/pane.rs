//! What panels are made of: a piece of glass with a bright edge, over a soft shadow.

use reka_core::config::Color;
use reka_core::glass::{cut, Backdrop, Cut, Glass, Rim};
use reka_core::image::Image;
use reka_core::theme::Palette;
use reka_core::{Point, Rect, Size};
use windows::core::Result;
use windows::Win32::Graphics::Gdi::{BitBlt, GetDC, ReleaseDC, SRCCOPY};

use super::canvas::{Area, Canvas, Surface};
use crate::window;

const BLACK: Color = Color { r: 0, g: 0, b: 0 };

/// How thick a panel looks. Words need more than icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matter {
    /// For lists of words.
    Menu,
    /// For what has several parts.
    Panel,
    /// Behind icons: what is behind stays visible.
    Dock,
    /// A tile on a panel, that has no shadow.
    Tile,
}

/// Lengths are in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    pub radius: f32,
    glass: Glass,
    rim: Rim,
    /// Standard deviation, opacity, and how far down it goes.
    shadow: (f32, f32, f32),
}

impl Pane {
    pub fn new(matter: Matter, radius: f32, theme: &Palette) -> Self {
        let is_light = theme.is_light();
        let veil = match (matter, is_light) {
            (Matter::Menu, true) => 0.74,
            (Matter::Menu, false) => 0.76,
            (Matter::Panel | Matter::Tile, true) => 0.62,
            (Matter::Panel | Matter::Tile, false) => 0.58,
            (Matter::Dock, true) => 0.34,
            (Matter::Dock, false) => 0.26,
        };
        let part = |v: f32| (v * 255.0).round() as u8;
        let (blur, bezel, bend) = match matter {
            Matter::Dock => (7.0, 18.0, 30.0),
            _ => (22.0, 14.0, 18.0),
        };
        // What is behind must not be as bright as the words in front of it, nor as dark.
        let range = match (matter, is_light) {
            (Matter::Dock, true) => (45.0, 255.0),
            (Matter::Dock, false) => (0.0, 215.0),
            (_, true) => (120.0, 255.0),
            (_, false) => (0.0, 140.0),
        };
        let shine = if is_light { (0.95, 0.55) } else { (0.42, 0.22) };
        let shadow = match matter {
            Matter::Tile => (0.0, 0.0, 0.0),
            Matter::Dock => (10.0, if is_light { 0.18 } else { 0.32 }, 3.0),
            Matter::Menu => (12.0, if is_light { 0.22 } else { 0.42 }, 6.0),
            Matter::Panel => (20.0, if is_light { 0.26 } else { 0.50 }, 10.0),
        };
        let tint = theme.surface.alpha(part(veil));
        let line = BLACK.alpha(part(if is_light { 0.14 } else { 0.45 }));
        Self {
            radius,
            glass: Glass { blur, saturation: 1.7, range, tint, bezel, bend, radius },
            rim: Rim { shine, width: 1.0, line: (line, 0.5) },
            shadow,
        }
    }

    /// Room to keep around it, in pixels.
    pub fn margin(&self, scale: f64) -> i32 {
        let (sigma, _, down) = self.shadow;
        ((f64::from(sigma) * 2.6 + f64::from(down)) * scale).ceil() as i32 + 2
    }

    /// How blurred what is behind it is, in pixels.
    pub fn blur(&self, scale: f64) -> f32 {
        self.glass.blur * scale as f32
    }

    /// Cuts the glass, in pixels.
    fn cut(&self, behind: Option<(&Backdrop, Point)>, size: Size, scale: f32) -> Cut {
        let Glass { blur, saturation, range, tint, bezel, bend, radius } = self.glass;
        let glass = Glass {
            blur: blur * scale,
            saturation,
            range,
            // Alone, it must not let anything through.
            tint: if behind.is_some() { tint } else { tint.color.into() },
            bezel: bezel * scale,
            bend: bend * scale,
            radius: radius * scale,
        };
        let Rim { shine, width, line: (line, thickness) } = self.rim;
        // At least one pixel, or they would hardly be visible.
        let rim = Rim {
            shine,
            width: (width * scale).max(1.0),
            line: (line, (thickness * scale).max(1.0)),
        };
        cut(behind, size, &glass, &rim)
    }

    /// Draws its shadow and the glass, in logical pixels.
    pub fn draw(&self, canvas: &Canvas, area: Area, cut: &Cut, scale: f32) {
        let (sigma, opacity, down) = self.shadow;
        if opacity > 0.0 {
            canvas.soft_shadow(area.offset(0.0, down), self.radius, sigma, opacity);
        }
        let around = cut.around as f32 / scale;
        canvas.passing_image(&cut.image, area.x - around, area.y - around);
    }
}

/// What is behind a panel, and how it looks through it.
#[derive(Default)]
pub struct Behind {
    /// The part of the screen that is known, prepared for a blur.
    known: Option<(Rect, Backdrop)>,
    /// The last result.
    seen: Option<(Rect, f64, Pane, Cut)>,
}

impl Behind {
    /// Looks at the screen, for panels that are inside this part of it.
    pub fn look(&mut self, area: Rect, pane: &Pane, scale: f64) {
        let blur = pane.blur(scale);
        // Colors come from a little further too.
        let area = area.inset(-(blur * 1.5) as i32);
        match capture(area) {
            Ok(image) => self.show(area, &image, blur),
            Err(e) => log::debug!("could not see what is behind a panel: {e}"),
        }
    }

    /// Tells what a part of the screen looks like. The picture can be smaller.
    pub fn show(&mut self, area: Rect, image: &Image, blur: f32) {
        let size = Size { w: area.w, h: area.h };
        self.known = Some((area, Backdrop::new(image, size, blur)));
        self.seen = None;
    }

    pub fn knows(&self, area: Rect) -> bool {
        self.known.as_ref().is_some_and(|(known, _)| known.contains_rect(&area))
    }

    /// A panel that covers this part of the screen.
    pub fn through(&mut self, rect: Rect, pane: &Pane, scale: f64) -> &Cut {
        let is_same = |(r, s, p, _): &(Rect, f64, Pane, Cut)| (*r, *s, *p) == (rect, scale, *pane);
        if !self.seen.as_ref().is_some_and(is_same) {
            self.seen = None;
        }
        let (known, size) = (&self.known, Size { w: rect.w, h: rect.h });
        let new = || {
            let behind = known.as_ref().map(|(area, backdrop)| {
                (backdrop, Point { x: rect.x - area.x, y: rect.y - area.y })
            });
            (rect, scale, *pane, pane.cut(behind, size, scale as f32))
        };
        &self.seen.get_or_insert_with(new).3
    }

    /// The average color of a part of the screen.
    pub fn color(&self, rect: Rect) -> Option<Color> {
        let (area, backdrop) = self.known.as_ref()?;
        Some(backdrop.color(Rect { x: rect.x - area.x, y: rect.y - area.y, ..rect }))
    }
}

/// Copies what is on the screen.
pub fn capture(area: Rect) -> Result<Image> {
    let size = Size { w: area.w.max(1), h: area.h.max(1) };
    let surface = Surface::new(size)?;
    // SAFETY: the DC is released after its use, and the bitmap has this size.
    unsafe {
        let screen = GetDC(None);
        let copied =
            BitBlt(surface.dc(), 0, 0, size.w, size.h, Some(screen), area.x, area.y, SRCCOPY);
        ReleaseDC(None, screen);
        copied?;
    }
    let mut pixels = surface.pixels().to_vec();
    // The screen has no transparency.
    pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
    Image::new(size, pixels).ok_or_else(window::last_error)
}
