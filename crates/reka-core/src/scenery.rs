//! A wallpaper that Reka draws itself, in any size: long folds, one in front of the other,
//! like a river seen from the sky. It has a version for the day and another for the night.

use crate::geometry::Size;
use crate::image::Image;

/// Red, green and blue, from 0 to 1.
type Light = [f32; 3];

const fn light(value: u32) -> Light {
    let [_, r, g, b] = value.to_be_bytes();
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}

fn mix(a: Light, b: Light, part: f32) -> Light {
    let part = part.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

/// What is below a line that waves across the picture.
struct Fold {
    /// Height of its line on the left and on the right, from 0 at the top to 1.
    height: [f32; 2],
    /// Height, length and offset of two waves.
    waves: [[f32; 3]; 2],
    /// On the left, in the middle and on the right, at the line.
    colors: [Light; 3],
    /// The same, further below.
    depths: [Light; 3],
}

impl Fold {
    fn line(&self, x: f32) -> f32 {
        let wave = |[height, length, offset]: [f32; 3]| {
            height * ((x / length + offset) * std::f32::consts::TAU).sin()
        };
        let straight = self.height[0] + (self.height[1] - self.height[0]) * x;
        straight + self.waves.into_iter().map(wave).sum::<f32>()
    }

    fn color(&self, x: f32, depth: f32) -> Light {
        let along = |[a, b, c]: [Light; 3]| {
            // Without a corner in the middle.
            let ease = |t: f32| t * t * (3.0 - 2.0 * t);
            if x < 0.5 {
                mix(a, b, ease(x * 2.0))
            } else {
                mix(b, c, ease(x * 2.0 - 1.0))
            }
        };
        mix(along(self.colors), along(self.depths), depth)
    }
}

struct Scene {
    /// Behind everything, from the top to the first line.
    sky: [Light; 2],
    folds: [Fold; 6],
    /// The shadow of a fold on the one behind it, and how strong it is.
    shadow: Light,
    shade: f32,
    /// How bright its line is.
    shine: f32,
}

const fn colors(left: u32, middle: u32, right: u32) -> [Light; 3] {
    [light(left), light(middle), light(right)]
}

const NIGHT: Scene = Scene {
    sky: [light(0x0a1036), light(0x3a2b86)],
    folds: [
        Fold {
            height: [0.30, 0.16],
            waves: [[0.060, 1.10, 0.10], [0.018, 0.47, 0.30]],
            colors: colors(0x3d4fd0, 0x7a4fe0, 0xd15bc8),
            depths: colors(0x24309a, 0x4a2da6, 0x8a2f94),
        },
        Fold {
            height: [0.36, 0.36],
            waves: [[0.075, 1.30, 0.42], [0.020, 0.52, 0.05]],
            colors: colors(0x2f7df0, 0x5b5bf0, 0xf0609c),
            depths: colors(0x1a4cbc, 0x3b32b0, 0xa93a86),
        },
        Fold {
            height: [0.56, 0.46],
            waves: [[0.070, 1.05, 0.78], [0.022, 0.61, 0.62]],
            colors: colors(0x27b4e6, 0x3f74f2, 0xa25cf0),
            depths: colors(0x1467b8, 0x2743bd, 0x5a2fb0),
        },
        Fold {
            height: [0.66, 0.68],
            waves: [[0.060, 0.95, 0.15], [0.018, 0.43, 0.88]],
            colors: colors(0x3ad6d2, 0x2f8df0, 0x6a55ee),
            depths: colors(0x117a9e, 0x1b4db8, 0x3426a0),
        },
        Fold {
            height: [0.84, 0.76],
            waves: [[0.050, 1.20, 0.55], [0.014, 0.55, 0.20]],
            colors: colors(0x1f6fd0, 0x2b48c4, 0x3a2fa8),
            depths: colors(0x0d3d86, 0x142778, 0x1b1766),
        },
        Fold {
            height: [0.93, 0.97],
            waves: [[0.035, 0.90, 0.92], [0.010, 0.38, 0.45]],
            colors: colors(0x163f96, 0x1a2a80, 0x20206c),
            depths: colors(0x081e52, 0x0a1448, 0x0d0f3c),
        },
    ],
    shadow: light(0x05051a),
    shade: 0.52,
    shine: 0.26,
};

const DAY: Scene = Scene {
    sky: [light(0x8ec9f5), light(0xf6dcd2)],
    folds: [
        Fold {
            height: [0.30, 0.16],
            waves: [[0.060, 1.10, 0.10], [0.018, 0.47, 0.30]],
            colors: colors(0xb9d8ff, 0xd9ccff, 0xffd0dc),
            depths: colors(0x8fb8f6, 0xb39df2, 0xf5a3bd),
        },
        Fold {
            height: [0.36, 0.36],
            waves: [[0.075, 1.30, 0.42], [0.020, 0.52, 0.05]],
            colors: colors(0x9cd2ff, 0xb9b6ff, 0xffb5a8),
            depths: colors(0x5fa6f2, 0x8a7ff0, 0xf2828c),
        },
        Fold {
            height: [0.56, 0.46],
            waves: [[0.070, 1.05, 0.78], [0.022, 0.61, 0.62]],
            colors: colors(0x8eeaf2, 0x86b8ff, 0xd9a8ff),
            depths: colors(0x43b7dc, 0x4c82ee, 0xa06ee8),
        },
        Fold {
            height: [0.66, 0.68],
            waves: [[0.060, 0.95, 0.15], [0.018, 0.43, 0.88]],
            colors: colors(0xa6f5e0, 0x7cc8ff, 0x9f9cff),
            depths: colors(0x4cc9c4, 0x3b8df0, 0x6660e6),
        },
        Fold {
            height: [0.84, 0.76],
            waves: [[0.050, 1.20, 0.55], [0.014, 0.55, 0.20]],
            colors: colors(0x63c4f4, 0x5a94f6, 0x7a78f0),
            depths: colors(0x2a86d6, 0x2f5cd8, 0x4a44c8),
        },
        Fold {
            height: [0.93, 0.97],
            waves: [[0.035, 0.90, 0.92], [0.010, 0.38, 0.45]],
            colors: colors(0x4aa0ea, 0x4576e2, 0x5a5ad6),
            depths: colors(0x1f64b8, 0x2446b0, 0x3230a0),
        },
    ],
    shadow: light(0x4a55b8),
    shade: 0.30,
    shine: 0.34,
};

/// Draws it. Every size shows the same thing.
pub fn scenery(size: Size, is_light: bool) -> Image {
    let (w, h) = (size.w.max(1), size.h.max(1));
    let scene = if is_light { &DAY } else { &NIGHT };
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    let lines: Vec<[f32; 6]> = (0..w)
        .map(|x| {
            let x = (x as f32 + 0.5) / w as f32;
            std::array::from_fn(|i| scene.folds[i].line(x))
        })
        .collect();
    // Soft, but not blurred: an edge is about as wide as a pixel of a normal screen.
    let sharpness = h as f32;
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let lines = &lines[x as usize];
            let mut color = mix(scene.sky[0], scene.sky[1], (v / lines[0].max(0.05)).powf(1.3));
            for (i, fold) in scene.folds.iter().enumerate() {
                let below = v - lines[i];
                // What comes in front darkens what is behind, more and more towards its line.
                let shadow = scene.shade * (below.min(0.0) / 0.085).exp();
                color = mix(color, scene.shadow, shadow);
                let part = (below * sharpness + 0.5).clamp(0.0, 1.0);
                if part > 0.0 {
                    let depth = 1.0 - (-below.max(0.0) / 0.22).exp();
                    let shine = scene.shine * (-below.max(0.0) / 0.012).exp();
                    let front = mix(fold.color(u, depth), [1.0; 3], shine);
                    color = mix(color, front, part);
                }
            }
            // Without steps between close colors.
            let noise = (dither(x, y) - 0.5) / 255.0;
            let at = (y as usize * w as usize + x as usize) * 4;
            let value = |v: f32| ((v + noise) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            pixels[at..at + 4].copy_from_slice(&[
                value(color[2]),
                value(color[1]),
                value(color[0]),
                255,
            ]);
        }
    }
    let size = Size { w, h };
    Image::new(size, pixels).unwrap_or_else(|| Image::blank(size))
}

/// Looks random, without big patches.
fn dither(x: i32, y: i32) -> f32 {
    let v = 52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract();
    v.fract()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glass::color_of;

    #[test]
    fn day_and_night() {
        let size = Size { w: 160, h: 90 };
        let brightness = |is_light| {
            let c = color_of(&scenery(size, is_light), 0, 0, 160, 90);
            u32::from(c.r) + u32::from(c.g) + u32::from(c.b)
        };
        assert!(brightness(true) > brightness(false) + 150);
        let picture = scenery(size, false);
        assert_eq!(picture.size(), size);
        assert!(picture.pixels().chunks_exact(4).all(|p| p[3] == 255));
        assert_eq!(scenery(Size { w: 0, h: -3 }, true).size(), Size { w: 1, h: 1 });
    }

    #[test]
    fn the_same_in_every_size() {
        let large = scenery(Size { w: 640, h: 360 }, false).shrunk(Size { w: 64, h: 36 });
        let small = scenery(Size { w: 64, h: 36 }, false);
        let far =
            |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        let sum: u64 = far(large.pixels(), small.pixels());
        assert!(sum / (64 * 36 * 4) < 6, "{sum}");
    }
}
