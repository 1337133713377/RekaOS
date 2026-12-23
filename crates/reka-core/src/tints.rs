//! Themes made from a picture: the wallpaper.

use std::f64::consts::TAU;

use crate::config::Color;
use crate::image::Image;
use crate::theme::{legible, Palette};

/// A color the way it is perceived (OKLCH), so that changing its hue does not make it
/// lighter or darker.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lch {
    /// From 0 (black) to 1 (white).
    lightness: f64,
    /// 0 for a gray, about 0.3 at most.
    chroma: f64,
    /// In radians.
    hue: f64,
}

impl From<Color> for Lch {
    fn from(color: Color) -> Self {
        let [r, g, b] = [color.r, color.g, color.b].map(|v| {
            let v = f64::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_994_7 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        let lightness = 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s;
        let a = 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s;
        let b = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s;
        Self { lightness, chroma: a.hypot(b), hue: b.atan2(a).rem_euclid(TAU) }
    }
}

impl Lch {
    /// As vivid as the screen can show it.
    fn to_color(self) -> Color {
        let (mut low, mut high) = (0.0, self.chroma);
        if let Some(color) = self.rgb(high) {
            return color;
        }
        for _ in 0..12 {
            let middle = (low + high) / 2.0;
            if self.rgb(middle).is_some() {
                low = middle;
            } else {
                high = middle;
            }
        }
        // Grays always exist.
        self.rgb(low).unwrap_or_default()
    }

    /// `None` if screens cannot show it.
    fn rgb(self, chroma: f64) -> Option<Color> {
        let (sin, cos) = self.hue.sin_cos();
        let (a, b) = (chroma * cos, chroma * sin);
        let cube = |v: f64| v * v * v;
        let l = cube(self.lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b);
        let m = cube(self.lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b);
        let s = cube(self.lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b);
        let linear = [
            4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
            -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
            -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_700_9 * s,
        ];
        // The roundings of the matrices put white slightly outside.
        if linear.iter().any(|v| !(-0.001..=1.001).contains(v)) {
            return None;
        }
        let [r, g, b] = linear.map(|v| {
            let v = v.clamp(0.0, 1.0);
            let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (v * 255.0).round() as u8
        });
        Some(Color { r, g, b })
    }
}

/// How far two hues are, up to half a turn.
fn distance(a: f64, b: f64) -> f64 {
    let turn = (a - b).rem_euclid(TAU);
    turn.min(TAU - turn)
}

/// One color of a picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tint {
    hue: f64,
    chroma: f64,
}

/// What stands out in a picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tints {
    /// The most present of its colors, unless it is gray.
    main: Option<Tint>,
    /// Another one, if there is one that is really different.
    second: Option<Tint>,
}

const HUES: usize = 36;

impl Tints {
    /// Of a single color.
    pub fn plain(color: Color) -> Self {
        let Lch { chroma, hue, .. } = color.into();
        Self { main: (chroma > 0.02).then_some(Tint { hue, chroma }), second: None }
    }

    pub fn of(image: &Image) -> Self {
        // For each part of the wheel: the position of its colors, and how much there is.
        let mut wheel = [[0.0f64; 4]; HUES];
        let mut seen = 0.0;
        // More would not change anything.
        let step = (image.pixels().len() / 4 / 20_000).max(1);
        for pixel in image.pixels().chunks_exact(4).step_by(step) {
            seen += 1.0;
            let color = Lch::from(Color { r: pixel[2], g: pixel[1], b: pixel[0] });
            // Very dark and very light ones do not look colored.
            let visible = (color.lightness.min(1.0 - color.lightness) / 0.25).min(1.0);
            if color.chroma < 0.03 || visible <= 0.0 {
                continue;
            }
            let weight = color.chroma * visible;
            let part = &mut wheel[(color.hue / TAU * HUES as f64) as usize % HUES];
            let (sin, cos) = color.hue.sin_cos();
            for (sum, v) in part.iter_mut().zip([cos, sin, color.chroma, 1.0]) {
                *sum += v * weight;
            }
        }
        // Neighbors help each other: one color covers more than one part.
        let around = |i: usize| {
            [HUES - 1, 0, 1].into_iter().fold([0.0; 4], |mut sums, offset| {
                let part = &wheel[(i + offset) % HUES];
                sums.iter_mut().zip(part).for_each(|(sum, v)| *sum += v);
                sums
            })
        };
        let found: Vec<(Tint, f64)> = (0..HUES)
            .map(around)
            .filter(|[.., weight]| *weight > 0.0)
            .map(|[cos, sin, chroma, weight]| {
                let hue = sin.atan2(cos).rem_euclid(TAU);
                (Tint { hue, chroma: chroma / weight }, weight)
            })
            .collect();
        let best = |among: &dyn Fn(&Tint) -> bool, least: f64| {
            let enough = found.iter().filter(|(tint, weight)| among(tint) && *weight > least);
            enough.max_by(|a, b| a.1.total_cmp(&b.1)).copied()
        };
        // In a black and white picture, a few pixels do not matter.
        let main = best(&|_| true, seen * 0.001);
        let second = main.and_then(|(main, weight)| {
            best(&|tint| distance(tint.hue, main.hue) > TAU / 8.0, weight * 0.12)
        });
        Self { main: main.map(|(tint, _)| tint), second: second.map(|(tint, _)| tint) }
    }

    /// Everything takes a little of the main color. The rest looks like the other themes.
    pub fn palette(&self, is_light: bool) -> Palette {
        let main = self.main.unwrap_or_default();
        // Nothing should look more colored than the picture.
        let tinted = |lightness: f64, chroma: f64, tint: Tint| {
            let chroma = chroma * (tint.chroma / 0.09).min(1.0);
            Lch { lightness, chroma, hue: tint.hue }.to_color()
        };
        let second = self.second.unwrap_or(Tint {
            // Like going from blue to purple.
            hue: main.hue + TAU / 8.0,
            chroma: main.chroma,
        });
        // An accent is worth nothing if it is not vivid.
        let accent = |lightness: f64, tint: Tint, (least, most): (f64, f64)| {
            let chroma = if self.main.is_some() { tint.chroma.clamp(least, most) } else { 0.0 };
            Lch { lightness, chroma, hue: tint.hue }.to_color()
        };
        let red = Tint { hue: 0.35, chroma: 1.0 };
        let palette = if is_light {
            Palette {
                base: tinted(0.905, 0.018, main),
                surface: tinted(0.96, 0.010, main),
                overlay: tinted(0.81, 0.028, main),
                text: tinted(0.40, 0.045, main),
                muted: tinted(0.53, 0.040, main),
                accent: accent(0.53, main, (0.13, 0.22)),
                accent2: accent(0.56, second, (0.13, 0.22)),
                warning: tinted(0.54, 0.20, red),
            }
        } else {
            Palette {
                base: tinted(0.175, 0.020, main),
                surface: tinted(0.235, 0.030, main),
                overlay: tinted(0.40, 0.040, main),
                text: tinted(0.90, 0.025, main),
                muted: tinted(0.70, 0.035, main),
                accent: accent(0.78, main, (0.10, 0.15)),
                accent2: accent(0.76, second, (0.10, 0.15)),
                warning: tinted(0.72, 0.15, red),
            }
        };
        Palette {
            text: legible(palette.text, palette.surface, 7.0),
            muted: legible(palette.muted, palette.surface, 4.6),
            accent: legible(palette.accent, palette.surface, 4.5),
            accent2: legible(palette.accent2, palette.surface, 3.0),
            warning: legible(palette.warning, palette.surface, 4.5),
            ..palette
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::geometry::Size;
    use crate::theme::tests::check_readable;

    fn color(value: u32) -> Color {
        let [_, r, g, b] = value.to_be_bytes();
        Color { r, g, b }
    }

    /// Each color covers as many lines of ten pixels as it is said.
    fn picture(parts: &[(u32, usize)]) -> Image {
        let pixels: Vec<u8> = parts
            .iter()
            .flat_map(|(value, lines)| {
                let Color { r, g, b } = color(*value);
                [b, g, r, 255].repeat(lines * 10)
            })
            .collect();
        let lines: usize = parts.iter().map(|(_, lines)| lines).sum();
        Image::new(Size { w: 10, h: lines as i32 }, pixels).unwrap()
    }

    fn hue(color: Color) -> f64 {
        Lch::from(color).hue.to_degrees()
    }

    #[test]
    fn known_colors() {
        let red = Lch::from(color(0xff0000));
        assert!((red.lightness - 0.628).abs() < 0.001, "{red:?}");
        assert!((red.chroma - 0.2577).abs() < 0.001, "{red:?}");
        assert!((red.hue.to_degrees() - 29.23).abs() < 0.1, "{red:?}");
        assert!(Lch::from(color(0x808080)).chroma < 1e-4);
        assert_eq!(Lch::from(color(0xffffff)).to_color(), color(0xffffff));
        assert_eq!(Lch::from(color(0)).to_color(), color(0));
        // Too vivid for a screen, but still blue.
        let blue = Lch { lightness: 0.8, chroma: 0.4, hue: 4.6 }.to_color();
        assert!((hue(blue) - 4.6f64.to_degrees()).abs() < 3.0, "{blue:?}");
    }

    #[test]
    fn the_colors_of_a_picture() {
        // A beach: a lot of sky, some sand, and a black border.
        let beach = Tints::of(&picture(&[(0, 30), (0x4aa3df, 50), (0xe2b76f, 20)]));
        let main = beach.main.unwrap().hue.to_degrees();
        assert!((main - hue(color(0x4aa3df))).abs() < 2.0, "{main}");
        let second = beach.second.unwrap().hue.to_degrees();
        assert!((second - hue(color(0xe2b76f))).abs() < 2.0, "{second}");
        let palette = beach.palette(false);
        assert!((hue(palette.accent) - main).abs() < 4.0);
        assert!((hue(palette.accent2) - second).abs() < 4.0);

        // Only one color, and a detail: they do not make two.
        let sky = Tints::of(&picture(&[(0x4aa3df, 99), (0xe2b76f, 1)]));
        assert_eq!(sky.second, None);
        // Neither does the same one, lighter.
        assert_eq!(Tints::of(&picture(&[(0x4aa3df, 5), (0x7ac0ee, 5)])).second, None);
        // Reds are on both sides of the start of the wheel.
        let reds = Tints::of(&picture(&[(0xd1204f, 10), (0xe02a2a, 10), (0x2a50e0, 11)]));
        let main = reds.main.unwrap().hue.to_degrees();
        assert!(!(40.0..=330.0).contains(&main), "{main}");
    }

    #[test]
    fn gray_pictures_make_gray_themes() {
        let gray = Tints::of(&picture(&[(0x101010, 50), (0xc0c0c0, 50)]));
        assert_eq!(gray, Tints::default());
        assert_eq!(gray, Tints::plain(color(0x404040)));
        let palette = gray.palette(false);
        for color in [palette.base, palette.surface, palette.text, palette.accent] {
            assert!(color.r.abs_diff(color.b) <= 1 && color.r.abs_diff(color.g) <= 1, "{color:?}");
        }
        assert_ne!(palette.warning.r, palette.warning.b);
        assert!(Tints::plain(color(0x0078d4)).main.is_some());
    }

    proptest! {
        #[test]
        fn always_readable(
            parts in prop::collection::vec((0u32..0x100_0000, 1usize..20), 1..8),
            is_light: bool,
        ) {
            let palette = Tints::of(&picture(&parts)).palette(is_light);
            check_readable("a picture", &palette);
        }

        #[test]
        fn colors_survive(value in 0u32..0x100_0000) {
            let (before, after) = (color(value), Lch::from(color(value)).to_color());
            let close = |a: u8, b: u8| a.abs_diff(b) <= 1;
            prop_assert!(
                close(before.r, after.r) && close(before.g, after.g) && close(before.b, after.b),
                "{before:?} {after:?}"
            );
        }
    }
}
