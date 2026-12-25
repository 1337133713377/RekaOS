//! Where the wallpaper goes on the screens: what is behind a panel can be known without
//! looking at the screen, where other things may be in front.

use crate::config::Color;
use crate::geometry::{Rect, Size};
use crate::glass::blurred;
use crate::image::Image;

/// How a picture covers a screen, in the words of the settings of Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// As it is, in the middle.
    Center,
    /// As it is, again and again.
    Tile,
    /// Its shape changes.
    Stretch,
    /// Whole, with something around it.
    Fit,
    /// Without its sides, if they do not fit.
    #[default]
    Fill,
    /// The same across all the screens.
    Span,
}

impl Fit {
    /// From the two settings of the system.
    pub fn from_settings(style: &str, tile: &str) -> Self {
        match (style.trim(), tile.trim()) {
            (_, "1") => Self::Tile,
            ("0", _) => Self::Center,
            ("2", _) => Self::Stretch,
            ("6", _) => Self::Fit,
            ("22", _) => Self::Span,
            _ => Self::Fill,
        }
    }
}

/// The wallpaper, as large as needed to look like it.
#[derive(Clone, Debug, PartialEq)]
pub struct Backing {
    /// Maybe smaller than the real one.
    pub image: Option<Image>,
    /// Of the real one.
    pub size: Size,
    pub fit: Fit,
    /// Around it, or everywhere.
    pub color: Color,
}

/// In pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Backing {
    pub fn plain(color: Color) -> Self {
        Self { image: None, size: Size::default(), fit: Fit::default(), color }
    }

    /// Where the picture goes on a monitor, `all` being the area of all of them.
    fn place(&self, monitor: Rect, all: Rect) -> Area {
        let (w, h) = (f64::from(self.size.w.max(1)), f64::from(self.size.h.max(1)));
        let within = if self.fit == Fit::Span { all } else { monitor };
        let (left, top) = (f64::from(within.x), f64::from(within.y));
        let (width, height) = (f64::from(within.w), f64::from(within.h));
        let (wide, high) = (width / w, height / h);
        let zoom = match self.fit {
            Fit::Tile => return Area { x: f64::from(all.x), y: f64::from(all.y), w, h },
            Fit::Stretch => return Area { x: left, y: top, w: width, h: height },
            Fit::Center => 1.0,
            Fit::Fit => wide.min(high),
            Fit::Fill | Fit::Span => wide.max(high),
        };
        let (w, h) = (w * zoom, h * zoom);
        Area { x: left + (width - w) / 2.0, y: top + (height - h) / 2.0, w, h }
    }

    /// What a part of a monitor looks like without any window. The picture is `down` times
    /// smaller than that part.
    pub fn view(&self, part: Rect, monitor: Rect, all: Rect, down: i32) -> Image {
        let down = down.max(1);
        let small = |length: i32| ((length + down - 1) / down).max(1);
        let size = Size { w: small(part.w), h: small(part.h) };
        let around = [self.color.b, self.color.g, self.color.r, 255];
        let Some(image) = &self.image else {
            let pixels = around.repeat(size.w as usize * size.h as usize);
            return Image::new(size, pixels).unwrap_or_else(|| Image::blank(size));
        };
        let place = self.place(monitor, all);
        let Size { w, h } = image.size();
        // From the screen to the picture, along one direction: two neighbors, and how much of
        // the second one. `None` outside.
        let line = |start: i32, count: i32, at: f64, length: f64, side: i32| -> Vec<_> {
            let find = |i: i32| {
                let pixel = f64::from(start) + (f64::from(i) + 0.5) * f64::from(down);
                let mut v = (pixel - at) / length;
                if self.fit == Fit::Tile {
                    v = v.rem_euclid(1.0);
                }
                if !(0.0..1.0).contains(&v) {
                    return None;
                }
                let v = (v * f64::from(side) - 0.5).clamp(0.0, f64::from(side - 1));
                Some((v as usize, (v as usize + 1).min(side as usize - 1), v.fract() as f32))
            };
            (0..count).map(find).collect()
        };
        let columns = line(part.x, size.w, place.x, place.w, w);
        let lines = line(part.y, size.h, place.y, place.h, h);
        let source = image.pixels();
        let draw = |lines: &[Option<(usize, usize, f32)>]| {
            let mut pixels = Vec::with_capacity(size.w as usize * lines.len() * 4);
            for line in lines {
                for column in &columns {
                    let (Some((y0, y1, fy)), Some((x0, x1, fx))) = (line, column) else {
                        pixels.extend(around);
                        continue;
                    };
                    for (channel, back) in around.iter().enumerate() {
                        let read = |x: usize, y: usize, channel: usize| {
                            f32::from(source[(y * w as usize + x) * 4 + channel])
                        };
                        let mix = |channel: usize| {
                            let top =
                                read(*x0, *y0, channel) * (1.0 - fx) + read(*x1, *y0, channel) * fx;
                            let low =
                                read(*x0, *y1, channel) * (1.0 - fx) + read(*x1, *y1, channel) * fx;
                            top * (1.0 - fy) + low * fy
                        };
                        // Pictures may have holes.
                        let value = mix(channel) + f32::from(*back) * (1.0 - mix(3) / 255.0);
                        pixels.push((value + 0.5).min(255.0) as u8);
                    }
                }
            }
            pixels
        };
        // A whole screen is a lot for one processor.
        const ENOUGH: usize = 200_000;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let is_large = size.w as usize * lines.len() > ENOUGH;
        let share = lines.len().div_ceil(if is_large { threads } else { 1 });
        let pixels = if share < lines.len() {
            std::thread::scope(|scope| {
                let parts: Vec<_> =
                    lines.chunks(share).map(|lines| scope.spawn(|| draw(lines))).collect();
                parts.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
            })
        } else {
            draw(&lines)
        };
        Image::new(size, pixels).unwrap_or_else(|| Image::blank(size))
    }

    /// A whole monitor out of focus, and darker: behind something that covers it.
    pub fn out_of_focus(&self, monitor: Rect, all: Rect) -> Image {
        /// A blur does not need many pixels.
        const DOWN: i32 = 8;
        const SIGMA: f32 = 64.0;
        const LIGHT: u32 = 176;
        let small = blurred(&self.view(monitor, monitor, all, DOWN), SIGMA / DOWN as f32);
        let mut pixels = small.pixels().to_vec();
        for pixel in pixels.chunks_exact_mut(4) {
            for value in &mut pixel[..3] {
                *value = (u32::from(*value) * LIGHT / 255) as u8;
            }
        }
        let size = small.size();
        let image = Image::new(size, pixels);
        let dark = Self { image, size, fit: Fit::Stretch, color: self.color };
        dark.view(monitor, monitor, monitor, 1)
    }

    /// The average color of a part of a monitor.
    pub fn color(&self, part: Rect, monitor: Rect, all: Rect) -> Color {
        if self.image.is_none() {
            return self.color;
        }
        let view = self.view(part, monitor, all, (part.w.min(part.h) / 4).max(1));
        let Size { w, h } = view.size();
        crate::glass::color_of(&view, 0, 0, w, h)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const BLUE: Color = Color { r: 0, g: 0, b: 255 };
    const SCREEN: Rect = Rect::new(0, 0, 200, 100);

    /// Red on its left half, and green on the other one.
    fn backing(w: i32, h: i32, fit: Fit) -> Backing {
        let pixel = |x: i32| if x < w / 2 { [0, 0, 255, 255] } else { [0, 255, 0, 255] };
        let pixels = (0..h).flat_map(|_| (0..w).flat_map(pixel)).collect();
        let size = Size { w, h };
        Backing { image: Image::new(size, pixels), size, fit, color: BLUE }
    }

    /// The colors along the middle of the screen, by their first letters.
    fn colors(backing: &Backing, count: i32) -> String {
        let view = backing.view(SCREEN, SCREEN, SCREEN, 1);
        let letter = |i: i32| {
            let at = ((50 * 200 + 200 * i / count + 200 / count / 2) * 4) as usize;
            match view.pixels()[at..at + 3] {
                [_, _, red] if red > 200 => 'r',
                [_, green, _] if green > 200 => 'g',
                _ => 'b',
            }
        };
        (0..count).map(letter).collect()
    }

    #[test]
    fn pictures_cover_the_screen_in_many_ways() {
        // Twice as high as it is wide.
        let tall = |fit| colors(&backing(50, 100, fit), 8);
        assert_eq!(tall(Fit::Fit), "bbbrgbbb");
        assert_eq!(tall(Fit::Center), "bbbrgbbb");
        assert_eq!(tall(Fit::Fill), "rrrrgggg");
        assert_eq!(tall(Fit::Stretch), "rrrrgggg");
        assert_eq!(tall(Fit::Tile), "rgrgrgrg");
        // Only its middle remains.
        let wide = |fit| colors(&backing(800, 100, fit), 8);
        assert_eq!((wide(Fit::Fill), wide(Fit::Fit)), ("rrrrgggg".into(), "rrrrgggg".into()));
        // Across two screens, the first one only has the left of it.
        let two = Rect::new(0, 0, 400, 100);
        let span = backing(400, 100, Fit::Span);
        assert_eq!(span.color(SCREEN, SCREEN, two), Color { r: 255, g: 0, b: 0 });
        assert_eq!(Backing::plain(BLUE).color(SCREEN, SCREEN, two), BLUE);
    }

    #[test]
    fn large_views_are_the_same() {
        // Drawn by several processors, or by one.
        let picture = backing(300, 200, Fit::Fill);
        let screen = Rect::new(0, 0, 800, 600);
        let whole = picture.view(screen, screen, screen, 1);
        let line = picture.view(Rect::new(0, 411, 800, 1), screen, screen, 1);
        assert_eq!(whole.crop(0, 411, 800, 1).pixels(), line.pixels());
    }

    #[test]
    fn settings_of_windows() {
        let fit = Fit::from_settings;
        assert_eq!(
            (fit("10", "0"), fit("0", "1"), fit("0", "0")),
            (Fit::Fill, Fit::Tile, Fit::Center)
        );
        assert_eq!((fit("22", "0"), fit("", "")), (Fit::Span, Fit::Fill));
    }

    #[test]
    fn holes_show_what_is_behind() {
        let image = Image::blank(Size { w: 4, h: 4 });
        let holes = Backing { image: Some(image), ..backing(4, 4, Fit::Fill) };
        assert_eq!(holes.color(SCREEN, SCREEN, SCREEN), BLUE);
    }

    proptest! {
        #[test]
        fn any_part_can_be_seen(
            (x, y) in (-500i32..500, -500i32..500), (w, h) in (1i32..300, 1i32..300),
            down in 1i32..9, fit in 0usize..6,
        ) {
            let fits = [Fit::Center, Fit::Tile, Fit::Stretch, Fit::Fit, Fit::Fill, Fit::Span];
            let view = backing(30, 20, fits[fit]).view(Rect::new(x, y, w, h), SCREEN, SCREEN, down);
            let expected = Size { w: (w + down - 1) / down, h: (h + down - 1) / down };
            prop_assert_eq!(view.size(), expected);
        }
    }
}
