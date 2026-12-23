//! Pictures: album covers and application icons.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::config::Color;
use crate::geometry::Size;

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
