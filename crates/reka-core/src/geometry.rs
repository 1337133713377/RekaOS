//! Integer pixel geometry shared by every layout.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub const fn center(&self) -> Point {
        Point { x: self.x + self.w / 2, y: self.y + self.h / 2 }
    }

    pub const fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    /// Brings a point inside, moving it as little as possible: to the middle, but only along
    /// the axes where it is out.
    pub const fn attract(&self, p: Point) -> Point {
        let Point { x, y } = self.center();
        Point {
            x: if p.x >= self.x && p.x < self.right() { p.x } else { x },
            y: if p.y >= self.y && p.y < self.bottom() { p.y } else { y },
        }
    }

    pub const fn contains_rect(&self, o: &Rect) -> bool {
        o.x >= self.x && o.y >= self.y && o.right() <= self.right() && o.bottom() <= self.bottom()
    }

    /// True when the two rectangles share at least one pixel.
    pub const fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    /// Smallest rectangle containing both.
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }

    /// Shrinks every side by `by`, never below 1×1.
    pub fn inset(&self, by: i32) -> Rect {
        Rect::new(self.x + by, self.y + by, (self.w - 2 * by).max(1), (self.h - 2 * by).max(1))
    }

    /// Same rectangle, resized and moved as little as possible to fit in `area`.
    pub fn fit_into(&self, area: &Rect) -> Rect {
        let w = self.w.clamp(1, area.w.max(1));
        let h = self.h.clamp(1, area.h.max(1));
        Rect::new(
            self.x.clamp(area.x, area.right() - w),
            self.y.clamp(area.y, area.bottom() - h),
            w,
            h,
        )
    }

    /// Rectangle of the given size centered in `self`, shrunk if too big.
    pub fn centered(&self, size: Size) -> Rect {
        let w = size.w.clamp(1, self.w.max(1));
        let h = size.h.clamp(1, self.h.max(1));
        Rect::new(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }

    /// Where a window of this size opens next to `anchor`, inside `self`: below it, or
    /// above when it is in the lower half.
    pub fn popup(&self, anchor: Rect, size: Size, gap: i32) -> Rect {
        let x = anchor.center().x - size.w / 2;
        let y = if anchor.center().y < self.center().y {
            anchor.bottom() + gap
        } else {
            anchor.y - gap - size.h
        };
        Rect::new(x, y, size.w, size.h).fit_into(&self.inset(gap))
    }

    /// Where a menu goes, under the left of its title, or above it in the lower half of this
    /// rectangle.
    pub fn dropdown(&self, title: Rect, size: Size, gap: i32) -> Rect {
        Rect { x: title.x, ..self.popup(title, size, gap) }.fit_into(&self.inset(gap))
    }

    pub const fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// The half on one side.
    pub const fn half(&self, side: Direction) -> Rect {
        let Rect { x, y, w, h } = *self;
        match side {
            Direction::Left => Rect::new(x, y, w / 2, h),
            Direction::Right => Rect::new(x + w / 2, y, w - w / 2, h),
            Direction::Up => Rect::new(x, y, w, h / 2),
            Direction::Down => Rect::new(x, y + h / 2, w, h - h / 2),
        }
    }

    /// What both have in common, if anything.
    pub fn intersection(&self, o: &Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (right, bottom) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        self.intersects(o).then(|| Rect::new(x, y, right - x, bottom - y))
    }

    /// Squared distance from a point to the closest pixel of the rectangle.
    pub fn distance_sq(&self, p: Point) -> i64 {
        let dx = i64::from((self.x - p.x).max(p.x - (self.right() - 1)).max(0));
        let dy = i64::from((self.y - p.y).max(p.y - (self.bottom() - 1)).max(0));
        dx * dx + dy * dy
    }
}

/// Squared distance between two rectangles, 0 if they touch.
pub fn gap_sq(a: &Rect, b: &Rect) -> i64 {
    let dx = i64::from((b.x - a.right()).max(a.x - b.right()).max(0));
    let dy = i64::from((b.y - a.bottom()).max(a.y - b.bottom()).max(0));
    dx * dx + dy * dy
}

/// The edges of a rectangle that follow the mouse. Never two opposite ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Edges {
    /// The closest to a point: two in the corners, only one in the middle of a side.
    pub fn near(rect: &Rect, p: Point) -> Self {
        let third = |at: i32, length: i32| (3 * at / length.max(1)).clamp(0, 2);
        let (column, row) = (third(p.x - rect.x, rect.w), third(p.y - rect.y, rect.h));
        if (column, row) == (1, 1) {
            let Point { x, y } = rect.center();
            return Self { left: p.x < x, right: p.x >= x, top: p.y < y, bottom: p.y >= y };
        }
        Self { left: column == 0, right: column == 2, top: row == 0, bottom: row == 2 }
    }

    /// The rectangle once they moved, not smaller than `least`.
    pub fn pull(self, rect: &Rect, dx: i32, dy: i32, least: Size) -> Rect {
        // Position and length on one axis.
        let pull = |(at, length): (i32, i32), (start, end): (bool, bool), by: i32, least: i32| {
            let least = least.clamp(1, length.max(1));
            if start {
                let by = by.min(length - least);
                (at + by, length - by)
            } else if end {
                (at, (length + by).max(least))
            } else {
                (at, length)
            }
        };
        let (x, w) = pull((rect.x, rect.w), (self.left, self.right), dx, least.w);
        let (y, h) = pull((rect.y, rect.h), (self.top, self.bottom), dy, least.h);
        Rect::new(x, y, w, h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const ALL: [Direction; 4] = [Self::Left, Self::Right, Self::Up, Self::Down];

    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// A candidate for [`neighbor`]. `recency` breaks ties: higher wins.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<T> {
    pub item: T,
    pub rect: Rect,
    pub recency: u64,
}

/// Picks the closest candidate from `from` in direction `dir`.
///
/// Candidates must overlap `from` on the other axis, unless `diagonal` is set, in
/// which case the ones that do are merely preferred.
pub fn neighbor<T>(
    from: Rect,
    candidates: impl IntoIterator<Item = Candidate<T>>,
    dir: Direction,
    diagonal: bool,
) -> Option<T> {
    let c0 = from.center();
    candidates
        .into_iter()
        .filter_map(|c| {
            let r = c.rect;
            let c1 = r.center();
            let (ahead, gap) = match dir {
                Direction::Left => (c1.x < c0.x, from.x - r.right()),
                Direction::Right => (c1.x > c0.x, r.x - from.right()),
                Direction::Up => (c1.y < c0.y, from.y - r.bottom()),
                Direction::Down => (c1.y > c0.y, r.y - from.bottom()),
            };
            let (overlap, off_axis) = if dir.is_horizontal() {
                (from.y < r.bottom() && r.y < from.bottom(), (c1.y - c0.y).abs())
            } else {
                (from.x < r.right() && r.x < from.right(), (c1.x - c0.x).abs())
            };
            (ahead && (overlap || diagonal))
                .then_some(((!overlap, gap.max(0), Reverse(c.recency), off_axis), c.item))
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, item)| item)
}

/// Splits `total` pixels between items by weight, honoring minimum sizes when they
/// all fit. The result always sums to exactly `total` as long as `total` leaves at
/// least one pixel per item; otherwise every item gets one pixel.
pub fn split_lengths(total: i32, weights: &[f64], mins: &[i32]) -> Vec<i32> {
    debug_assert_eq!(weights.len(), mins.len());
    let n = weights.len();
    if n == 0 {
        return Vec::new();
    }
    if total < n as i32 {
        return vec![1; n];
    }

    let mins_fit = mins.iter().map(|m| i64::from((*m).max(1))).sum::<i64>() <= i64::from(total);
    let min_of = |i: usize| if mins_fit { mins[i].max(1) } else { 1 };

    // Items whose fair share is under their minimum are pinned to it, and the rest
    // is shared again. Each pass pins at least one item, so this terminates.
    let mut pinned = vec![false; n];
    loop {
        let free_total = f64::from(total)
            - (0..n).filter(|&i| pinned[i]).map(|i| f64::from(min_of(i))).sum::<f64>();
        let free_weight: f64 = (0..n).filter(|&i| !pinned[i]).map(|i| weights[i]).sum();
        let mut changed = false;
        for i in 0..n {
            if !pinned[i] && free_total * weights[i] / free_weight < f64::from(min_of(i)) {
                pinned[i] = true;
                changed = true;
            }
        }
        if changed && pinned.iter().any(|p| !p) {
            continue;
        }

        let mut out: Vec<i32> = (0..n).map(min_of).collect();
        // Everything pinned: hand the leftover to the last item.
        if pinned.iter().all(|p| *p) {
            out[n - 1] += total - out.iter().sum::<i32>();
            return out;
        }
        // Cumulative rounding keeps the sum exact.
        let (mut acc, mut used) = (0.0, 0);
        for i in (0..n).filter(|&i| !pinned[i]) {
            acc += free_total * weights[i] / free_weight;
            let end = acc.round() as i32;
            out[i] = end - used;
            used = end;
        }
        return out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attraction() {
        let r = Rect::new(100, 200, 300, 400);
        let attract = |x, y| {
            let Point { x, y } = r.attract(Point { x, y });
            (x, y)
        };
        assert_eq!(attract(110, 590), (110, 590));
        assert_eq!(attract(400, 590), (250, 590));
        assert_eq!(attract(110, -5), (110, 400));
        assert_eq!(attract(99, 600), (250, 400));
    }

    #[test]
    fn edges_under_the_mouse() {
        let r = Rect::new(100, 100, 300, 300);
        let near = |x, y| Edges::near(&r, Point { x: 100 + x, y: 100 + y });
        let none = Edges::default();
        assert_eq!(near(10, 10), Edges { left: true, top: true, ..none });
        assert_eq!(near(150, 290), Edges { bottom: true, ..none });
        assert_eq!(near(250, 150), Edges { right: true, ..none });
        // In the very middle, a corner anyway.
        assert_eq!(near(160, 140), Edges { right: true, top: true, ..none });

        let least = Size { w: 50, h: 50 };
        assert_eq!(near(10, 10).pull(&r, -20, 30, least), Rect::new(80, 130, 320, 270));
        assert_eq!(near(290, 290).pull(&r, -20, 30, least), Rect::new(100, 100, 280, 330));
        assert_eq!(near(150, 290).pull(&r, -20, 30, least), Rect::new(100, 100, 300, 330));
        // Down to the smallest size, against the edge that does not move.
        assert_eq!(near(10, 10).pull(&r, 900, 900, least), Rect::new(350, 350, 50, 50));
        assert_eq!(near(290, 290).pull(&r, -900, -900, least), Rect::new(100, 100, 50, 50));
        // Unless it is even smaller already.
        let small = Rect::new(0, 0, 20, 20);
        assert_eq!(near(290, 290).pull(&small, -900, 5, least), Rect::new(0, 0, 20, 25));
    }

    #[test]
    fn halves_and_intersections() {
        let r = Rect::new(10, 20, 101, 51);
        assert_eq!(r.half(Direction::Left).right(), r.half(Direction::Right).x);
        assert_eq!(r.half(Direction::Up).bottom(), r.half(Direction::Down).y);
        assert_eq!(r.half(Direction::Left).union(&r.half(Direction::Right)), r);
        assert_eq!(r.intersection(&Rect::new(50, 0, 500, 30)), Some(Rect::new(50, 20, 61, 10)));
        assert_eq!(r.intersection(&Rect::new(111, 0, 500, 30)), None);
    }

    #[test]
    fn popups_open_next_to_their_anchor() {
        let screen = Rect::new(100, 0, 1000, 800);
        let size = Size { w: 200, h: 300 };
        let under = screen.popup(Rect::new(500, 0, 40, 40), size, 10);
        assert_eq!(under, Rect::new(420, 50, 200, 300));
        let over = screen.popup(Rect::new(1080, 790, 20, 20), size, 10);
        assert_eq!(over, Rect::new(890, 480, 200, 300));
        let menu = screen.dropdown(Rect::new(500, 0, 40, 40), size, 10);
        assert_eq!(menu, Rect::new(500, 50, 200, 300));
        let menu = screen.dropdown(Rect::new(1080, 790, 20, 20), size, 10);
        assert_eq!(menu, Rect::new(890, 480, 200, 300));
        // Never larger than the screen.
        let huge = screen.popup(Rect::new(0, 0, 1, 1), Size { w: 5000, h: 5000 }, 10);
        assert_eq!(huge, screen.inset(10));
    }

    #[test]
    fn split_is_exact_and_even() {
        assert_eq!(split_lengths(100, &[1.0; 3], &[1; 3]), [33, 34, 33]);
        assert_eq!(split_lengths(10, &[1.0, 3.0], &[1; 2]), [3, 7]);
        assert_eq!(split_lengths(0, &[], &[]), Vec::<i32>::new());
    }

    #[test]
    fn split_honors_minimums() {
        assert_eq!(split_lengths(100, &[1.0; 2], &[80, 1]), [80, 20]);
        assert_eq!(split_lengths(100, &[1.0; 3], &[10, 50, 10]), [25, 50, 25]);
        // Minimums that cannot all fit are ignored rather than overflowing.
        assert_eq!(split_lengths(100, &[1.0; 2], &[80, 80]), [50, 50]);
        assert_eq!(split_lengths(100, &[1.0; 2], &[50, 50]), [50, 50]);
    }

    #[test]
    fn split_degenerate_total() {
        assert_eq!(split_lengths(1, &[1.0; 3], &[1; 3]), [1, 1, 1]);
        assert_eq!(split_lengths(-5, &[1.0; 2], &[1; 2]), [1, 1]);
    }

    #[test]
    fn fit_and_center() {
        let area = Rect::new(100, 100, 800, 600);
        assert_eq!(Rect::new(-50, 900, 200, 200).fit_into(&area), Rect::new(100, 500, 200, 200));
        assert_eq!(Rect::new(0, 0, 5000, 5000).fit_into(&area), area);
        assert_eq!(area.centered(Size { w: 400, h: 200 }), Rect::new(300, 300, 400, 200));
    }

    fn cand(item: char, rect: Rect, recency: u64) -> Candidate<char> {
        Candidate { item, rect, recency }
    }

    #[test]
    fn neighbor_prefers_adjacent_then_recent() {
        // a | b
        //   | c
        let a = Rect::new(0, 0, 100, 200);
        let b = Rect::new(100, 0, 100, 100);
        let c = Rect::new(100, 100, 100, 100);
        let right_of_a =
            |rb, rc| neighbor(a, [cand('b', b, rb), cand('c', c, rc)], Direction::Right, false);
        assert_eq!(right_of_a(2, 1), Some('b'));
        assert_eq!(right_of_a(1, 2), Some('c'));
        // `a` is not above or below anything on the right-hand side.
        assert_eq!(neighbor(a, [cand('c', c, 0)], Direction::Down, false), None);
        assert_eq!(neighbor(a, [cand('c', c, 0)], Direction::Down, true), Some('c'));
        assert_eq!(neighbor(b, [cand('a', a, 0)], Direction::Left, false), Some('a'));
        assert_eq!(neighbor(b, [cand('a', a, 0)], Direction::Right, false), None);
    }

    #[test]
    fn distance() {
        let r = Rect::new(0, 0, 10, 10);
        assert_eq!(r.distance_sq(Point { x: 5, y: 5 }), 0);
        assert_eq!(r.distance_sq(Point { x: 12, y: 9 }), 9);
        assert_eq!(r.distance_sq(Point { x: -3, y: -4 }), 25);
    }
}
