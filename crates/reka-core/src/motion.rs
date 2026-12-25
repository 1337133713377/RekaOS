//! Values that go smoothly from one place to another.

use std::time::{Duration, Instant};

/// A value on its way. It can change its mind at any time without a jump.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slide {
    from: f32,
    to: f32,
    since: Option<Instant>,
    length: Duration,
}

impl Slide {
    /// Still, for now.
    pub const fn at(value: f32, length: Duration) -> Self {
        Self { from: value, to: value, since: None, length }
    }

    /// Goes there from wherever it is.
    pub fn go(&mut self, to: f32, now: Instant) {
        if to != self.to {
            *self = Self { from: self.value(now), to, since: Some(now), ..*self };
        }
    }

    /// Is there at once.
    pub fn jump(&mut self, to: f32) {
        (self.from, self.to, self.since) = (to, to, None);
    }

    pub fn value(&self, now: Instant) -> f32 {
        self.from + (self.to - self.from) * self.part(now)
    }

    /// Where it goes.
    pub const fn end(&self) -> f32 {
        self.to
    }

    pub fn is_moving(&self, now: Instant) -> bool {
        self.part(now) < 1.0
    }

    /// Quick at first, then slower and slower.
    fn part(&self, now: Instant) -> f32 {
        let Some(since) = self.since else { return 1.0 };
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= self.length {
            return 1.0;
        }
        let left = 1.0 - elapsed.as_secs_f32() / self.length.as_secs_f32();
        1.0 - left.powi(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_slide() {
        let start = Instant::now();
        let after = |ms: u64| start + Duration::from_millis(ms);
        let mut slide = Slide::at(1.0, Duration::from_millis(100));
        assert_eq!((slide.value(start), slide.is_moving(start)), (1.0, false));
        slide.go(3.0, start);
        assert_eq!((slide.value(start), slide.is_moving(start)), (1.0, true));
        let middle = slide.value(after(50));
        assert!(middle > 2.0 && middle < 3.0);
        // Asking again changes nothing, and turning back starts from there.
        slide.go(3.0, after(50));
        assert_eq!(slide.value(after(50)), middle);
        slide.go(1.0, after(50));
        assert_eq!((slide.value(after(50)), slide.end()), (middle, 1.0));
        assert_eq!((slide.value(after(200)), slide.is_moving(after(200))), (1.0, false));
        slide.jump(5.0);
        assert_eq!((slide.value(start), slide.is_moving(start)), (5.0, false));
        let mut still = Slide::at(0.0, Duration::ZERO);
        still.go(1.0, start);
        assert_eq!(still.value(start), 1.0);
    }
}
