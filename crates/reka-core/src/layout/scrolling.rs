//! niri-style layout: columns on an infinite horizontal strip.
//!
//! Opening a window never resizes the others; the view scrolls instead.

use super::{CenterFocused, LayoutCtx, Place, MAX_SHARE, MIN_SHARE, MIN_WEIGHT};
use crate::geometry::{split_lengths, Direction, Rect};
use crate::wm::WindowId;

#[derive(Clone, Debug)]
struct Tile {
    id: WindowId,
    weight: f64,
}

#[derive(Clone, Debug)]
struct Column {
    /// Never empty.
    tiles: Vec<Tile>,
    active: usize,
    /// Fraction of the view width.
    share: f64,
    maximized: bool,
}

impl Column {
    fn new(id: WindowId, share: f64) -> Self {
        Self {
            tiles: vec![Tile { id, weight: 1.0 }],
            active: 0,
            share: share.clamp(MIN_SHARE, 1.0),
            maximized: false,
        }
    }

    fn width(&self, ctx: &LayoutCtx) -> i32 {
        if self.maximized {
            return ctx.area.w;
        }
        // Shares apply to the area plus one gap so that columns whose shares add up
        // to 1 exactly fill the view, gaps included.
        let share = (f64::from(ctx.area.w + ctx.gap) * self.share + 1e-6).floor() as i32 - ctx.gap;
        share.max(self.min_width(ctx)).clamp(1, ctx.area.w)
    }

    fn min_width(&self, ctx: &LayoutCtx) -> i32 {
        self.tiles.iter().map(|t| (ctx.min_size)(t.id).w).max().unwrap_or(1)
    }

    fn set_width(&mut self, width: i32, ctx: &LayoutCtx) {
        let share = f64::from(width + ctx.gap) / f64::from(ctx.area.w + ctx.gap);
        self.share = share.clamp(MIN_SHARE, 1.0);
        self.maximized = false;
    }

    /// Adds a tile with an average weight at `index` and makes it active.
    fn insert(&mut self, index: usize, id: WindowId) {
        let weight = self.tiles.iter().map(|t| t.weight).sum::<f64>() / self.tiles.len() as f64;
        self.tiles.insert(index, Tile { id, weight });
        self.active = index;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scrolling {
    columns: Vec<Column>,
    active: usize,
    /// Position of the left edge of the view on the strip, in pixels.
    view: i32,
    /// Window whose column stays in the middle, as long as it is the active one.
    centered: Option<WindowId>,
}

impl Scrolling {
    pub fn windows(&self) -> Vec<WindowId> {
        self.columns.iter().flat_map(|c| c.tiles.iter().map(|t| t.id)).collect()
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.columns.get(self.active).map(|c| c.tiles[c.active].id)
    }

    fn find(&self, id: WindowId) -> Option<(usize, usize)> {
        self.columns
            .iter()
            .enumerate()
            .find_map(|(c, col)| Some((c, col.tiles.iter().position(|t| t.id == id)?)))
    }

    /// Width of the window's column, unless it shares it with others.
    pub fn own_share(&self, id: WindowId) -> Option<f64> {
        let col = &self.columns[self.find(id)?.0];
        (col.tiles.len() == 1).then_some(col.share)
    }

    pub fn place_of(&self, id: WindowId) -> Option<Place> {
        let (c, t) = self.find(id)?;
        let tiles = &self.columns[c].tiles;
        let column = |c: usize| self.columns.get(c).map(|col| col.tiles[col.active].id);
        let (other, side) = match (t.checked_sub(1), tiles.get(1), c.checked_sub(1)) {
            (Some(above), ..) => (tiles[above].id, Direction::Down),
            (None, Some(below), _) => (below.id, Direction::Up),
            (None, None, Some(left)) => (column(left)?, Direction::Right),
            (None, None, None) => (column(1)?, Direction::Left),
        };
        Some(Place { beside: vec![other], side, share: 0.5 })
    }

    pub fn put_back(&mut self, id: WindowId, place: &Place, share: f64) -> bool {
        let there = place.beside.iter().find(|other| self.find(**other).is_some());
        there.map(|other| self.insert_beside(id, *other, place.side, share)).is_some()
    }

    /// Whether a single window takes all the room.
    pub fn is_filled_by_one(&self) -> bool {
        let is_full = |col: &Column| col.maximized || col.share > 1.0 - 1e-6;
        matches!(&self.columns[..], [col] if col.tiles.len() == 1 && is_full(col))
    }

    pub fn focus(&mut self, id: WindowId) {
        if let Some((c, t)) = self.find(id) {
            self.active = c;
            self.columns[c].active = t;
        }
    }

    pub fn insert(&mut self, id: WindowId, share: f64) {
        let at = if self.columns.is_empty() { 0 } else { self.active + 1 };
        self.columns.insert(at, Column::new(id, share));
        self.active = at;
    }

    pub fn insert_beside(&mut self, id: WindowId, target: WindowId, side: Direction, share: f64) {
        let Some((c, t)) = self.find(target) else {
            return self.insert(id, share);
        };
        match side {
            Direction::Left | Direction::Right => {
                let at = c + usize::from(side == Direction::Right);
                self.columns.insert(at, Column::new(id, share));
                self.active = at;
            }
            Direction::Up | Direction::Down => {
                self.columns[c].insert(t + usize::from(side == Direction::Down), id);
                self.active = c;
            }
        }
    }

    pub fn remove(&mut self, id: WindowId, recency: &dyn Fn(WindowId) -> u64) {
        let Some((c, t)) = self.find(id) else { return };
        let col = &mut self.columns[c];
        col.tiles.remove(t);
        if !col.tiles.is_empty() {
            if col.active > t || col.active == col.tiles.len() {
                col.active -= 1;
            }
            return;
        }

        self.columns.remove(c);
        if self.active > c {
            self.active -= 1;
        } else if self.active == c && c > 0 {
            // The focused column is gone: `c` is now the one that was on its right.
            // Between both neighbors, go back to the most recently focused.
            let last_use =
                |i: usize| self.columns.get(i).map(|col| recency(col.tiles[col.active].id));
            if last_use(c - 1) >= last_use(c) {
                self.active = c - 1;
            }
        }
    }

    pub fn arrange(&mut self, ctx: &LayoutCtx) -> Vec<(WindowId, Rect)> {
        let widths: Vec<i32> = self.columns.iter().map(|c| c.width(ctx)).collect();
        self.scroll_to_active(&widths, ctx);

        let mut out = Vec::new();
        let mut x = ctx.area.x - self.view;
        for (col, &w) in self.columns.iter().zip(&widths) {
            let n = col.tiles.len();
            let weights: Vec<f64> = col.tiles.iter().map(|t| t.weight).collect();
            let mins: Vec<i32> = col.tiles.iter().map(|t| (ctx.min_size)(t.id).h).collect();
            let heights = split_lengths(ctx.area.h - ctx.gap * (n as i32 - 1), &weights, &mins);
            let mut y = ctx.area.y;
            for (tile, h) in col.tiles.iter().zip(heights) {
                out.push((tile.id, Rect::new(x, y, w, h)));
                y += h + ctx.gap;
            }
            x += w + ctx.gap;
        }
        out
    }

    fn scroll_to_active(&mut self, widths: &[i32], ctx: &LayoutCtx) {
        let Some(&w) = widths.get(self.active) else {
            self.view = 0;
            return;
        };
        let x: i32 = widths[..self.active].iter().map(|w| w + ctx.gap).sum();
        let centered = x - (ctx.area.w - w) / 2;
        let tiles = &self.columns[self.active].tiles;
        self.centered = self.centered.filter(|id| tiles.iter().any(|t| t.id == *id));

        self.view = match ctx.center_focused {
            _ if self.centered.is_some() => centered,
            CenterFocused::Always => centered,
            CenterFocused::Never if ctx.center_single && widths.len() == 1 => centered,
            CenterFocused::Never => {
                let total = widths.iter().map(|w| w + ctx.gap).sum::<i32>() - ctx.gap;
                // The active column first, then no empty space past either end.
                self.view.clamp(x + w - ctx.area.w, x).min(total - ctx.area.w).max(0)
            }
        };
    }

    pub fn neighbor(&self, dir: Direction) -> Option<WindowId> {
        let col = self.columns.get(self.active)?;
        let (columns, tiles) = match dir {
            Direction::Left => (self.active.checked_sub(1), None),
            Direction::Right => (Some(self.active + 1), None),
            Direction::Up => (None, col.active.checked_sub(1)),
            Direction::Down => (None, Some(col.active + 1)),
        };
        match (columns, tiles) {
            (Some(c), _) => self.columns.get(c).map(|c| c.tiles[c.active].id),
            (_, Some(t)) => col.tiles.get(t).map(|t| t.id),
            _ => None,
        }
    }

    pub fn first(&self) -> Option<WindowId> {
        self.columns.first().map(|c| c.tiles[c.active].id)
    }

    pub fn last(&self) -> Option<WindowId> {
        self.columns.last().map(|c| c.tiles[c.active].id)
    }

    pub fn move_focused(&mut self, dir: Direction) -> bool {
        let count = self.columns.len();
        let Some(col) = self.columns.get_mut(self.active) else {
            return false;
        };
        let (index, len) = if dir.is_horizontal() {
            (&mut self.active, count)
        } else {
            (&mut col.active, col.tiles.len())
        };
        let from = *index;
        let to = match dir {
            Direction::Left | Direction::Up => from.checked_sub(1),
            Direction::Right | Direction::Down => Some(from + 1).filter(|i| *i < len),
        };
        let Some(to) = to else { return false };
        *index = to;
        if dir.is_horizontal() {
            self.columns.swap(from, to);
        } else {
            col.tiles.swap(from, to);
        }
        true
    }

    /// A window alone in its column joins the neighboring one; a stacked window
    /// leaves its column to form a new one on that side.
    pub fn consume_or_expel(&mut self, right: bool) {
        let c = self.active;
        let Some(col) = self.columns.get_mut(c) else { return };
        if col.tiles.len() > 1 {
            let tile = col.tiles.remove(col.active);
            col.active = col.active.min(col.tiles.len() - 1);
            let share = col.share;
            let at = c + usize::from(right);
            self.columns.insert(at, Column::new(tile.id, share));
            self.active = at;
            return;
        }
        let id = col.tiles[0].id;
        let target = if right { Some(c + 1) } else { c.checked_sub(1) };
        let Some(target) = target.filter(|t| *t < self.columns.len()) else { return };
        let end = self.columns[target].tiles.len();
        self.columns[target].insert(end, id);
        self.columns.remove(c);
        self.active = if right { c } else { target };
    }

    /// Keeps the active column in the middle, until another one is.
    pub fn center(&mut self) {
        self.centered = self.focused();
    }

    /// Gives the active column the room that the other ones in view leave free.
    pub fn expand(&mut self, ctx: &LayoutCtx) {
        let widths: Vec<i32> = self.columns.iter().map(|c| c.width(ctx)).collect();
        self.scroll_to_active(&widths, ctx);
        let (mut x, mut start, mut others) = (0, None, 0);
        for (c, w) in widths.iter().enumerate() {
            if x >= self.view && x + w <= self.view + ctx.area.w {
                start = start.or(Some(x));
                others += if c == self.active { 0 } else { w + ctx.gap };
            }
            x += w + ctx.gap;
        }
        if let (Some(start), Some(col)) = (start, self.columns.get_mut(self.active)) {
            col.set_width(ctx.area.w - others, ctx);
            self.view = start;
            self.centered = None;
        }
    }

    /// Back to the sizes of new columns.
    pub fn reset_sizes(&mut self, share: f64) {
        for col in &mut self.columns {
            col.share = share.clamp(MIN_SHARE, 1.0);
            col.maximized = false;
            col.tiles.iter_mut().for_each(|tile| tile.weight = 1.0);
        }
    }

    pub fn toggle_maximized(&mut self) {
        if let Some(col) = self.columns.get_mut(self.active) {
            col.maximized = !col.maximized;
        }
    }

    pub fn cycle_width(&mut self, presets: &[f64]) {
        let Some(col) = self.columns.get_mut(self.active) else { return };
        // Next preset strictly wider than the current share, else back to the first.
        let next = presets.iter().copied().find(|p| *p > col.share + 0.005);
        if let Some(share) = next.or(presets.first().copied()) {
            col.share = share;
            col.maximized = false;
        }
    }

    pub fn resize_width(&mut self, delta: f64) {
        if let Some(col) = self.columns.get_mut(self.active) {
            let current = if col.maximized { 1.0 } else { col.share };
            col.share = (current + delta).clamp(MIN_SHARE, 1.0);
            col.maximized = false;
        }
    }

    pub fn resize_height(&mut self, delta: f64) {
        if let Some((c, t)) = self.focused().and_then(|id| self.find(id)) {
            let total: f64 = self.columns[c].tiles.iter().map(|t| t.weight).sum();
            let share = self.columns[c].tiles[t].weight / total + delta;
            self.set_height_share(c, t, share);
        }
    }

    /// Gives tile `t` the wanted share of the column, keeping the proportions
    /// between the others.
    fn set_height_share(&mut self, c: usize, t: usize, share: f64) {
        let tiles = &mut self.columns[c].tiles;
        if tiles.len() < 2 {
            return;
        }
        let others: f64 = tiles.iter().map(|t| t.weight).sum::<f64>() - tiles[t].weight;
        let share = share.clamp(MIN_SHARE, MAX_SHARE);
        for (i, tile) in tiles.iter_mut().enumerate() {
            // Normalized so that repeated resizes cannot make the weights drift.
            let kept = (tile.weight / others * (1.0 - share)).max(MIN_WEIGHT);
            tile.weight = if i == t { share } else { kept };
        }
    }

    pub fn resize_to(&mut self, id: WindowId, old: Rect, new: Rect, ctx: &LayoutCtx) {
        let Some((c, t)) = self.find(id) else { return };
        if new.w != old.w {
            match self.columns.split_at_mut(c) {
                // By the edge between two columns: what one gets, the other one loses, and
                // everything else stays in place.
                ([.., other], [col, ..]) if new.x != old.x => {
                    let total = other.width(ctx) + old.w;
                    let least = |col: &Column| {
                        let smallest = f64::from(ctx.area.w + ctx.gap) * MIN_SHARE;
                        col.min_width(ctx).max(smallest.ceil() as i32 - ctx.gap).max(1)
                    };
                    let low = least(col).max(total - ctx.area.w);
                    let high = (total - least(other)).min(ctx.area.w);
                    if low <= high {
                        let width = new.w.clamp(low, high);
                        col.set_width(width, ctx);
                        other.set_width(total - width, ctx);
                    }
                }
                (_, [col, ..]) => col.set_width(new.w, ctx),
                _ => {}
            }
        }
        if new.h != old.h {
            let free = ctx.area.h - ctx.gap * (self.columns[c].tiles.len() as i32 - 1);
            self.set_height_share(c, t, f64::from(new.h) / f64::from(free.max(1)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Size;

    const GAP: i32 = 10;
    const AREA: Rect = Rect::new(10, 10, 990, 580);

    fn id(n: i64) -> WindowId {
        WindowId(n)
    }

    fn arrange(l: &mut Scrolling) -> Vec<(i64, Rect)> {
        arrange_with(l, CenterFocused::Never, false, &|_| Size { w: 1, h: 1 })
    }

    fn arrange_with(
        l: &mut Scrolling,
        center_focused: CenterFocused,
        center_single: bool,
        min_size: &dyn Fn(WindowId) -> Size,
    ) -> Vec<(i64, Rect)> {
        let ctx = LayoutCtx {
            area: AREA,
            gap: GAP,
            center_focused,
            center_single,
            min_size,
            recency: &|_| 0,
        };
        l.arrange(&ctx).into_iter().map(|(id, r)| (id.0, r)).collect()
    }

    fn strip(n: i64) -> Scrolling {
        let mut l = Scrolling::default();
        for i in 1..=n {
            l.insert(id(i), 0.5);
        }
        l
    }

    fn order(l: &Scrolling) -> Vec<Vec<i64>> {
        l.columns.iter().map(|c| c.tiles.iter().map(|t| t.id.0).collect()).collect()
    }

    #[test]
    fn two_halves_fill_the_view() {
        let mut l = strip(2);
        assert_eq!(
            arrange(&mut l),
            [(1, Rect::new(10, 10, 490, 580)), (2, Rect::new(510, 10, 490, 580))]
        );
    }

    #[test]
    fn opening_scrolls_without_resizing() {
        let mut l = strip(3);
        let r = arrange(&mut l);
        assert!(r.iter().all(|(_, r)| r.w == 490));
        assert_eq!(r.iter().map(|(_, r)| r.x).collect::<Vec<_>>(), [-490, 10, 510]);
        // Focusing a visible column does not scroll, a hidden one does.
        l.focus(id(2));
        assert_eq!(arrange(&mut l)[0].1.x, -490);
        l.focus(id(1));
        assert_eq!(arrange(&mut l)[0].1.x, 10);
    }

    #[test]
    fn closing_the_last_column_leaves_no_hole() {
        let mut l = strip(3);
        arrange(&mut l);
        l.remove(id(3), &|w| w.0 as u64);
        assert_eq!(l.focused(), Some(id(2)));
        assert_eq!(arrange(&mut l).iter().map(|(_, r)| r.x).collect::<Vec<_>>(), [10, 510]);
    }

    #[test]
    fn removing_focuses_most_recent_neighbor() {
        let mut l = strip(3);
        l.focus(id(2));
        let mut a = l.clone();
        a.remove(id(2), &|w| u64::from(w == id(1)));
        assert_eq!(a.focused(), Some(id(1)));
        l.remove(id(2), &|w| u64::from(w == id(3)));
        assert_eq!(l.focused(), Some(id(3)));
        // Removing an unfocused column keeps the focus.
        l.remove(id(1), &|_| 0);
        assert_eq!(l.focused(), Some(id(3)));
    }

    #[test]
    fn removing_inside_a_column() {
        let mut l = strip(1);
        l.insert_beside(id(2), id(1), Direction::Down, 0.5);
        l.insert_beside(id(3), id(2), Direction::Down, 0.5);
        l.focus(id(2));
        l.remove(id(1), &|_| 0);
        assert_eq!(l.focused(), Some(id(2)));
        l.focus(id(3));
        l.remove(id(3), &|_| 0);
        assert_eq!(l.focused(), Some(id(2)));
    }

    #[test]
    fn consume_and_expel_are_inverse() {
        let mut l = strip(3);
        l.focus(id(2));
        l.consume_or_expel(false);
        assert_eq!(order(&l), [vec![1, 2], vec![3]]);
        assert_eq!(l.focused(), Some(id(2)));
        l.consume_or_expel(true);
        assert_eq!(order(&l), [vec![1], vec![2], vec![3]]);
        l.consume_or_expel(true);
        assert_eq!(order(&l), [vec![1], vec![3, 2]]);
        assert_eq!(l.focused(), Some(id(2)));
        l.consume_or_expel(false);
        assert_eq!(order(&l), [vec![1], vec![2], vec![3]]);
        // At the edges, a lone window has nothing to join.
        l.focus(id(1));
        l.consume_or_expel(false);
        l.focus(id(3));
        l.consume_or_expel(true);
        assert_eq!(order(&l), [vec![1], vec![2], vec![3]]);
    }

    #[test]
    fn stacked_tiles_share_the_height() {
        let mut l = strip(1);
        l.insert_beside(id(2), id(1), Direction::Down, 0.5);
        assert_eq!(
            arrange(&mut l),
            [(1, Rect::new(10, 10, 490, 285)), (2, Rect::new(10, 305, 490, 285))]
        );
        l.resize_height(0.25);
        let r = arrange(&mut l);
        assert_eq!((r[0].1.h, r[1].1.h), (143, 427));
        assert_eq!(r[0].1.h + r[1].1.h + GAP, AREA.h);
    }

    #[test]
    fn moving_columns_and_tiles() {
        let mut l = strip(3);
        assert!(!l.move_focused(Direction::Right));
        assert!(l.move_focused(Direction::Left));
        assert_eq!(order(&l), [vec![1], vec![3], vec![2]]);
        assert_eq!(l.focused(), Some(id(3)));
        assert!(!l.move_focused(Direction::Up));
        l.consume_or_expel(false);
        assert!(l.move_focused(Direction::Up));
        assert_eq!(order(&l), [vec![3, 1], vec![2]]);
        assert_eq!(l.focused(), Some(id(3)));
    }

    #[test]
    fn widths() {
        let presets = [1.0 / 3.0, 0.5, 2.0 / 3.0];
        let mut l = strip(1);
        let mut next = || {
            l.cycle_width(&presets);
            arrange(&mut l)[0].1.w
        };
        assert_eq!([next(), next(), next()], [656, 323, 490]);

        l.toggle_maximized();
        assert_eq!(arrange(&mut l)[0].1.w, AREA.w);
        l.resize_width(-0.5);
        assert_eq!(arrange(&mut l)[0].1.w, 490);
        for _ in 0..50 {
            l.resize_width(0.1);
        }
        assert_eq!(arrange(&mut l)[0].1.w, AREA.w);
        for _ in 0..50 {
            l.resize_width(-0.1);
        }
        assert_eq!(arrange(&mut l)[0].1.w, 90);
    }

    #[test]
    fn minimum_width_pushes_neighbors_instead_of_overlapping() {
        let mut l = strip(2);
        l.focus(id(1));
        let min = |w: WindowId| Size { w: if w.0 == 1 { 700 } else { 1 }, h: 1 };
        let r = arrange_with(&mut l, CenterFocused::Never, false, &min);
        assert_eq!(r[0].1.w, 700);
        assert_eq!(r[1].1.x, r[0].1.right() + GAP);
    }

    #[test]
    fn centering() {
        let mut l = strip(1);
        let one = |_: WindowId| Size { w: 1, h: 1 };
        assert_eq!(arrange_with(&mut l, CenterFocused::Never, true, &one)[0].1.x, 260);
        l.insert(id(2), 0.5);
        assert_eq!(arrange_with(&mut l, CenterFocused::Never, true, &one)[0].1.x, 10);
        assert_eq!(arrange_with(&mut l, CenterFocused::Always, false, &one)[1].1.x, 260);
    }

    #[test]
    fn mouse_resize() {
        let mut l = strip(2);
        let ctx_min = |_: WindowId| Size { w: 1, h: 1 };
        let ctx = LayoutCtx {
            area: AREA,
            gap: GAP,
            center_focused: CenterFocused::Never,
            center_single: false,
            min_size: &ctx_min,
            recency: &|_| 0,
        };
        let old = l.arrange(&ctx)[0].1;
        l.focus(id(1));
        l.resize_to(id(1), old, Rect { w: 600, ..old }, &ctx);
        let r = l.arrange(&ctx);
        assert_eq!((r[0].1.w, r[1].1.x, r[1].1.w), (600, 620, 490));
    }
}
