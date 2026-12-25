//! What windows wear: a title bar with three round buttons, and a large shadow.

use serde::Deserialize;

use crate::config::Color;
use crate::geometry::{Rect, Size};
use crate::glass::Shadow;
use crate::image::Image;
use crate::path::Path;
use crate::raster::{self, Ink};
use crate::ring::Ring;
use crate::theme::{contrast, Palette};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct FrameOptions {
    /// Whether windows have our title bar, in the place of theirs.
    pub title_bars: bool,
    pub shadows: bool,
}

impl Default for FrameOptions {
    fn default() -> Self {
        Self { title_bars: true, shadows: true }
    }
}

/// Of a title bar over an application that has its own way to draw them, in logical pixels.
pub const HEIGHT: f32 = 28.0;

// ----- The three buttons -----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Light {
    Close,
    Minimize,
    Zoom,
}

/// Their size, the distance between them, and before the first one.
const SIDE: f32 = 12.0;
const GAP: f32 = 8.0;
const LEFT: f32 = 10.0;

impl Light {
    pub const ALL: [Self; 3] = [Self::Close, Self::Minimize, Self::Zoom];

    /// Its corner and its side, in a bar of this height.
    pub fn place(self, height: f32) -> (f32, f32, f32) {
        let n = match self {
            Self::Close => 0.0,
            Self::Minimize => 1.0,
            Self::Zoom => 2.0,
        };
        (LEFT + n * (SIDE + GAP), (height - SIDE) / 2.0, SIDE)
    }

    /// The one at a point, which can be a little outside.
    pub fn at(x: f32, y: f32, height: f32) -> Option<Self> {
        let is_there = |light: &Self| {
            let (left, top, side) = light.place(height);
            let margin = GAP / 2.0;
            (left - margin..left + side + margin).contains(&x)
                && (top - margin..top + side + margin).contains(&y)
        };
        Self::ALL.into_iter().find(is_there)
    }

    /// Its color, then the ones of its edge and of its symbol.
    pub const fn colors(self) -> [Color; 3] {
        match self {
            Self::Close => [rgb(0xff5f57), rgb(0xe0443e), rgb(0x4d0000)],
            Self::Minimize => [rgb(0xfebc2e), rgb(0xdea123), rgb(0x5f3b00)],
            Self::Zoom => [rgb(0x28c840), rgb(0x1aab29), rgb(0x003d00)],
        }
    }
}

/// Where the last of them ends: the title stays away from there.
pub const LIGHTS_END: f32 = LEFT + 3.0 * SIDE + 2.0 * GAP;

const fn rgb(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    Color { r, g, b }
}

// ----- Colors -----

fn mix(a: Color, b: Color, part: f32) -> Color {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
    Color { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b) }
}

/// Of a title bar that does not have to look like its application.
pub fn tint(theme: &Palette, is_active: bool) -> Color {
    match (theme.is_light(), is_active) {
        (_, false) => theme.surface,
        (true, true) => mix(theme.surface, theme.base, 0.62),
        (false, true) => mix(theme.surface, theme.overlay, 0.32),
    }
}

/// Of the edge of a window.
pub fn edge(theme: &Palette) -> Color {
    if theme.is_light() {
        rgb(0xb9b9be)
    } else {
        rgb(0x4b4b50)
    }
}

/// Of what is written on it.
pub fn ink(tint: Color) -> Color {
    let (black, white) = (rgb(0), rgb(0xffffff));
    if contrast(white, tint) >= 3.0 {
        white
    } else {
        black
    }
}

/// The color that a picture has the most, for the bar to go on with it. Small differences do
/// not count.
pub fn main_color(image: &Image) -> Option<Color> {
    let mut found: Vec<(u32, [u32; 3], u32)> = Vec::new();
    for pixel in image.pixels().chunks_exact(4) {
        let [b, g, r] = [pixel[0], pixel[1], pixel[2]].map(u32::from);
        let key = (r >> 3) << 10 | (g >> 3) << 5 | b >> 3;
        match found.iter_mut().find(|(known, ..)| *known == key) {
            Some((_, sums, count)) => {
                *sums = [sums[0] + r, sums[1] + g, sums[2] + b];
                *count += 1;
            }
            None => found.push((key, [r, g, b], 1)),
        }
    }
    let (_, sums, count) = found.into_iter().max_by_key(|(.., count)| *count)?;
    let [r, g, b] = sums.map(|sum| (sum / count) as u8);
    Some(Color { r, g, b })
}

// ----- Shadow -----

/// A shadow around a window, in pixels. It is drawn on four strips, which cost little to move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Halo {
    /// Of the corners of the window.
    pub radius: i32,
    /// Standard deviation.
    pub sigma: f32,
    pub opacity: f32,
    /// How far down it goes.
    pub down: i32,
    /// Thickness of the dark line right around the window.
    pub line: i32,
    /// Hides the line that the system draws on the edge of the window itself.
    pub cover: Option<Color>,
}

/// Opacity of this line, from 0 to 255.
const LINE: u32 = 72;

impl Halo {
    /// Windows without the focus are lower.
    pub fn new(is_active: bool, radius: i32, scale: f64) -> Self {
        let scale = scale as f32;
        let (sigma, opacity, down) = if is_active { (15.0, 0.42, 9.0) } else { (8.0, 0.24, 4.0) };
        let down = (down * scale).round() as i32;
        let line = (scale.round() as i32).max(1);
        Self { radius, sigma: sigma * scale, opacity, down, line, cover: None }
    }

    /// How far it goes around the window.
    fn width(&self) -> i32 {
        (self.sigma * 2.6).ceil() as i32 + self.down
    }

    /// Where the strips are, around a window.
    pub fn strips(&self, frame: Rect) -> [Rect; 4] {
        Ring { frame, width: self.width(), radius: self.radius }.strips()
    }
}

/// What it takes to draw a [`Halo`] around windows of any size.
pub struct Brush {
    pub halo: Halo,
    shadow: Shadow,
    window: Corners,
    /// The line around it, a little larger on each side.
    edge: Corners,
}

impl Brush {
    pub fn new(halo: Halo) -> Self {
        Self {
            halo,
            shadow: Shadow::new(halo.radius as f32, halo.sigma, halo.opacity),
            window: Corners::new(halo.radius),
            edge: Corners::new(halo.radius + halo.line),
        }
    }

    /// What is on the strips, for a window of this size. Nothing is drawn over the window.
    pub fn draw(&self, size: Size) -> [Image; 4] {
        let Self { halo, shadow, window, edge } = self;
        let larger = Size { w: size.w + 2 * halo.line, h: size.h + 2 * halo.line };
        let whole = shadow.image.size().w;
        // The closest point of the picture of the shadow, whose middle is flat.
        let place = |v: i32, length: i32| {
            let total = length + 2 * shadow.reach;
            let cut = shadow.corner.min(total / 2);
            let v = v + shadow.reach;
            if !(0..total).contains(&v) {
                None
            } else if v < cut {
                Some(v)
            } else if v >= total - cut {
                Some(whole - (total - v))
            } else {
                Some(shadow.corner)
            }
        };
        // What an opacity depends on, along each axis. A lot of pixels are the same.
        let column =
            |x: i32| (window.near(x, size.w), edge.near(x + halo.line, larger.w), place(x, size.w));
        let row = |y: i32| {
            let edge = edge.near(y + halo.line, larger.h);
            (window.near(y, size.h), edge, place(y - halo.down, size.h))
        };
        let alpha = |x: Along, y: Along| {
            let dark = x.2.zip(y.2).map_or(0, |(x, y)| {
                u32::from(shadow.image.pixels()[((y * whole + x) * 4 + 3) as usize])
            });
            let line = edge.coverage(x.1, y.1) * LINE / 255;
            let around = dark + line * (255 - dark) / 255;
            (around * (255 - window.coverage(x.0, y.0)) / 255) as u8
        };
        halo.strips(Rect::new(0, 0, size.w, size.h)).map(|strip| {
            let extent = Size { w: strip.w.max(1), h: strip.h.max(1) };
            let width = extent.w as usize * 4;
            let mut pixels = Vec::with_capacity(width * extent.h as usize);
            // The first pixel inside, on the sides and at the bottom.
            let is_edge = |x: i32, y: i32| {
                let inside = (0..size.w).contains(&x) && (0..size.h).contains(&y);
                inside && (x == 0 || x == size.w - 1 || y == size.h - 1)
            };
            let mut before = None;
            for y in strip.y..strip.y + extent.h {
                let along = row(y);
                if before.replace(along) == Some(along) {
                    pixels.extend_from_within(pixels.len() - width..);
                    continue;
                }
                let mut last = None;
                for x in strip.x..strip.x + extent.w {
                    let across = column(x);
                    let value = match last {
                        Some((known, value)) if known == across => value,
                        _ => alpha(across, along),
                    };
                    last = Some((across, value));
                    pixels.extend([0, 0, 0, value]);
                }
            }
            if let Some(Color { r, g, b }) = halo.cover {
                let places = (strip.y..strip.y + extent.h)
                    .flat_map(|y| (strip.x..strip.x + extent.w).map(move |x| (x, y)));
                for ((x, y), pixel) in places.zip(pixels.chunks_exact_mut(4)) {
                    if is_edge(x, y) {
                        pixel.copy_from_slice(&[b, g, r, 255]);
                    }
                }
            }
            Image::new(extent, pixels).unwrap_or_else(|| Image::blank(extent))
        })
    }
}

/// On one axis: the places in the pictures of the window, of the line and of the shadow.
type Along = (Option<i32>, Option<i32>, Option<i32>);

/// A rectangle with round corners of any size, drawn once.
struct Corners {
    radius: i32,
    shape: Option<raster::Drawing>,
}

impl Corners {
    fn new(radius: i32) -> Self {
        let side = (2 * radius + 3) as f32;
        let shape = Path::rounded(0.0, 0.0, side, side, radius as f32);
        let shape = raster::draw(&shape, (1.0, 1.0), (0.0, 0.0), &Ink::plain(rgb(0xffffff)));
        Self { radius, shape }
    }

    /// The place in the picture of a point of a side of this length.
    fn near(&self, v: i32, length: i32) -> Option<i32> {
        if !(0..length).contains(&v) {
            None
        } else if v <= self.radius {
            Some(v)
        } else if v >= length - self.radius - 1 {
            Some(2 * self.radius + 3 - (length - v))
        } else {
            Some(self.radius + 1)
        }
    }

    /// From 0 to 255.
    fn coverage(&self, x: Option<i32>, y: Option<i32>) -> u32 {
        let (Some(x), Some(y)) = (x, y) else { return 0 };
        self.shape.as_ref().map_or(255, |shape| {
            let (x, y) = (x - shape.x, y - shape.y);
            let Size { w, h } = shape.image.size();
            if (0..w).contains(&x) && (0..h).contains(&y) {
                u32::from(shape.image.pixels()[((y * w + x) * 4 + 3) as usize])
            } else {
                0
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    #[test]
    fn buttons_are_easy_to_reach() {
        let height = 28.0;
        for light in Light::ALL {
            let (x, y, side) = light.place(height);
            let center = (x + side / 2.0, y + side / 2.0);
            assert_eq!(Light::at(center.0, center.1, height), Some(light));
            assert!(y > 4.0 && x + side <= LIGHTS_END);
            // Right between two of them, it is one or the other.
            assert!(Light::at(x + side + 1.0, center.1, height).is_some());
        }
        assert_eq!(Light::at(100.0, 14.0, height), None);
        assert_eq!(Light::at(16.0, 27.0, height), None);
    }

    #[test]
    fn colors_of_the_bars() {
        for theme in Theme::ALL {
            let theme = theme.palette();
            for tint in [tint(&theme, true), tint(&theme, false)] {
                assert!(contrast(tint, ink(tint)) > 3.0, "{tint:?}");
            }
            assert_ne!(tint(&theme, true), tint(&theme, false));
        }
        let pixel =
            |i: u32| if i % 5 == 0 { [0, 0, 0, 255] } else { [200, 100, 50 + (i % 2) as u8, 255] };
        let image = Image::new(Size { w: 10, h: 2 }, (0..20).flat_map(pixel).collect()).unwrap();
        assert_eq!(main_color(&image), Some(Color { r: 50, g: 100, b: 200 }));
    }

    #[test]
    fn shadows_stay_around_the_window() {
        let halo = Halo::new(true, 8, 1.0);
        let size = Size { w: 300, h: 200 };
        let strips = halo.strips(Rect::new(0, 0, size.w, size.h));
        let images = Brush::new(halo).draw(size);
        let alpha = |x: i32, y: i32| {
            let index = strips.iter().position(|strip| strip.contains(crate::Point { x, y }))?;
            let (strip, image) = (strips[index], &images[index]);
            let at = ((y - strip.y) * image.size().w + x - strip.x) * 4 + 3;
            Some(image.pixels()[at as usize])
        };
        for (strip, image) in strips.iter().zip(&images) {
            assert_eq!(image.size(), Size { w: strip.w, h: strip.h });
        }
        // Dark next to the window, and more below it.
        let (above, below) = (alpha(150, -1).unwrap(), alpha(150, 200).unwrap());
        assert!(above > 15 && below > above + 20, "{above} {below}");
        assert_eq!(alpha(-1, 100), alpha(300, 100));
        // Nothing on the window, except out of its corners, nor far away.
        assert_eq!(alpha(150, 2), Some(0));
        assert_eq!(alpha(0, 100), Some(0));
        assert!(alpha(0, 0).unwrap() > 5 && alpha(4, 4) == Some(0));
        assert_eq!(alpha(strips[0].x, strips[0].y), Some(0));
        // A line goes around, even where the shadow is thin.
        assert!(above > alpha(150, -2).unwrap() + 40);
        // Or over the edge of the window, except at its top.
        let gray = Color { r: 90, g: 91, b: 92 };
        let images = Brush::new(Halo { cover: Some(gray), ..Halo::new(true, 0, 1.0) }).draw(size);
        let count = images.iter().flat_map(|image| image.pixels().chunks_exact(4));
        assert_eq!(count.filter(|p| **p == [92, 91, 90, 255]).count(), 300 + 2 * 199);
        // Tiny and huge windows are fine too.
        let brush = Brush::new(Halo::new(false, 12, 2.0));
        for (w, h) in [(1, 1), (10, 3000), (3000, 5)] {
            brush.draw(Size { w, h });
        }
    }
}
