//! The border around a window. It is drawn on four thin strips, which cost next to
//! nothing to move and to draw again, whatever the size of the window.

use crate::geometry::Rect;

/// In pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring {
    /// What it goes around.
    pub frame: Rect,
    pub width: i32,
    /// Of the corners of the window, 0 for square ones.
    pub radius: i32,
}

/// How far the border goes over the edge of the window, which would show otherwise.
pub const OVERLAP: i32 = 1;

impl Ring {
    /// Everything inside the outer edge.
    pub fn outer(&self) -> Rect {
        self.frame.inset(-self.width)
    }

    /// Whether another one has the same drawing, maybe somewhere else.
    pub fn looks_like(&self, other: &Self) -> bool {
        (self.frame.w, self.frame.h, self.width, self.radius)
            == (other.frame.w, other.frame.h, other.width, other.radius)
    }

    /// Top, bottom, left and right. The first two have the corners. Some may be empty
    /// around a tiny window.
    pub fn strips(&self) -> [Rect; 4] {
        let Rect { x, y, w, h } = self.outer();
        let corner = self.width + self.radius.max(OVERLAP);
        let top = corner.min(h / 2);
        let bottom = corner.min(h - top);
        let (middle, side) = (h - top - bottom, (self.width + OVERLAP).min(w / 2));
        [
            Rect::new(x, y, w, top),
            Rect::new(x, y + h - bottom, w, bottom),
            Rect::new(x, y + top, side, middle),
            Rect::new(x + w - side, y + top, side, middle),
        ]
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::geometry::Point;

    #[test]
    fn strips_of_a_window() {
        let ring = Ring { frame: Rect::new(100, 50, 400, 300), width: 3, radius: 8 };
        assert_eq!(ring.outer(), Rect::new(97, 47, 406, 306));
        assert_eq!(
            ring.strips(),
            [
                Rect::new(97, 47, 406, 11),
                Rect::new(97, 342, 406, 11),
                Rect::new(97, 58, 4, 284),
                Rect::new(499, 58, 4, 284),
            ]
        );
    }

    proptest! {
        #[test]
        fn strips_cover_the_ring_once(
            (x, y) in (-50..50i32, -50..50i32),
            (w, h) in (1..60i32, 1..60i32),
            (width, radius) in (1..12i32, 0..20i32),
        ) {
            let ring = Ring { frame: Rect::new(x, y, w, h), width, radius };
            let (outer, strips) = (ring.outer(), ring.strips());
            prop_assert!(strips.iter().all(|s| s.w >= 0 && s.h >= 0));
            for y in outer.y - 1..=outer.bottom() {
                for x in outer.x - 1..=outer.right() {
                    let p = Point { x, y };
                    let count = strips.iter().filter(|s| s.contains(p)).count();
                    prop_assert!(count <= 1);
                    let on_border = outer.contains(p) && !ring.frame.contains(p);
                    prop_assert!(count == 1 || !on_border, "{p:?}");
                    prop_assert!(count == 0 || outer.contains(p));
                }
            }
        }
    }
}
