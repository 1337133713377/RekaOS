//! What gives depth to panels: seeing what is behind through frosted glass, whose edge bends
//! light like the one of a lens, and shadows.
//!
//! The system could blur what is behind some windows, but only inside its own round corners,
//! not in every version, and not when it decides to save energy. So this works on pictures,
//! with the processor, which is quick enough for what never moves.

use crate::config::{Color, Rgba};
use crate::geometry::{Point, Rect, Size};
use crate::image::Image;

/// What a piece of glass does to light. Lengths are in pixels of the result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// How much details go away: the standard deviation of the blur.
    pub blur: f32,
    /// 1 keeps the colors as they are, and more makes them vivid.
    pub saturation: f32,
    /// What black and white become, from 0 to 255: words stay readable in front of anything.
    pub range: (f32, f32),
    /// In front of the rest.
    pub tint: Rgba,
    /// Width of the part that is not flat, along the edge.
    pub bezel: f32,
    /// How far it moves what is seen through it, at most.
    pub bend: f32,
    pub radius: f32,
}

/// What a part of the screen looks like behind a panel, once details are gone.
#[derive(Clone, Debug)]
pub struct Backdrop {
    /// Smaller than the screen, and already blurred.
    image: Image,
    /// Pixels of the screen for each one of the picture.
    ratio: (f32, f32),
}

impl Backdrop {
    /// `image` stands for a part of the screen of this size, and `blur` is in pixels of the
    /// screen. This is done once and for all.
    pub fn new(image: &Image, size: Size, blur: f32) -> Self {
        // Details that are about to go away do not need all these pixels.
        let ratio = (blur / 2.0).clamp(1.0, 16.0);
        let part = |v: i32| ((v as f32 / ratio).round() as i32).max(1);
        let small = image.shrunk(Size { w: part(size.w), h: part(size.h) });
        let real = |v: i32, small: i32| v.max(1) as f32 / small as f32;
        let ratio = (real(size.w, small.size().w), real(size.h, small.size().h));
        Self { image: blurred(&small, blur / ratio.0), ratio }
    }

    /// The color around a point, in pixels of the screen. In the order of the picture, without
    /// transparency.
    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let Size { w, h } = self.image.size();
        // From the middle of a pixel to the middle of others.
        let place = |v: f32, most: i32| {
            let v = (v - 0.5).clamp(0.0, (most - 1) as f32);
            let first = v as usize;
            (first, (first + 1).min(most as usize - 1), v - first as f32)
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (place(x / self.ratio.0, w), place(y / self.ratio.1, h));
        let pixels = self.image.pixels();
        let line = w as usize;
        let read = |x: usize, y: usize, part: usize| f32::from(pixels[(y * line + x) * 4 + part]);
        std::array::from_fn(|part| {
            let top = read(x0, y0, part) * (1.0 - fx) + read(x1, y0, part) * fx;
            let bottom = read(x0, y1, part) * (1.0 - fx) + read(x1, y1, part) * fx;
            top * (1.0 - fy) + bottom * fy
        })
    }

    /// The average of a part of it, in pixels of the screen, for what is written there to
    /// stand out.
    pub fn color(&self, place: Rect) -> Color {
        let x = |v: i32| (v as f32 / self.ratio.0) as i32;
        let y = |v: i32| (v as f32 / self.ratio.1) as i32;
        let (w, h) =
            ((x(place.right()) - x(place.x)).max(1), (y(place.bottom()) - y(place.y)).max(1));
        average(&self.image.crop(x(place.x), y(place.y), w, h))
    }
}

/// How a piece of glass ends. Lengths are in pixels of the result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rim {
    /// How much light comes back from the edge, where it is lit and on the other side.
    pub shine: (f32, f32),
    /// Width of that part.
    pub width: f32,
    /// A thin line around the glass, and its width.
    pub line: (Rgba, f32),
}

/// A finished piece of glass.
#[derive(Clone, Debug)]
pub struct Cut {
    /// With transparent corners.
    pub image: Image,
    /// How much larger it is than the glass on each side, for the line around it.
    pub around: i32,
}

/// Cuts a piece of glass of this size, in front of a part of the screen that starts at this
/// point. Without anything to see through it, it has its own color.
pub fn cut(behind: Option<(&Backdrop, Point)>, size: Size, glass: &Glass, rim: &Rim) -> Cut {
    let (w, h) = (size.w.max(1), size.h.max(1));
    let around = rim.line.1.ceil().max(0.0) as i32;
    let shape = Shape::new(w, h, glass.radius);
    let veil = f32::from(glass.tint.alpha) / 255.0;
    let Color { r, g, b } = glass.tint.color;
    let own = [b, g, r].map(f32::from);
    let Color { r, g, b } = rim.line.0.color;
    let line = [b, g, r].map(f32::from);
    let line_alpha = f32::from(rim.line.0.alpha) / 255.0;

    let whole = Size { w: w + 2 * around, h: h + 2 * around };
    let mut pixels = Vec::with_capacity(whole.w as usize * whole.h as usize * 4);
    for y in 0..whole.h {
        let py = (y - around) as f32 + 0.5;
        for x in 0..whole.w {
            let px = (x - around) as f32 + 0.5;
            let (depth, normal) = shape.depth(px, py);
            let inside = (depth + 0.5).clamp(0.0, 1.0);
            let outside = (depth + rim.line.1 + 0.5).clamp(0.0, 1.0) * line_alpha;
            if inside <= 0.0 && outside <= 0.0 {
                pixels.extend([0; 4]);
                continue;
            }
            let mut color = match behind {
                Some((behind, from)) => {
                    // The steeper the edge, the more light turns.
                    let slope = 1.0 - (depth / glass.bezel.max(0.1)).clamp(0.0, 1.0);
                    let by = -glass.bend * slope * slope;
                    let color = behind
                        .at(from.x as f32 + px + normal.0 * by, from.y as f32 + py + normal.1 * by);
                    let luma = color[0] * 0.0722 + color[1] * 0.7152 + color[2] * 0.2126;
                    let (black, white) = glass.range;
                    std::array::from_fn(|i| {
                        let vivid = luma + (color[i] - luma) * glass.saturation;
                        let seen = black + vivid.clamp(0.0, 255.0) / 255.0 * (white - black);
                        seen * (1.0 - veil) + own[i] * veil
                    })
                }
                None => own,
            };
            if depth < rim.width + 1.0 {
                // From above, and a little from the left.
                let facing = -(normal.0 * 0.45 + normal.1 * 0.893);
                let light = if facing > 0.0 { rim.shine.0 } else { rim.shine.1 };
                let fade = (1.0 - (depth - 0.5) / rim.width.max(0.1)).clamp(0.0, 1.0);
                let part = light * (0.25 + 0.75 * facing.abs()) * fade;
                color = color.map(|v| v + (255.0 - v) * part.clamp(0.0, 1.0));
            }
            // The line is behind the glass.
            let alpha = inside + outside * (1.0 - inside);
            let mix = |i: usize| color[i] * inside + line[i] * outside * (1.0 - inside);
            let value = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u8;
            pixels.extend([value(mix(0)), value(mix(1)), value(mix(2)), value(alpha * 255.0)]);
        }
    }
    Cut { image: Image::new(whole, pixels).unwrap_or_else(|| Image::blank(whole)), around }
}

/// A rectangle whose corners turn little by little, as those of a pebble.
struct Shape {
    half: (f32, f32),
    /// Where corners start, from the edges.
    reach: f32,
}

impl Shape {
    /// 2 would make circles.
    const POWER: f32 = 2.5;

    fn new(w: i32, h: i32, radius: f32) -> Self {
        let half = (w as f32 / 2.0, h as f32 / 2.0);
        // Turning slowly takes more room for corners that look the same.
        Self { half, reach: (radius * 1.2).clamp(0.0, half.0.min(half.1)) }
    }

    /// How far from the edge a point is, inside, and the direction of the closest edge.
    fn depth(&self, x: f32, y: f32) -> (f32, (f32, f32)) {
        let (x, y) = (x - self.half.0, y - self.half.1);
        let corner = (x.abs() - (self.half.0 - self.reach), y.abs() - (self.half.1 - self.reach));
        let (depth, normal) = if corner.0 > 0.0 && corner.1 > 0.0 {
            let power = |v: f32, n: f32| v.powf(n);
            let sum = power(corner.0, Self::POWER) + power(corner.1, Self::POWER);
            let length = power(sum, 1.0 / Self::POWER);
            let slope = |v: f32| power(v / length, Self::POWER - 1.0);
            let (nx, ny) = (slope(corner.0), slope(corner.1));
            let norm = nx.hypot(ny).max(1e-6);
            // Divided by the slope, it is a distance.
            ((self.reach - length) / norm, (nx / norm, ny / norm))
        } else if corner.0 > corner.1 {
            (self.reach - corner.0, (1.0, 0.0))
        } else {
            (self.reach - corner.1, (0.0, 1.0))
        };
        (depth, (normal.0.copysign(x), normal.1.copysign(y)))
    }
}

fn average(image: &Image) -> Color {
    let mut sums = [0u64; 3];
    let pixels = image.pixels();
    for pixel in pixels.chunks_exact(4) {
        sums.iter_mut().zip(pixel).for_each(|(sum, v)| *sum += u64::from(*v));
    }
    let count = (pixels.len() as u64 / 4).max(1);
    let [b, g, r] = sums.map(|sum| (sum / count) as u8);
    Color { r, g, b }
}

/// The average color of a part of a picture, given in pixels.
pub fn color_of(image: &Image, x: i32, y: i32, w: i32, h: i32) -> Color {
    average(&image.crop(x, y, w, h))
}

/// Like a lens out of focus: three averages in a row are close enough to the real thing.
/// Beyond the edges, there is more of the same.
pub fn blurred(image: &Image, sigma: f32) -> Image {
    let Size { w, h } = image.size();
    let (w, h) = (w as usize, h as usize);
    let mut pixels = image.pixels().to_vec();
    let mut other = vec![0u8; pixels.len()];
    for radius in boxes(sigma) {
        if radius > 0 {
            // Lines become columns each time, which reads the memory in order.
            average_lines(&pixels, &mut other, w, h, radius);
            average_lines(&other, &mut pixels, h, w, radius);
        }
    }
    Image::new(image.size(), pixels).unwrap_or_else(|| image.clone())
}

/// Radii of the averages that make a blur.
fn boxes(sigma: f32) -> [usize; 3] {
    const COUNT: f32 = 3.0;
    let ideal = (12.0 * sigma * sigma / COUNT + 1.0).max(1.0).sqrt();
    // Odd widths.
    let small = ((ideal as usize).saturating_sub(1) / 2 * 2 + 1) as f32;
    let least = (12.0 * sigma * sigma - COUNT * small * small - 4.0 * COUNT * small - 3.0 * COUNT)
        / (-4.0 * small - 4.0);
    std::array::from_fn(|i| {
        let width = if (i as f32) < least.round() { small } else { small + 2.0 };
        (width as usize - 1) / 2
    })
}

/// Each pixel becomes the average of its neighbors on its line, and lines become columns.
fn average_lines(from: &[u8], to: &mut [u8], w: usize, h: usize, radius: usize) {
    // Division by a multiplication: exact enough, and a flat color stays the same.
    let width = 2 * radius as u32 + 1;
    let inverse = (1u64 << 32) / u64::from(width) + 1;
    for y in 0..h {
        let line = &from[y * w * 4..][..w * 4];
        let at = |x: usize, part: usize| u32::from(line[x.min(w - 1) * 4 + part]);
        let mut sums: [u32; 4] = std::array::from_fn(|part| {
            let after: u32 = (1..=radius).map(|x| at(x, part)).sum();
            at(0, part) * (radius as u32 + 1) + after
        });
        for x in 0..w {
            let target = (x * h + y) * 4;
            for (part, sum) in sums.iter_mut().enumerate() {
                to[target + part] = ((u64::from(*sum + width / 2) * inverse) >> 32) as u8;
                *sum += at(x + radius + 1, part);
                *sum -= at(x.saturating_sub(radius), part);
            }
        }
    }
}

/// A soft shadow, drawn once for any size: the middle of its sides can be stretched.
#[derive(Clone, Debug)]
pub struct Shadow {
    /// Black, more or less transparent.
    pub image: Image,
    /// Width of the corners, which must keep their size. The middle is one pixel wide.
    pub corner: i32,
    /// How far it goes beyond the shape.
    pub reach: i32,
}

impl Shadow {
    /// Of a rectangle with round corners. `opacity` goes from 0 to 1.
    pub fn new(radius: f32, sigma: f32, opacity: f32) -> Self {
        let reach = (sigma * 2.6).ceil() as i32;
        // From there on, corners do not change anything anymore.
        let corner = reach + (radius + sigma * 2.6).ceil() as i32;
        let side = 2 * corner + 1;
        let inner = (side - 2 * reach) as f32;
        let mut pixels = Vec::with_capacity((side * side * 4) as usize);
        for y in 0..side {
            for x in 0..side {
                // It is the same in every corner.
                let place = |v: i32| (v.min(side - 1 - v) - reach) as f32 + 0.5;
                let light = covered(place(x), place(y), inner, radius, sigma);
                let alpha = (light * opacity * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                pixels.extend([0, 0, 0, alpha]);
            }
        }
        let size = Size { w: side, h: side };
        let image = Image::new(size, pixels).unwrap_or_else(|| Image::blank(size));
        Self { image, corner, reach }
    }
}

/// How much of the light around a point a square with round corners stops.
fn covered(x: f32, y: f32, side: f32, radius: f32, sigma: f32) -> f32 {
    // Across, the sum is known. Along the other direction, a few lines are enough.
    const LINES: i32 = 13;
    let radius = radius.min(side / 2.0);
    let reach = sigma * 2.6;
    let step = 2.0 * reach / LINES as f32;
    let (mut sum, mut weights) = (0.0, 0.0);
    for i in 0..LINES {
        let dy = -reach + step * (i as f32 + 0.5);
        let weight = (-dy * dy / (2.0 * sigma * sigma)).exp();
        weights += weight;
        // It stands for all those around it, and some may be out.
        let (top, bottom) = (y + dy - step / 2.0, y + dy + step / 2.0);
        let (top, bottom) = (top.max(0.0), bottom.min(side));
        if top >= bottom {
            continue;
        }
        let (line, inside) = ((top + bottom) / 2.0, (bottom - top) / step);
        // The corners take something off the ends of this line.
        let from_edge = radius - line.min(side - line);
        let cut = if from_edge > 0.0 {
            radius - (radius * radius - from_edge * from_edge).max(0.0).sqrt()
        } else {
            0.0
        };
        let part = |edge: f32| 0.5 * (1.0 + erf((edge - x) / (sigma * std::f32::consts::SQRT_2)));
        sum += weight * inside * (part(side - cut) - part(cut));
    }
    (sum / weights).clamp(0.0, 1.0)
}

/// The usual approximation, good to four digits.
fn erf(x: f32) -> f32 {
    let a = x.abs();
    let t = 1.0 + (0.278_393 + (0.230_389 + (0.000_972 + 0.078_108 * a) * a) * a) * a;
    (1.0 - 1.0 / (t * t * t * t)).copysign(x)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn image(w: i32, h: i32, pixel: impl Fn(i32, i32) -> [u8; 4]) -> Image {
        let places = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        Image::new(Size { w, h }, places.flat_map(|(x, y)| pixel(x, y)).collect()).unwrap()
    }

    const CLEAR: Glass = Glass {
        blur: 4.0,
        saturation: 1.0,
        range: (0.0, 255.0),
        tint: Rgba { color: Color { r: 0, g: 0, b: 0 }, alpha: 0 },
        bezel: 0.0,
        bend: 0.0,
        radius: 0.0,
    };

    fn pixel(image: &Image, x: i32, y: i32) -> [u8; 4] {
        let at = ((y * image.size().w + x) * 4) as usize;
        image.pixels()[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn a_blurred_edge() {
        let edge = image(200, 9, |x, _| if x < 100 { [0, 0, 0, 255] } else { [255; 4] });
        let soft = blurred(&edge, 10.0);
        let at = |x: i32| pixel(&soft, x, 4)[0];
        assert_eq!((at(0), at(199)), (0, 255));
        assert!(at(100).abs_diff(128) < 8, "{}", at(100));
        // As the normal distribution says, at one deviation from there.
        assert!(at(110).abs_diff(215) < 8, "{}", at(110));
        assert!((1..200).all(|x| at(x) >= at(x - 1)));
        assert_eq!(blurred(&edge, 0.0), edge);
    }

    const NO_RIM: Rim =
        Rim { shine: (0.0, 0.0), width: 1.0, line: (Rgba { color: BLACK, alpha: 0 }, 0.0) };
    const BLACK: Color = Color { r: 0, g: 0, b: 0 };

    fn through(behind: &Backdrop, place: Rect, glass: &Glass) -> Image {
        let from = Point { x: place.x, y: place.y };
        cut(Some((behind, from)), Size { w: place.w, h: place.h }, glass, &NO_RIM).image
    }

    #[test]
    fn colors_through_glass() {
        let red = image(80, 60, |_, _| [40, 60, 160, 255]);
        let behind = Backdrop::new(&red, red.size(), 8.0);
        let place = Rect::new(10, 10, 60, 40);
        assert_eq!(behind.color(place), Color { r: 160, g: 60, b: 40 });
        let same = through(&behind, place, &CLEAR);
        assert_eq!(same.size(), Size { w: 60, h: 40 });
        assert!(same.pixels().chunks_exact(4).all(|p| p == [40, 60, 160, 255]));
        let white = Color { r: 255, g: 255, b: 255 }.alpha(128);
        let milky = through(&behind, place, &Glass { tint: white, ..CLEAR });
        assert!(pixel(&milky, 30, 20)[0].abs_diff(148) <= 1);
        let dark = through(&behind, place, &Glass { range: (10.0, 110.0), ..CLEAR });
        assert_eq!(pixel(&dark, 30, 20), [26, 34, 73, 255]);
        let vivid = through(&behind, place, &Glass { saturation: 1.8, ..CLEAR });
        let p = pixel(&vivid, 30, 20);
        assert!(p[2] > 190 && p[0] < 20, "{p:?}");
    }

    #[test]
    fn edges_bend_light() {
        // Brighter from left to right.
        let slope = image(220, 120, |x, _| [x as u8, x as u8, x as u8, 255]);
        let behind = Backdrop::new(&slope, slope.size(), 1.0);
        let glass = Glass { bezel: 20.0, bend: 30.0, radius: 20.0, ..CLEAR };
        let seen = through(&behind, Rect::new(10, 10, 200, 100), &glass);
        let at = |x: i32| i32::from(pixel(&seen, x, 50)[0]);
        // The middle is flat, and the left edge shows what is further inside.
        assert!((at(100) - 110).abs() <= 1, "{}", at(100));
        assert!((at(0) - 39).abs() <= 3, "{}", at(0));
        assert!((at(199) - 180).abs() <= 3, "{}", at(199));
    }

    #[test]
    fn the_shape_of_glass() {
        let line = (Color { r: 255, g: 0, b: 0 }.into(), 1.0);
        let rim = Rim { shine: (1.0, 0.2), width: 2.0, line };
        let tint = Color { r: 0, g: 0, b: 100 }.into();
        let Cut { image, around } =
            cut(None, Size { w: 100, h: 60 }, &Glass { tint, radius: 20.0, ..CLEAR }, &rim);
        assert_eq!((image.size(), around), (Size { w: 102, h: 62 }, 1));
        // Round corners, a line around, and its own color in the middle.
        assert_eq!(pixel(&image, 1, 1), [0; 4]);
        assert_eq!(pixel(&image, 50, 0), [0, 0, 255, 255]);
        assert_eq!(pixel(&image, 50, 30), [100, 0, 0, 255]);
        // Light comes from above.
        let bright = |y: i32| pixel(&image, 50, y)[1];
        assert!(bright(1) > 150 && bright(60) < 80, "{} {}", bright(1), bright(60));
        // As round as with quarters of circles, seen from the middle of a corner.
        let covered = |i: i32| pixel(&image, i, i)[3] > 128;
        let first = (0..30).find(|i| covered(*i)).unwrap();
        assert!((6..=7).contains(&first), "{first}");
        // The same on every side.
        for (x, y) in [(5, 9), (3, 20), (12, 2)] {
            let alpha = |x: i32, y: i32| pixel(&image, x, y)[3];
            assert_eq!(alpha(x, y), alpha(101 - x, y));
            assert_eq!(alpha(x, y), alpha(x, 61 - y));
        }
    }

    #[test]
    fn small_pictures_stand_for_large_screens() {
        let half = image(64, 36, |x, _| if x < 32 { [0, 0, 0, 255] } else { [200, 200, 200, 255] });
        let behind = Backdrop::new(&half, Size { w: 1920, h: 1080 }, 30.0);
        let white = Color { r: 200, g: 200, b: 200 };
        assert_eq!(behind.color(Rect::new(1500, 0, 300, 25)), white);
        assert_eq!(behind.color(Rect::new(0, 1000, 300, 80)), Color::default());
        let seen = through(&behind, Rect::new(900, 500, 120, 10), &CLEAR);
        let at = |x: i32| pixel(&seen, x, 5)[0];
        assert!(at(0) < at(60) && at(60) < at(119) && at(60).abs_diff(100) < 12, "{}", at(60));
    }

    #[test]
    fn shadows() {
        let shadow = Shadow::new(12.0, 10.0, 0.5);
        let side = shadow.image.size().w;
        assert_eq!(side, 2 * shadow.corner + 1);
        let alpha = |x: i32, y: i32| pixel(&shadow.image, x, y)[3];
        // Nothing in the corners, everything in the middle, and half of it on the edge.
        assert_eq!(alpha(0, 0), 0);
        assert!(alpha(side / 2, side / 2) >= 125);
        let edge = alpha(side / 2, shadow.reach);
        assert!(edge.abs_diff(64) < 6, "{edge}");
        // The sides can be stretched.
        for y in 0..side {
            let middle = shadow.corner;
            assert!(alpha(middle, y).abs_diff(alpha(middle - 1, y)) <= 1, "{y}");
            assert_eq!(alpha(3, y), alpha(side - 4, y));
        }
    }

    proptest! {
        #[test]
        fn flat_colors_stay_flat(
            (w, h) in (1..60i32, 1..60i32),
            color: [u8; 4],
            sigma in 0f32..40.0,
        ) {
            let soft = blurred(&image(w, h, |_, _| color), sigma);
            prop_assert!(soft.pixels().chunks_exact(4).all(|p| p == color), "{soft:?}");
        }

        #[test]
        fn any_glass_can_be_seen_through(
            (w, h) in (1..50i32, 1..50i32),
            (margin, blur) in (0..20i32, 0f32..40.0),
            (bezel, bend, radius) in (0f32..60.0, -60f32..60.0, 0f32..60.0),
        ) {
            let noise = image(30, 20, |x, y| [(x * 37) as u8, (y * 91) as u8, 7, 255]);
            let glass = Glass { blur, bezel, bend, radius, ..CLEAR };
            let behind = Backdrop::new(&noise, Size { w: 60, h: 20 }, blur);
            let seen = through(&behind, Rect::new(margin - 10, margin, w, h), &glass);
            prop_assert_eq!(seen.size(), Size { w, h });
            let _ = behind.color(Rect::new(margin - 10, margin, w, h));
        }
    }
}
