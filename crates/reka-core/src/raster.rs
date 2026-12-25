//! Turns shapes into pixels, with edges as smooth as they can be: each pixel takes exactly as
//! much color as the part of it that is covered.

use crate::config::{Paint, Rgba};
use crate::geometry::Size;
use crate::image::Image;
use crate::path::{Pair, Path, Step};

/// How a shape is colored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub paint: Paint,
    /// Where the colors go: 0 is to the right, 90 to the bottom.
    pub angle: f32,
    /// Whether a part that is inside another one is a hole, whatever its direction.
    pub even_odd: bool,
}

impl Ink {
    pub fn plain(color: impl Into<Rgba>) -> Self {
        let color = color.into();
        Self { paint: Paint { from: color, to: color }, angle: 0.0, even_odd: false }
    }
}

/// A picture of a shape, whose corner is at this whole pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub x: i32,
    pub y: i32,
    pub image: Image,
}

/// Draws a shape, once it is made `zoom` times larger and moved by `by`. `None` if there is
/// nothing to see.
pub fn draw(path: &Path, zoom: Pair, by: Pair, ink: &Ink) -> Option<Drawing> {
    /// Nothing that large makes sense.
    const LARGEST: f32 = 8192.0;
    /// Parts of a pixel that count: the same shape looks the same wherever its corner is.
    const FINEST: f32 = 256.0;
    let fine = |v: f32| (v * FINEST).round() / FINEST;
    let place = |(x, y): Pair| (fine(x * zoom.0 + by.0), fine(y * zoom.1 + by.1));
    let ((x, y), (w, h)) = path.bounds();
    let (first, last) = (place((x, y)), place((x + w, y + h)));
    let (left, top) = (first.0.min(last.0).floor(), first.1.min(last.1).floor());
    // Bounds are measured from a few points of each curve.
    let slack = 1.0;
    let (left, top) = (left - slack, top - slack);
    let width = first.0.max(last.0).ceil() + slack - left;
    let height = first.1.max(last.1).ceil() + slack - top;
    if !(1.0..=LARGEST).contains(&width) || !(1.0..=LARGEST).contains(&height) {
        return None;
    }
    let mut mask = Mask::new(width as usize, height as usize);
    let inside = |p: Pair| {
        let (x, y) = place(p);
        (x - left, y - top)
    };
    let (mut at, mut start) = ((0.0, 0.0), (0.0, 0.0));
    for step in path.steps() {
        match *step {
            Step::Move(p) => {
                // Shapes are always closed.
                mask.line(at, start);
                (at, start) = (inside(p), inside(p));
            }
            Step::Line(p) => {
                let to = inside(p);
                mask.line(at, to);
                at = to;
            }
            Step::Curve(a, b, c) => {
                let to = inside(c);
                mask.curve(at, inside(a), inside(b), to);
                at = to;
            }
            Step::Close => {
                mask.line(at, start);
                at = start;
            }
        }
    }
    mask.line(at, start);
    let size = Size { w: width as i32, h: height as i32 };
    let image = mask.color(size, ink)?;
    Some(Drawing { x: left as i32, y: top as i32, image })
}

/// How much each pixel is covered, as the difference with the previous one on its line.
struct Mask {
    width: usize,
    height: usize,
    changes: Vec<f32>,
}

impl Mask {
    fn new(width: usize, height: usize) -> Self {
        // One more, for what is at the very end of a line.
        Self { width, height, changes: vec![0.0; (width + 2) * height] }
    }

    fn curve(&mut self, from: Pair, a: Pair, b: Pair, to: Pair) {
        // Enough parts to stay within one fiftieth of a pixel.
        let bend = |p: Pair, q: Pair, r: Pair| (p.0 - 2.0 * q.0 + r.0).hypot(p.1 - 2.0 * q.1 + r.1);
        let most = bend(from, a, b).max(bend(a, b, to));
        let count = (most * 37.0).sqrt().ceil().clamp(1.0, 96.0) as usize;
        let mut at = from;
        for i in 1..=count {
            let t = i as f32 / count as f32;
            let u = 1.0 - t;
            let mix = |p: f32, a: f32, b: f32, q: f32| {
                u * u * u * p + 3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t * q
            };
            let next = if i == count {
                to
            } else {
                (mix(from.0, a.0, b.0, to.0), mix(from.1, a.1, b.1, to.1))
            };
            self.line(at, next);
            at = next;
        }
    }

    /// Everything on the right of this line is inside, or outside if it goes up.
    fn line(&mut self, from: Pair, to: Pair) {
        if from.1 == to.1 {
            return;
        }
        let (sign, from, to) = if from.1 < to.1 { (1.0, from, to) } else { (-1.0, to, from) };
        let slope = (to.0 - from.0) / (to.1 - from.1);
        let most = self.width as f32;
        let first = from.1.max(0.0) as usize;
        let last = (to.1.ceil().max(0.0) as usize).min(self.height);
        for y in first..last {
            let (top, bottom) = (from.1.max(y as f32), to.1.min(y as f32 + 1.0));
            if bottom <= top {
                continue;
            }
            let x = |y: f32| (from.0 + (y - from.1) * slope).clamp(0.0, most);
            let (x0, x1) = (x(top), x(bottom));
            let (x0, x1) = (x0.min(x1), x0.max(x1));
            self.span(y, x0, x1, (bottom - top) * sign);
        }
    }

    /// A line that goes from `x0` to `x1` on one row of pixels, and covers `part` of its
    /// height.
    fn span(&mut self, y: usize, x0: f32, x1: f32, part: f32) {
        let row = &mut self.changes[y * (self.width + 2)..][..self.width + 2];
        let (first, last) = (x0.floor(), x1.ceil().max(x0.floor() + 1.0));
        let start = first as usize;
        let count = (last - first) as usize;
        if count == 1 {
            // What is on its right, in this pixel.
            let covered = part * (1.0 - ((x0 + x1) / 2.0 - first));
            row[start] += covered;
            row[start + 1] += part - covered;
            return;
        }
        // The line crosses several pixels: each one gets the area on its right.
        let slope = 1.0 / (x1 - x0);
        let mut before = 0.0;
        for i in 0..count {
            let (left, right) = (first + i as f32, first + i as f32 + 1.0);
            // The part of the height that was crossed when leaving this pixel, and entering it.
            let entered = ((left - x0) * slope).clamp(0.0, 1.0);
            let left_it = ((right - x0) * slope).clamp(0.0, 1.0);
            let from = left.max(x0);
            let to = right.min(x1);
            // Already crossed: all of this pixel. While crossing it: half on average.
            let covered = entered + (left_it - entered) * (right - (from + to) / 2.0);
            row[start + i] += part * (covered - before);
            before = covered;
        }
        row[start + count] += part * (1.0 - before);
    }

    fn color(&self, size: Size, ink: &Ink) -> Option<Image> {
        let (from, to) = (ink.paint.from, ink.paint.to);
        let is_plain = from == to;
        let (sin, cos) = ink.angle.to_radians().sin_cos();
        // The colors reach the ends exactly in the corners, without the pixel around.
        let (w, h) = ((size.w as f32 - 2.0).max(1.0), (size.h as f32 - 2.0).max(1.0));
        let length = (w * cos.abs() + h * sin.abs()).max(1.0);
        let premultiplied = |c: Rgba| {
            let alpha = f32::from(c.alpha) / 255.0;
            let part = |v: u8| f32::from(v) * alpha;
            [part(c.color.b), part(c.color.g), part(c.color.r), f32::from(c.alpha)]
        };
        let (from, to) = (premultiplied(from), premultiplied(to));
        let mut pixels = Vec::with_capacity(self.width * self.height * 4);
        let mut is_empty = true;
        for (y, row) in self.changes.chunks_exact(self.width + 2).enumerate() {
            let mut sum = 0.0;
            for (x, change) in row[..self.width].iter().enumerate() {
                sum += change;
                let covered = if ink.even_odd {
                    let part = sum.abs() % 2.0;
                    1.0 - (1.0 - part).abs()
                } else {
                    sum.abs().min(1.0)
                };
                if covered < 0.002 {
                    pixels.extend([0; 4]);
                    continue;
                }
                is_empty = false;
                let color = if is_plain {
                    from
                } else {
                    let (dx, dy) = (x as f32 - 0.5 - w / 2.0, y as f32 - 0.5 - h / 2.0);
                    let t = ((dx * cos + dy * sin) / length + 0.5).clamp(0.0, 1.0);
                    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t)
                };
                pixels.extend(color.map(|v| (v * covered + 0.5) as u8));
            }
        }
        if is_empty {
            return None;
        }
        Image::new(size, pixels)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::config::Color;
    use crate::symbols::Symbol;

    const WHITE: Color = Color { r: 255, g: 255, b: 255 };

    /// Total of what is covered, in pixels.
    fn area(drawing: &Drawing) -> f32 {
        drawing.image.pixels().chunks_exact(4).map(|p| f32::from(p[3]) / 255.0).sum()
    }

    fn alpha(drawing: &Drawing, x: i32, y: i32) -> u8 {
        let Size { w, h } = drawing.image.size();
        let (x, y) = (x - drawing.x, y - drawing.y);
        if !(0..w).contains(&x) || !(0..h).contains(&y) {
            return 0;
        }
        drawing.image.pixels()[((y * w + x) * 4 + 3) as usize]
    }

    fn plain(path: &Path) -> Drawing {
        draw(path, (1.0, 1.0), (0.0, 0.0), &Ink::plain(WHITE)).unwrap()
    }

    #[test]
    fn pixels_take_what_is_covered() {
        let square = plain(&Path::rounded(2.0, 3.0, 4.5, 2.25, 0.0));
        assert_eq!(alpha(&square, 2, 3), 255);
        assert_eq!(alpha(&square, 6, 3), 128);
        assert_eq!(alpha(&square, 3, 5), 64);
        assert_eq!(alpha(&square, 6, 5), 32);
        assert_eq!((alpha(&square, 1, 3), alpha(&square, 7, 3), alpha(&square, 3, 2)), (0, 0, 0));
        // A triangle, whose side crosses several pixels of each line.
        let triangle = plain(&Path::parse("M0 0H12V3z").unwrap());
        assert!((area(&triangle) - 18.0).abs() < 0.1, "{}", area(&triangle));
        assert_eq!(alpha(&triangle, 11, 1), 255);
        let circle = plain(&Path::arc((20.0, 20.0), 10.0, 0.0, 360.0));
        assert!((area(&circle) - 314.16).abs() < 0.6, "{}", area(&circle));
    }

    #[test]
    fn holes() {
        let two = |second: &str| Path::parse(&format!("M0 0H10V10H0z{second}")).unwrap();
        let (same, opposite) = (two("M3 3H7V7H3z"), two("M3 3V7H7V3z"));
        assert!((area(&plain(&same)) - 100.0).abs() < 0.1);
        assert!((area(&plain(&opposite)) - 84.0).abs() < 0.1);
        let ink = Ink { even_odd: true, ..Ink::plain(WHITE) };
        let holes = draw(&same, (1.0, 1.0), (0.0, 0.0), &ink).unwrap();
        assert!((area(&holes) - 84.0).abs() < 0.1);
    }

    #[test]
    fn colors_go_across() {
        let (red, blue) = (Color { r: 200, g: 0, b: 0 }, Color { r: 0, g: 0, b: 200 });
        let paint = Paint { from: red.into(), to: blue.alpha(0) };
        let ink = Ink { paint, angle: 0.0, even_odd: false };
        let path = Path::rounded(0.0, 0.0, 100.0, 4.0, 0.0);
        let drawing = draw(&path, (1.0, 1.0), (0.0, 0.0), &ink).unwrap();
        let at = |x: usize| {
            let start = (2 * drawing.image.size().w as usize + x + 1) * 4;
            drawing.image.pixels()[start..start + 4].to_vec()
        };
        assert!(at(0)[2] > 195 && at(0)[3] > 250, "{:?}", at(0));
        assert!(at(50)[3].abs_diff(128) < 4 && at(50)[2].abs_diff(100) < 4, "{:?}", at(50));
        assert!(at(99)[3] < 5, "{:?}", at(99));
    }

    #[test]
    fn symbols_are_visible() {
        for symbol in Symbol::ALL {
            let (path, even_odd) = symbol.shape();
            let ink = Ink { even_odd, ..Ink::plain(WHITE) };
            let drawing = draw(&path, (2.0, 2.0), (0.0, 0.0), &ink).unwrap();
            let part = area(&drawing) / 1024.0;
            assert!((0.04..0.95).contains(&part), "{symbol:?} {part}");
        }
        assert_eq!(draw(&Path::default(), (1.0, 1.0), (0.0, 0.0), &Ink::plain(WHITE)), None);
    }

    proptest! {
        #[test]
        fn areas_are_right(
            (x, y) in (-20f32..20.0, -20f32..20.0),
            (w, h) in (0.1f32..60.0, 0.1f32..60.0),
            radius in 0f32..40.0,
        ) {
            let r = radius.min(w / 2.0).min(h / 2.0);
            let expected = w * h - (4.0 - std::f32::consts::PI) * r * r;
            let found = draw(&Path::rounded(x, y, w, h, radius), (1.0, 1.0), (0.0, 0.0), &Ink::plain(WHITE));
            let found = found.map_or(0.0, |drawing| area(&drawing));
            prop_assert!((found - expected).abs() < 0.3 + expected * 0.01, "{found} {expected}");
        }

        #[test]
        fn anything_can_be_drawn(text in "[MLHVCSQTAZmlhvcsqtaz0-9 .-]{0,50}", zoom in 0.1f32..4.0) {
            if let Ok(path) = Path::parse(&text) {
                let _ = draw(&path, (zoom, zoom), (0.3, -7.0), &Ink::plain(WHITE));
            }
        }
    }
}
