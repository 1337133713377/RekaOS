//! A picture that is made step by step, each one in front of the others.

use crate::geometry::Size;
use crate::glass::Shadow;
use crate::image::Image;
use crate::path::{Pair, Path};
use crate::raster::{self, Drawing, Ink};
use crate::symbols::{Symbol, SIDE};

pub struct Sketch {
    size: Size,
    pixels: Vec<u8>,
}

impl Sketch {
    /// Transparent, at first.
    pub fn new(size: Size) -> Self {
        let size = Size { w: size.w.max(1), h: size.h.max(1) };
        Self { size, pixels: vec![0; size.w as usize * size.h as usize * 4] }
    }

    pub fn fill(&mut self, path: &Path, ink: &Ink) {
        self.fill_with(path, (1.0, 1.0), (0.0, 0.0), ink);
    }

    /// The same once it is made larger, then moved.
    pub fn fill_with(&mut self, path: &Path, zoom: Pair, by: Pair, ink: &Ink) {
        if let Some(Drawing { x, y, image }) = raster::draw(path, zoom, by, ink) {
            self.picture(&image, x, y);
        }
    }

    /// Draws a symbol whose square has its corner there.
    pub fn symbol(&mut self, symbol: Symbol, at: Pair, side: f32, ink: &Ink) {
        let (path, even_odd) = symbol.shape();
        let zoom = side / SIDE;
        self.fill_with(&path, (zoom, zoom), at, &Ink { even_odd, ..*ink });
    }

    /// The shadow of a rectangle with round corners.
    pub fn shadow(&mut self, corner: Pair, size: Pair, radius: f32, sigma: f32, opacity: f32) {
        if sigma <= 0.0 {
            return;
        }
        let shadow = Shadow::new(radius, sigma, opacity);
        let side = shadow.image.size().w;
        let (w, h) = (size.0.round() as i32, size.1.round() as i32);
        let (left, top) = (corner.0.round() as i32, corner.1.round() as i32);
        let reach = shadow.reach;
        // The same as the closest point of the picture of the shadow, whose middle is flat.
        let place = |v: i32, length: i32| {
            let whole = length + 2 * reach;
            let cut = shadow.corner.min(whole / 2);
            if v < cut {
                v
            } else if v >= whole - cut {
                side - (whole - v)
            } else {
                shadow.corner
            }
        };
        let source = shadow.image.pixels();
        for y in 0..h + 2 * reach {
            for x in 0..w + 2 * reach {
                let at = (place(y, h) * side + place(x, w)) as usize * 4;
                let pixel = [source[at], source[at + 1], source[at + 2], source[at + 3]];
                self.blend(left - reach + x, top - reach + y, pixel);
            }
        }
    }

    /// Puts a picture in front of the rest, with its corner there.
    pub fn picture(&mut self, image: &Image, x: i32, y: i32) {
        let w = image.size().w as usize;
        for (line, pixels) in image.pixels().chunks_exact(w * 4).enumerate() {
            for (column, pixel) in pixels.chunks_exact(4).enumerate() {
                let pixel = [pixel[0], pixel[1], pixel[2], pixel[3]];
                self.blend(x + column as i32, y + line as i32, pixel);
            }
        }
    }

    fn blend(&mut self, x: i32, y: i32, pixel: [u8; 4]) {
        let inside = (0..self.size.w).contains(&x) && (0..self.size.h).contains(&y);
        if !inside || pixel[3] == 0 {
            return;
        }
        let at = (y as usize * self.size.w as usize + x as usize) * 4;
        let left = 255 - u32::from(pixel[3]);
        for (under, over) in self.pixels[at..at + 4].iter_mut().zip(pixel) {
            *under = (u32::from(over) + (u32::from(*under) * left + 127) / 255).min(255) as u8;
        }
    }

    pub fn finish(self) -> Image {
        Image::new(self.size, self.pixels).unwrap_or_else(|| Image::blank(self.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Color;

    fn pixel(image: &Image, x: i32, y: i32) -> [u8; 4] {
        let at = ((y * image.size().w + x) * 4) as usize;
        image.pixels()[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn one_in_front_of_the_other() {
        let mut sketch = Sketch::new(Size { w: 20, h: 10 });
        let (red, blue) = (Color { r: 200, g: 0, b: 0 }, Color { r: 0, g: 0, b: 200 });
        sketch.fill(&Path::rounded(0.0, 0.0, 10.0, 10.0, 0.0), &Ink::plain(red));
        sketch.fill(&Path::rounded(5.0, 0.0, 10.0, 10.0, 0.0), &Ink::plain(blue.alpha(128)));
        // Out of the picture, there is nothing to do.
        sketch.fill(&Path::rounded(-50.0, -9.0, 10.0, 10.0, 0.0), &Ink::plain(blue));
        let image = sketch.finish();
        assert_eq!(pixel(&image, 2, 5), [0, 0, 200, 255]);
        assert_eq!(pixel(&image, 7, 5), [100, 0, 100, 255]);
        assert_eq!(pixel(&image, 12, 5), [100, 0, 0, 128]);
        assert_eq!(pixel(&image, 18, 5), [0; 4]);
    }

    #[test]
    fn shadows_of_any_size() {
        for (w, h) in [(60.0, 40.0), (8.0, 30.0), (3.0, 3.0)] {
            let mut sketch = Sketch::new(Size { w: 120, h: 100 });
            sketch.shadow((30.0, 30.0), (w, h), 6.0, 5.0, 0.6);
            let image = sketch.finish();
            let alpha = |x: i32, y: i32| pixel(&image, x, y)[3];
            let (cx, cy) = (30 + w as i32 / 2, 30 + h as i32 / 2);
            assert!(alpha(cx, cy) > alpha(30, 30), "{w} {h}");
            assert_eq!(alpha(cx, 2), 0);
            // It is the same on both sides.
            assert_eq!(alpha(25, cy), alpha(30 + w as i32 + 4, cy), "{w} {h}");
        }
    }
}
