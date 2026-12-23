//! How loud a sound is at each pitch, to draw music.

use std::f32::consts::TAU;
use std::time::Duration;

/// How many pitches are told apart.
pub const BARS: usize = 8;

/// From 0 to 100, from low to high pitches.
pub type Levels = [u8; BARS];

/// Samples that are looked at together: 43 ms, at 48000 per second.
const SIZE: usize = 2048;
/// The pitches that are displayed, in hertz.
const LOWEST: f32 = 50.0;
const HIGHEST: f32 = 10_000.0;
/// Between what is as high as possible and what is not displayed, in decibels.
const RANGE: f32 = 30.0;
/// Most music is quieter at high pitches. In decibels per octave.
const TILT: f32 = 1.5;
/// The loudest pitch is as high as possible, even in quiet music, but not in silence.
const QUIETEST: f32 = -54.0;
/// How fast one gets used to quieter music, in decibels per second.
const ADAPTATION: f32 = 5.0;
/// Going down takes this long, from the top.
const FALL: Duration = Duration::from_millis(450);
/// Going up is almost immediate.
const RISE: Duration = Duration::from_millis(25);

/// Listens to one channel.
#[derive(Clone, Debug)]
pub struct Spectrum {
    /// The last ones, as a ring.
    samples: Vec<f32>,
    next: usize,
    /// Fades the ends of what is looked at. They would sound like clicks otherwise.
    window: Vec<f32>,
    /// Frequencies of each bar, as indices in the transform.
    bands: [(usize, usize); BARS],
    /// In decibels, what is displayed as high as possible.
    reference: f32,
    /// From 0 to 1.
    heights: [f32; BARS],
}

impl Spectrum {
    /// With the number of samples per second.
    pub fn new(rate: u32) -> Self {
        let step = rate.max(1) as f32 / SIZE as f32;
        let edge = |n: usize| {
            let frequency = LOWEST * (HIGHEST / LOWEST).powf(n as f32 / BARS as f32);
            ((frequency / step).round() as usize).clamp(1, SIZE / 2 - 1)
        };
        Self {
            samples: vec![0.0; SIZE],
            next: 0,
            window: (0..SIZE).map(|n| 0.5 - 0.5 * (TAU * n as f32 / SIZE as f32).cos()).collect(),
            bands: std::array::from_fn(|n| (edge(n), edge(n + 1).max(edge(n) + 1))),
            reference: QUIETEST,
            heights: [0.0; BARS],
        }
    }

    /// Hears one more sample, usually between -1 and 1.
    pub fn push(&mut self, sample: f32) {
        self.samples[self.next] = if sample.is_finite() { sample.clamp(-4.0, 4.0) } else { 0.0 };
        self.next = (self.next + 1) % SIZE;
    }

    /// What to display, this long after the last time.
    pub fn levels(&mut self, elapsed: Duration) -> Levels {
        let elapsed = elapsed.as_secs_f32().min(1.0);
        let volumes = self.volumes();
        let loudest = volumes.iter().copied().fold(f32::MIN, f32::max);
        self.reference = (self.reference - ADAPTATION * elapsed).max(loudest).max(QUIETEST);
        let rise = 1.0 - (-elapsed / RISE.as_secs_f32()).exp();
        for (height, volume) in self.heights.iter_mut().zip(volumes) {
            let target = (1.0 + (volume - self.reference) / RANGE).clamp(0.0, 1.0);
            *height = if target > *height {
                *height + (target - *height) * rise
            } else {
                (*height - elapsed / FALL.as_secs_f32()).max(target)
            };
        }
        self.heights.map(|height| (height * 100.0).round() as u8)
    }

    /// Of each bar, in decibels. The loudest pure tone is at 0, without the tilt.
    fn volumes(&self) -> [f32; BARS] {
        let (old, new) = (&self.samples[self.next..], &self.samples[..self.next]);
        let samples = old.iter().chain(new).zip(&self.window);
        let mut real: Vec<f32> = samples.map(|(sample, weight)| sample * weight).collect();
        let mut imaginary = vec![0.0; SIZE];
        transform(&mut real, &mut imaginary);
        // The window spreads a tone over three frequencies.
        let full = (SIZE as f32 / 4.0).powi(2) * 1.5;
        std::array::from_fn(|n| {
            let (start, end) = self.bands[n];
            let power: f32 = (start..end).map(|k| real[k].powi(2) + imaginary[k].powi(2)).sum();
            let octaves = (HIGHEST / LOWEST).log2() * n as f32 / BARS as f32;
            10.0 * (power / full + 1e-12).log10() + TILT * octaves
        })
    }
}

/// The Fourier transform, in place, of a number of values that is a power of two.
fn transform(real: &mut [f32], imaginary: &mut [f32]) {
    let count = real.len();
    debug_assert!(count.is_power_of_two() && count > 1 && imaginary.len() == count);
    let shift = usize::BITS - count.trailing_zeros();
    for i in 0..count {
        let j = i.reverse_bits() >> shift;
        if i < j {
            real.swap(i, j);
            imaginary.swap(i, j);
        }
    }
    let mut half = 1;
    while half < count {
        for k in 0..half {
            let (sin, cos) = (-TAU * k as f32 / (2 * half) as f32).sin_cos();
            for a in (k..count).step_by(2 * half) {
                let b = a + half;
                let r = real[b] * cos - imaginary[b] * sin;
                let i = real[b] * sin + imaginary[b] * cos;
                (real[b], imaginary[b]) = (real[a] - r, imaginary[a] - i);
                (real[a], imaginary[a]) = (real[a] + r, imaginary[a] + i);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const RATE: u32 = 48_000;
    const FRAME: Duration = Duration::from_millis(31);

    /// Listens to a tone for some time.
    fn hear(spectrum: &mut Spectrum, frequency: f32, volume: f32, time: Duration) -> Levels {
        let mut levels = [0; BARS];
        let frames = (time.as_secs_f32() / FRAME.as_secs_f32()).ceil() as usize;
        let samples = (FRAME.as_secs_f32() * RATE as f32) as usize;
        for frame in 0..frames {
            for n in frame * samples..(frame + 1) * samples {
                let turns = f64::from(frequency) * n as f64 / f64::from(RATE);
                spectrum.push(volume * (turns.fract() as f32 * TAU).sin());
            }
            levels = spectrum.levels(FRAME);
        }
        levels
    }

    const SECOND: Duration = Duration::from_secs(1);

    fn highest(levels: Levels) -> usize {
        (0..BARS).max_by_key(|n| levels[*n]).unwrap()
    }

    #[test]
    fn each_pitch_has_its_place() {
        let ratio = (HIGHEST / LOWEST).powf(1.0 / BARS as f32);
        for bar in 0..BARS {
            let middle = LOWEST * ratio.powf(bar as f32 + 0.5);
            let levels = hear(&mut Spectrum::new(RATE), middle, 0.5, SECOND);
            assert_eq!(highest(levels), bar, "{middle} Hz: {levels:?}");
            assert_eq!(levels[bar], 100, "{levels:?}");
            // Those that are far away do not move.
            let is_far = |n: usize| n.abs_diff(bar) > 1;
            assert!((0..BARS).filter(|n| is_far(*n)).all(|n| levels[n] < 20), "{levels:?}");
        }
    }

    #[test]
    fn quiet_music_moves_too() {
        let mut spectrum = Spectrum::new(RATE);
        assert_eq!(hear(&mut spectrum, 440.0, 0.01, SECOND)[3], 100);
        // Not what nobody can hear.
        let levels = hear(&mut Spectrum::new(RATE), 440.0, 0.00005, SECOND);
        assert!(levels.iter().all(|level| *level < 20), "{levels:?}");
    }

    #[test]
    fn goes_down_in_silence() {
        let mut spectrum = Spectrum::new(RATE);
        assert_eq!(spectrum.levels(FRAME), [0; BARS]);
        assert_eq!(hear(&mut spectrum, 440.0, 1.0, SECOND)[3], 100);
        let level = hear(&mut spectrum, 440.0, 0.0, FRAME * 4)[3];
        assert!((40..90).contains(&level), "{level}");
        assert_eq!(hear(&mut spectrum, 440.0, 0.0, SECOND), [0; BARS]);
    }

    /// Any device may be used.
    #[test]
    fn any_rate() {
        for rate in [0, 1, 8000, 11_025, 44_100, 96_000, 192_000, u32::MAX] {
            let mut spectrum = Spectrum::new(rate);
            (0..SIZE * 2).for_each(|n| spectrum.push((n % 7) as f32 - 3.0));
            assert!(spectrum.levels(FRAME).iter().all(|level| *level <= 100));
        }
    }

    proptest! {
        #[test]
        fn is_the_fourier_transform(values in prop::collection::vec(-1.0f32..1.0, 32)) {
            let (mut real, mut imaginary) = (values.clone(), vec![0.0; 32]);
            transform(&mut real, &mut imaginary);
            for k in 0..32 {
                let part = |f: fn(f32) -> f32| -> f32 {
                    let angle = |n: usize| -TAU * (k * n % 32) as f32 / 32.0;
                    values.iter().enumerate().map(|(n, value)| value * f(angle(n))).sum()
                };
                prop_assert!((real[k] - part(f32::cos)).abs() < 1e-3);
                prop_assert!((imaginary[k] - part(f32::sin)).abs() < 1e-3);
            }
        }

        /// Drivers may give anything. This must not last.
        #[test]
        fn survives_anything(
            samples in prop::collection::vec(any::<f32>(), 0..200),
            times in prop::collection::vec(0u64..5000, 1..6),
        ) {
            let mut spectrum = Spectrum::new(RATE);
            for time in times {
                samples.iter().cycle().take(SIZE).for_each(|sample| spectrum.push(*sample));
                let levels = spectrum.levels(Duration::from_millis(time));
                prop_assert!(levels.iter().all(|level| *level <= 100));
            }
            (0..SIZE).for_each(|_| spectrum.push(0.0));
            spectrum.levels(SECOND);
            prop_assert_eq!(spectrum.levels(SECOND), [0; BARS]);
        }
    }
}
