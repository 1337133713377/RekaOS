//! Window movement animations.
//!
//! Only positions are animated. Resizing another process' window makes it repaint,
//! which is far too slow to do on every frame, so windows take their final size
//! immediately and then slide.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::geometry::Rect;
use crate::wm::WindowId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Curve {
    Linear,
    #[default]
    EaseOutCubic,
    EaseOutExpo,
}

impl Curve {
    /// Maps progress to progress; 0 → 0 and 1 → 1.
    pub fn at(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseOutCubic => 1.0 - (1.0 - t).powi(3),
            Self::EaseOutExpo if t >= 1.0 => 1.0,
            Self::EaseOutExpo => 1.0 - 2f64.powf(-10.0 * t),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Slide {
    from: Rect,
    to: Rect,
    start: Instant,
}

/// One step of an animation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: WindowId,
    pub rect: Rect,
    pub done: bool,
}

#[derive(Debug, Default)]
pub struct Animator {
    slides: HashMap<WindowId, Slide>,
    pub duration: Duration,
    pub curve: Curve,
}

impl Animator {
    pub fn is_idle(&self) -> bool {
        self.slides.is_empty()
    }

    /// Starts sliding a window. Zero-length slides are not worth starting: returns
    /// false, and the caller should place the window directly.
    pub fn start(&mut self, id: WindowId, from: Rect, to: Rect, now: Instant) -> bool {
        self.slides.remove(&id);
        if self.duration.is_zero() || (from.x, from.y) == (to.x, to.y) {
            return false;
        }
        self.slides.insert(id, Slide { from, to, start: now });
        true
    }

    pub fn cancel(&mut self, id: WindowId) {
        self.slides.remove(&id);
    }

    /// Where the window currently is, if it is moving.
    pub fn current(&self, id: WindowId, now: Instant) -> Option<Rect> {
        self.slides.get(&id).map(|s| self.sample(s, now).0)
    }

    fn sample(&self, s: &Slide, now: Instant) -> (Rect, bool) {
        let elapsed = now.saturating_duration_since(s.start);
        if elapsed >= self.duration {
            return (s.to, true);
        }
        let t = self.curve.at(elapsed.as_secs_f64() / self.duration.as_secs_f64());
        let lerp = |a: i32, b: i32| (f64::from(a) + f64::from(b - a) * t).round() as i32;
        let rect = Rect { x: lerp(s.from.x, s.to.x), y: lerp(s.from.y, s.to.y), ..s.to };
        (rect, false)
    }

    /// Advances every animation, dropping the finished ones.
    pub fn tick(&mut self, now: Instant) -> Vec<Frame> {
        let frames: Vec<Frame> = self
            .slides
            .iter()
            .map(|(id, slide)| {
                let (rect, done) = self.sample(slide, now);
                Frame { id: *id, rect, done }
            })
            .collect();
        for frame in frames.iter().filter(|f| f.done) {
            self.slides.remove(&frame.id);
        }
        frames
    }
}

/// Whether a window may slide between two positions without crossing any of the
/// given monitors, which belong to other workspaces.
pub fn path_is_clear(from: &Rect, to: &Rect, others: &[Rect]) -> bool {
    let path = from.union(to);
    !others.iter().any(|o| o.intersects(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: WindowId = WindowId(1);
    const FROM: Rect = Rect::new(0, 0, 50, 50);
    const TO: Rect = Rect::new(100, -40, 80, 80);

    fn animator(curve: Curve) -> Animator {
        Animator { duration: Duration::from_millis(100), curve, ..Animator::default() }
    }

    #[test]
    fn curves_are_monotonic_and_bounded() {
        for curve in [Curve::Linear, Curve::EaseOutCubic, Curve::EaseOutExpo] {
            assert_eq!(curve.at(0.0), 0.0);
            assert_eq!(curve.at(1.0), 1.0);
            assert_eq!(curve.at(7.0), 1.0);
            let samples: Vec<f64> = (0..=100).map(|i| curve.at(f64::from(i) / 100.0)).collect();
            assert!(samples.windows(2).all(|w| w[0] <= w[1]), "{curve:?}");
        }
    }

    #[test]
    fn slides_then_lands_exactly() {
        let mut a = animator(Curve::Linear);
        let t0 = Instant::now();
        assert!(a.start(ID, FROM, TO, t0));
        let half = Rect::new(50, -20, 80, 80);
        let mid = t0 + Duration::from_millis(50);
        assert_eq!(a.tick(mid), [Frame { id: ID, rect: half, done: false }]);
        assert_eq!(a.current(ID, mid), Some(half));
        let end = t0 + Duration::from_millis(100);
        assert_eq!(a.tick(end), [Frame { id: ID, rect: TO, done: true }]);
        assert!(a.is_idle());
        assert_eq!(a.current(ID, end), None);
    }

    #[test]
    fn retargeting_replaces_the_slide() {
        let mut a = animator(Curve::Linear);
        let t0 = Instant::now();
        a.start(ID, FROM, TO, t0);
        let mid = t0 + Duration::from_millis(50);
        let here = a.current(ID, mid).unwrap();
        a.start(ID, here, FROM, mid);
        assert_eq!(a.current(ID, mid).map(|r| (r.x, r.y)), Some((here.x, here.y)));
        // Retargeting to the current position stops the animation.
        assert!(!a.start(ID, here, here, mid));
        assert!(a.is_idle());
    }

    #[test]
    fn disabled_when_duration_is_zero() {
        let mut a = Animator::default();
        assert!(!a.start(ID, FROM, TO, Instant::now()));
        assert!(a.is_idle());
    }

    #[test]
    fn paths() {
        let other = Rect::new(200, 0, 100, 100);
        assert!(path_is_clear(&FROM, &TO, &[other]));
        assert!(!path_is_clear(&FROM, &Rect::new(400, 0, 50, 50), &[other]));
        assert!(path_is_clear(&FROM, &Rect::new(400, 0, 50, 50), &[]));
    }
}
