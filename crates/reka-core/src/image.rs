//! Pictures: album covers and application icons.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::config::Color;
use crate::geometry::Size;
use crate::path::Path;
use crate::raster::{self, Drawing, Ink};

/// A picture in premultiplied BGRA, lines from top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    size: Size,
    pixels: Vec<u8>,
    id: u64,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}x{}, {:x})", self.size.w, self.size.h, self.id)
    }
}

impl Image {
    /// `None` if the pixels do not fill the size exactly.
    pub fn new(size: Size, pixels: Vec<u8>) -> Option<Self> {
        let expected = i64::from(size.w) * i64::from(size.h) * 4;
        if size.w <= 0 || size.h <= 0 || pixels.len() as i64 != expected {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        (size.w, &pixels).hash(&mut hasher);
        Some(Self { size, pixels, id: hasher.finish() })
    }

    /// The same for the same picture.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Nothing at all, in this size.
    pub fn blank(size: Size) -> Self {
        let size = Size { w: size.w.max(1), h: size.h.max(1) };
        let pixels = vec![0; size.w as usize * size.h as usize * 4];
        Self { size, pixels, id: 0 }
    }

    /// A part of the picture, as much as there is of it.
    pub fn crop(&self, x: i32, y: i32, w: i32, h: i32) -> Self {
        let (left, top) = (x.clamp(0, self.size.w - 1), y.clamp(0, self.size.h - 1));
        let right = x.saturating_add(w).clamp(left + 1, self.size.w);
        let bottom = y.saturating_add(h).clamp(top + 1, self.size.h);
        let lines = self.pixels.chunks_exact(self.size.w as usize * 4);
        let lines = lines.skip(top as usize).take((bottom - top) as usize);
        let pixels = lines.flat_map(|line| &line[left as usize * 4..right as usize * 4]).copied();
        let size = Size { w: right - left, h: bottom - top };
        Self::new(size, pixels.collect()).unwrap_or_else(|| Self::blank(size))
    }

    /// The largest square in the middle. Videos have wide pictures.
    pub fn square(self) -> Self {
        let Size { w, h } = self.size;
        let side = w.min(h);
        if w == h {
            return self;
        }
        let (left, top) = (((w - side) / 2) as usize * 4, ((h - side) / 2) as usize);
        let lines = self.pixels.chunks_exact(w as usize * 4).skip(top).take(side as usize);
        let pixels = lines.flat_map(|line| &line[left..left + side as usize * 4]).copied();
        Self::new(Size { w: side, h: side }, pixels.collect()).unwrap_or(self)
    }

    /// Smaller, each pixel being the average of those it replaces. Never larger.
    pub fn shrunk(&self, to: Size) -> Self {
        let to = Size { w: to.w.clamp(1, self.size.w), h: to.h.clamp(1, self.size.h) };
        if to == self.size {
            return self.clone();
        }
        let columns = averages(self.size.w, to.w);
        let rows = averages(self.size.h, to.h);
        let line_bytes = self.size.w as usize * 4;
        let mut pixels = Vec::with_capacity(to.w as usize * to.h as usize * 4);
        // One line at a time: its sources are squeezed vertically, then horizontally.
        let mut squeezed = vec![0.0f32; line_bytes];
        for row in &rows {
            squeezed.fill(0.0);
            for (y, weight) in row {
                let line = &self.pixels[y * line_bytes..][..line_bytes];
                for (sum, value) in squeezed.iter_mut().zip(line) {
                    *sum += f32::from(*value) * weight;
                }
            }
            for column in &columns {
                let mut sums = [0.0f32; 4];
                for (x, weight) in column {
                    for (sum, value) in sums.iter_mut().zip(&squeezed[x * 4..]) {
                        *sum += value * weight;
                    }
                }
                pixels.extend(sums.map(|sum| (sum + 0.5) as u8));
            }
        }
        Self::new(to, pixels).unwrap_or_else(|| self.clone())
    }

    /// Exactly this size, larger or smaller.
    pub fn stretched(&self, to: Size) -> Self {
        let small = self.shrunk(to);
        let (from, to) = (small.size, Size { w: to.w.max(1), h: to.h.max(1) });
        if from == to {
            return small;
        }
        // From the middle of a pixel to the middle of others.
        let place = |v: i32, from: i32, to: i32| {
            let v = (v as f32 + 0.5) * from as f32 / to as f32 - 0.5;
            let v = v.clamp(0.0, (from - 1) as f32);
            (v as usize, (v as usize + 1).min(from as usize - 1), v.fract())
        };
        let columns: Vec<_> = (0..to.w).map(|x| place(x, from.w, to.w)).collect();
        let line = from.w as usize * 4;
        let mut pixels = Vec::with_capacity(to.w as usize * to.h as usize * 4);
        for y in 0..to.h {
            let (y0, y1, fy) = place(y, from.h, to.h);
            let (top, bottom) = (&small.pixels[y0 * line..], &small.pixels[y1 * line..]);
            for (x0, x1, fx) in &columns {
                for part in 0..4 {
                    let mix = |line: &[u8]| {
                        let read = |x: usize| f32::from(line[x * 4 + part]);
                        read(*x0) + (read(*x1) - read(*x0)) * fx
                    };
                    let (a, b) = (mix(top), mix(bottom));
                    pixels.push((a + (b - a) * fy + 0.5) as u8);
                }
            }
        }
        Self::new(to, pixels).unwrap_or(small)
    }

    /// The same with round corners.
    pub fn with_corners(&self, radius: f32) -> Self {
        let Size { w, h } = self.size;
        let shape = Path::rounded(0.0, 0.0, w as f32, h as f32, radius);
        let white = Ink::plain(Color { r: 255, g: 255, b: 255 });
        raster::draw(&shape, (1.0, 1.0), (0.0, 0.0), &white)
            .map_or_else(|| self.clone(), |mask| self.masked(&mask))
    }

    /// Only what a drawing covers.
    pub fn masked(&self, mask: &Drawing) -> Self {
        let mut pixels = self.pixels.clone();
        let cover = mask.image.size;
        for y in 0..self.size.h {
            for x in 0..self.size.w {
                let (mx, my) = (x - mask.x, y - mask.y);
                let inside = (0..cover.w).contains(&mx) && (0..cover.h).contains(&my);
                let at = ((my * cover.w + mx) * 4 + 3) as usize;
                let alpha = if inside { u16::from(mask.image.pixels[at]) } else { 0 };
                if alpha < 255 {
                    let at = ((y * self.size.w + x) * 4) as usize;
                    for value in &mut pixels[at..at + 4] {
                        *value = ((u16::from(*value) * alpha + 127) / 255) as u8;
                    }
                }
            }
        }
        Self::new(self.size, pixels).unwrap_or_else(|| self.clone())
    }

    /// The most present of the vivid colors. `None` for a picture without any.
    pub fn vivid_color(&self) -> Option<Color> {
        const HUES: usize = 24;
        let mut buckets = [[0.0f64; 4]; HUES];
        // A few thousand pixels are enough to tell.
        let step = (self.pixels.len() / 4 / 10_000).max(1);
        for pixel in self.pixels.chunks_exact(4).step_by(step) {
            let [b, g, r, a] = [pixel[0], pixel[1], pixel[2], pixel[3]].map(f64::from);
            let (largest, smallest) = (r.max(g).max(b), r.min(g).min(b));
            let range = largest - smallest;
            if a < 128.0 || range < 24.0 {
                continue;
            }
            let sixth = if largest == r {
                ((g - b) / range).rem_euclid(6.0)
            } else if largest == g {
                (b - r) / range + 2.0
            } else {
                (r - g) / range + 4.0
            };
            // Saturated and bright pixels count more.
            let weight = (range / 255.0) * (range / largest);
            let bucket = &mut buckets[(sixth / 6.0 * HUES as f64) as usize % HUES];
            for (sum, value) in bucket.iter_mut().zip([r, g, b, 1.0]) {
                *sum += value * weight;
            }
        }
        let pixels = (self.pixels.len() / 4).div_ceil(step) as f64;
        let best = buckets.into_iter().max_by(|a, b| a[3].total_cmp(&b[3]))?;
        if best[3] < pixels * 0.01 {
            return None;
        }
        let [r, g, b] = [best[0], best[1], best[2]].map(|sum| (sum / best[3]).round() as u8);
        Some(Color { r, g, b })
    }
}

/// For each of `to` pixels, which of the `from` ones it covers, and how much of the
/// result each of them makes.
fn averages(from: i32, to: i32) -> Vec<Vec<(usize, f32)>> {
    let ratio = f64::from(from) / f64::from(to);
    let part = |i: i32| {
        let (start, end) = (f64::from(i) * ratio, f64::from(i + 1) * ratio);
        let covered = (start.floor() as i32)..(end.ceil() as i32).min(from);
        let weight = |j: i32| {
            let common = end.min(f64::from(j + 1)) - start.max(f64::from(j));
            (j as usize, (common / ratio) as f32)
        };
        covered.map(weight).filter(|(_, weight)| *weight > 0.0).collect()
    };
    (0..to).map(part).collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn image(w: i32, h: i32, pixel: impl Fn(i32, i32) -> [u8; 4]) -> Image {
        let pixels = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        let pixels = pixels.flat_map(|(x, y)| pixel(x, y)).collect();
        Image::new(Size { w, h }, pixels).unwrap()
    }

    #[test]
    fn sizes_must_match() {
        assert!(Image::new(Size { w: 2, h: 2 }, vec![0; 16]).is_some());
        assert!(Image::new(Size { w: 2, h: 2 }, vec![0; 15]).is_none());
        assert!(Image::new(Size { w: 0, h: 2 }, vec![]).is_none());
    }

    #[test]
    fn squares_are_cut_from_the_middle() {
        let wide = image(6, 2, |x, y| [x as u8, y as u8, 0, 255]).square();
        assert_eq!(wide, image(2, 2, |x, y| [x as u8 + 2, y as u8, 0, 255]));
        let tall = image(1, 3, |_, y| [0, y as u8, 0, 255]).square();
        assert_eq!(tall, image(1, 1, |_, _| [0, 1, 0, 255]));
    }

    #[test]
    fn parts_of_a_picture() {
        let whole = image(6, 4, |x, y| [x as u8, y as u8, 0, 255]);
        assert_eq!(whole.crop(2, 1, 3, 2), image(3, 2, |x, y| [x as u8 + 2, y as u8 + 1, 0, 255]));
        assert_eq!(whole.crop(-5, -5, 100, 100), whole);
        assert_eq!(whole.crop(4, 3, 9, 9).size(), Size { w: 2, h: 1 });
        // There is always something.
        assert_eq!(whole.crop(50, 50, 0, 0).size(), Size { w: 1, h: 1 });
        assert_eq!(Image::blank(Size { w: 2, h: 0 }).pixels(), [0; 8]);
    }

    #[test]
    fn shrinking_averages() {
        let stripes = image(4, 4, |x, _| if x % 2 == 0 { [0, 0, 0, 255] } else { [200; 4] });
        let small = stripes.shrunk(Size { w: 2, h: 2 });
        assert_eq!(small, image(2, 2, |_, _| [100, 100, 100, 228]));
        assert_eq!(stripes.shrunk(Size { w: 9, h: 9 }), stripes);
        // Uneven sizes share the pixels in between.
        let three = image(3, 1, |x, _| [x as u8 * 30, 0, 0, 0]);
        assert_eq!(three.shrunk(Size { w: 2, h: 1 }).pixels(), [10, 0, 0, 0, 50, 0, 0, 0]);
    }

    #[test]
    fn stretching() {
        let two = image(2, 1, |x, _| [x as u8 * 100, 0, 0, 255]);
        let wide = two.stretched(Size { w: 4, h: 2 });
        assert_eq!(wide, image(4, 2, |x, _| [[0, 25, 75, 100][x as usize], 0, 0, 255]));
        assert_eq!(two.stretched(Size { w: 1, h: 1 }).pixels(), [50, 0, 0, 255]);
        assert_eq!(two.stretched(two.size()), two);
    }

    #[test]
    fn round_corners() {
        let round = image(40, 40, |_, _| [200, 100, 50, 255]).with_corners(10.0);
        let at = |x: usize, y: usize| round.pixels()[(y * 40 + x) * 4..][..4].to_vec();
        assert_eq!((at(0, 0), at(39, 39)), (vec![0; 4], vec![0; 4]));
        assert_eq!((at(20, 0), at(20, 20)), (vec![200, 100, 50, 255], vec![200, 100, 50, 255]));
        assert_eq!(image(3, 3, |_, _| [9; 4]).with_corners(0.0), image(3, 3, |_, _| [9; 4]));
    }

    #[test]
    fn vivid_colors() {
        // A red spot on a gray picture.
        let spot = |x, y| if x < 5 && y < 5 { [30, 20, 220, 255] } else { [90, 90, 90, 255] };
        assert_eq!(image(20, 20, spot).vivid_color(), Some(Color { r: 220, g: 20, b: 30 }));
        assert_eq!(image(20, 20, |x, _| [x as u8 * 10; 4]).vivid_color(), None);
        assert_eq!(image(8, 8, |_, _| [0; 4]).vivid_color(), None);
    }

    proptest! {
        #[test]
        fn flat_pictures_stay_flat(
            (w, h) in (1..40i32, 1..40i32),
            (to_w, to_h) in (-3..50i32, -3..50i32),
            color: [u8; 4],
        ) {
            let small = image(w, h, |_, _| color).shrunk(Size { w: to_w, h: to_h });
            prop_assert!(small.pixels().chunks_exact(4).all(|pixel| pixel == color));
            let _ = small.square().vivid_color();
        }
    }
}
