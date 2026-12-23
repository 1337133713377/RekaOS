//! One large window, and the others stacked next to it, as in dwm. Hyprland has it too,
//! under the same name.

use super::{closest, LayoutCtx, Place, MAX_SHARE, MIN_SHARE, MIN_WEIGHT};
use crate::geometry::{split_lengths, Direction, Rect};
use crate::wm::WindowId;

/// Share of the large window, until it is resized.
const RATIO: f64 = 0.55;

#[derive(Clone, Debug)]
struct Tile {
    id: WindowId,
    /// Its part of the stack, compared with the others. The large window keeps the one it
    /// would have there.
    weight: f64,
}

#[derive(Clone, Debug)]
pub struct Master {
    /// The large one, then the stack.
    tiles: Vec<Tile>,
    /// Valid unless there are no tiles.
    active: usize,
    ratio: f64,
    /// Whether the stack is under the large window, instead of on its right.
    is_vertical: bool,
}

impl Default for Master {
    fn default() -> Self {
        Self { tiles: Vec::new(), active: 0, ratio: RATIO, is_vertical: false }
    }
}

/// Swaps both axes.
fn turn(r: Rect) -> Rect {
    Rect::new(r.y, r.x, r.h, r.w)
}

impl Master {
    pub fn windows(&self) -> Vec<WindowId> {
        self.tiles.iter().map(|t| t.id).collect()
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.tiles.get(self.active).map(|t| t.id)
    }

    fn find(&self, id: WindowId) -> Option<usize> {
        self.tiles.iter().position(|t| t.id == id)
    }

    pub fn focus(&mut self, id: WindowId) {
        self.active = self.find(id).unwrap_or(self.active);
    }

    /// The average weight in the stack.
    fn average(&self) -> f64 {
        match self.tiles.get(1..) {
            Some(stack @ [_, ..]) => {
                stack.iter().map(|t| t.weight).sum::<f64>() / stack.len() as f64
            }
            _ => 1.0,
        }
    }

    fn insert_at(&mut self, index: usize, id: WindowId) {
        let weight = self.average();
        if let (0, Some(old)) = (index, self.tiles.first_mut()) {
            old.weight = weight;
        }
        self.tiles.insert(index, Tile { id, weight });
        self.active = index;
    }

    /// The first window is the large one, the next ones go to the stack.
    pub fn insert(&mut self, id: WindowId) {
        let at = if self.tiles.is_empty() { 0 } else { self.active + 1 };
        self.insert_at(at, id);
    }

    pub fn insert_beside(&mut self, id: WindowId, target: WindowId, side: Direction) {
        match self.find(target) {
            Some(t) if matches!(side, Direction::Left | Direction::Up) => self.insert_at(t, id),
            Some(t) => self.insert_at(t + 1, id),
            None => self.insert(id),
        }
    }

    pub fn place_of(&self, id: WindowId) -> Option<Place> {
        let index = self.find(id).filter(|_| self.tiles.len() > 1)?;
        if index == 0 {
            let side = if self.is_vertical { Direction::Up } else { Direction::Left };
            return Some(Place { beside: self.windows().split_off(1), side, share: self.ratio });
        }
        let beside = self.tiles[..index].iter().rev().map(|t| t.id).collect();
        let side = if self.is_vertical { Direction::Right } else { Direction::Down };
        let total: f64 = self.tiles[1..].iter().map(|t| t.weight).sum();
        Some(Place { beside, side, share: self.tiles[index].weight / total })
    }

    pub fn put_back(&mut self, id: WindowId, place: &Place) -> bool {
        let Some(t) = place.beside.iter().find_map(|other| self.find(*other)) else {
            return false;
        };
        let was_large = matches!(place.side, Direction::Left | Direction::Up);
        let index = if was_large { 0 } else { t + 1 };
        let others: f64 = self.tiles[1..].iter().map(|t| t.weight).sum();
        // It had the whole stack for itself, or has it now.
        let is_alone = place.share >= 1.0 || self.tiles.len() == 1;
        let weight = if was_large || is_alone {
            self.average()
        } else {
            others * place.share / (1.0 - place.share)
        };
        self.tiles.insert(index, Tile { id, weight });
        self.active = index;
        true
    }

    /// Whether a single window takes all the room.
    pub fn is_filled_by_one(&self) -> bool {
        self.tiles.len() == 1
    }

    pub fn remove(&mut self, id: WindowId, recency: &dyn Fn(WindowId) -> u64) {
        let Some(index) = self.find(id) else { return };
        self.tiles.remove(index);
        if self.active > index {
            self.active -= 1;
        } else if self.active == index && index > 0 {
            // Between both neighbors, the most recently focused.
            let last_use = |i: usize| self.tiles.get(i).map(|t| recency(t.id));
            if last_use(index - 1) >= last_use(index) {
                self.active = index - 1;
            }
        }
    }

    pub fn arrange(&self, ctx: &LayoutCtx) -> Vec<(WindowId, Rect)> {
        let area = if self.is_vertical { turn(ctx.area) } else { ctx.area };
        let min_size = |t: &Tile| {
            let size = (ctx.min_size)(t.id);
            if self.is_vertical {
                (size.h, size.w)
            } else {
                (size.w, size.h)
            }
        };
        let (large, stack) = match &self.tiles[..] {
            [] => return Vec::new(),
            [one] => return vec![(one.id, ctx.area)],
            [large, stack @ ..] => (large, stack),
        };

        let widest = stack.iter().map(|t| min_size(t).0).max().unwrap_or(1);
        let ratios = [self.ratio, 1.0 - self.ratio];
        let widths = split_lengths(area.w - ctx.gap, &ratios, &[min_size(large).0, widest]);
        let weights: Vec<f64> = stack.iter().map(|t| t.weight).collect();
        let mins: Vec<i32> = stack.iter().map(|t| min_size(t).1).collect();
        let free = area.h - ctx.gap * (stack.len() as i32 - 1);

        let mut out = vec![(large.id, Rect { w: widths[0], ..area })];
        let (x, mut y) = (area.x + widths[0] + ctx.gap, area.y);
        for (tile, h) in stack.iter().zip(split_lengths(free, &weights, &mins)) {
            out.push((tile.id, Rect::new(x, y, widths[1], h)));
            y += h + ctx.gap;
        }
        if self.is_vertical {
            out.iter_mut().for_each(|(_, rect)| *rect = turn(*rect));
        }
        out
    }

    pub fn neighbor(&self, dir: Direction, ctx: &LayoutCtx) -> Option<WindowId> {
        closest(self.arrange(ctx), self.focused()?, dir, ctx)
    }

    /// Takes the place of its neighbor, and gives it its own.
    pub fn move_focused(&mut self, dir: Direction, ctx: &LayoutCtx) -> bool {
        let Some(other) = self.neighbor(dir, ctx).and_then(|id| self.find(id)) else {
            return false;
        };
        let id = self.tiles[self.active].id;
        self.tiles[self.active].id = std::mem::replace(&mut self.tiles[other].id, id);
        self.active = other;
        true
    }

    /// Grows the focused window by `delta` of the room there is.
    pub fn resize(&mut self, horizontal: bool, delta: f64) {
        if self.tiles.len() < 2 {
            return;
        }
        if horizontal != self.is_vertical {
            let delta = if self.active == 0 { delta } else { -delta };
            self.ratio = (self.ratio + delta).clamp(MIN_SHARE, MAX_SHARE);
        } else if self.active > 0 && self.tiles.len() > 2 {
            let others = |t: &(usize, &Tile)| t.0 != 0 && t.0 != self.active;
            let others: f64 =
                self.tiles.iter().enumerate().filter(others).map(|(_, t)| t.weight).sum();
            let weight = self.tiles[self.active].weight;
            let share = (weight / (weight + others) + delta).clamp(MIN_SHARE, MAX_SHARE);
            for (i, tile) in self.tiles.iter_mut().enumerate() {
                // Normalized so that repeated resizes cannot make the weights drift.
                let kept = (tile.weight / others * (1.0 - share)).max(MIN_WEIGHT);
                tile.weight = if i == self.active { share } else { kept };
            }
        }
    }

    /// Puts the stack under the large window, or back on its right.
    pub fn toggle_split(&mut self) {
        self.is_vertical = !self.is_vertical;
    }

    pub fn reset_sizes(&mut self) {
        self.ratio = RATIO;
        self.tiles.iter_mut().for_each(|t| t.weight = 1.0);
    }

    pub fn resize_to(&mut self, id: WindowId, old: Rect, new: Rect, ctx: &LayoutCtx) {
        let Some(index) = self.find(id).filter(|_| self.tiles.len() > 1) else { return };
        let turned = |r: Rect| if self.is_vertical { turn(r) } else { r };
        let (area, old, new) = (turned(ctx.area), turned(old), turned(new));

        // The edge between the large window and the stack.
        let delta = if index == 0 { new.right() - old.right() } else { new.x - old.x };
        let free = f64::from((area.w - ctx.gap).max(1));
        self.ratio = (self.ratio + f64::from(delta) / free).clamp(MIN_SHARE, MAX_SHARE);
        if index == 0 {
            return;
        }

        // Those in the stack: what one gets, its neighbor loses.
        let free = f64::from((area.h - ctx.gap * (self.tiles.len() as i32 - 2)).max(1));
        let total: f64 = self.tiles[1..].iter().map(|t| t.weight).sum();
        let edges = [(index - 1, new.y - old.y), (index, new.bottom() - old.bottom())];
        for (above, delta) in edges {
            let (Some(a), Some(b)) = (self.tiles.get(above), self.tiles.get(above + 1)) else {
                continue;
            };
            if above > 0 && delta != 0 {
                let both = a.weight + b.weight;
                let least = (total * MIN_SHARE).min(both / 2.0);
                let weight = a.weight + f64::from(delta) / free * total;
                let weight = weight.clamp(least, both - least);
                self.tiles[above].weight = weight;
                self.tiles[above + 1].weight = both - weight;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Size;
    use crate::layout::CenterFocused;

    const AREA: Rect = Rect::new(10, 10, 1010, 610);

    fn id(n: i64) -> WindowId {
        WindowId(n)
    }

    fn ctx<'a>(min_size: &'a dyn Fn(WindowId) -> Size) -> LayoutCtx<'a> {
        LayoutCtx {
            area: AREA,
            gap: 10,
            center_focused: CenterFocused::Never,
            center_single: false,
            min_size,
            recency: &|w| w.0 as u64,
        }
    }

    fn small(_: WindowId) -> Size {
        Size { w: 1, h: 1 }
    }

    fn with(count: i64) -> Master {
        let mut l = Master::default();
        (1..=count).for_each(|n| l.insert(id(n)));
        l
    }

    fn rects(l: &Master) -> Vec<(i64, Rect)> {
        l.arrange(&ctx(&small)).into_iter().map(|(id, r)| (id.0, r)).collect()
    }

    #[test]
    fn the_first_one_is_large() {
        assert_eq!(rects(&with(0)), []);
        assert_eq!(rects(&with(1)), [(1, AREA)]);
        let large = Rect::new(10, 10, 550, 610);
        assert_eq!(rects(&with(2)), [(1, large), (2, Rect::new(570, 10, 450, 610))]);
        assert_eq!(
            rects(&with(3)),
            [(1, large), (2, Rect::new(570, 10, 450, 300)), (3, Rect::new(570, 320, 450, 300))]
        );
    }

    #[test]
    fn the_stack_can_be_underneath() {
        let mut l = with(3);
        l.toggle_split();
        assert_eq!(
            rects(&l),
            [
                (1, Rect::new(10, 10, 1010, 330)),
                (2, Rect::new(10, 350, 500, 270)),
                (3, Rect::new(520, 350, 500, 270))
            ]
        );
        assert_eq!(l.neighbor(Direction::Left, &ctx(&small)), Some(id(2)));
        assert_eq!(l.neighbor(Direction::Up, &ctx(&small)), Some(id(1)));
        // On both axes, with the keyboard and the mouse.
        l.resize(false, 0.1);
        l.resize(true, 0.1);
        assert_eq!(rects(&l)[2].1, Rect::new(420, 290, 600, 330));
        let old = rects(&l)[2].1;
        l.resize_to(id(3), old, Rect::new(470, 320, 550, 300), &ctx(&small));
        assert_eq!(rects(&l)[2].1, Rect::new(470, 320, 550, 300));
    }

    #[test]
    fn windows_trade_places() {
        let mut l = with(3);
        assert_eq!(l.neighbor(Direction::Right, &ctx(&small)), None);
        assert!(!l.move_focused(Direction::Down, &ctx(&small)));
        assert!(l.move_focused(Direction::Left, &ctx(&small)));
        assert_eq!((l.windows(), l.focused()), (vec![id(3), id(2), id(1)], Some(id(3))));
        // From the large one, to the most recent of the stack.
        assert_eq!(l.neighbor(Direction::Right, &ctx(&small)), Some(id(2)));
        // The next one in the stack becomes the large one.
        l.remove(id(3), &|w| w.0 as u64);
        assert_eq!((l.windows(), l.focused()), (vec![id(2), id(1)], Some(id(2))));
    }

    #[test]
    fn the_mouse_moves_the_edges_it_holds() {
        let mut l = with(4);
        let ctx = ctx(&small);
        let before = rects(&l);
        // The right edge of the large one.
        let old = before[0].1;
        l.resize_to(id(1), old, Rect { w: old.w + 100, ..old }, &ctx);
        assert_eq!(rects(&l)[0].1.w, 650);
        assert_eq!(rects(&l)[2].1.w, 350);
        // The top edge of the last one: the first one of the stack stays as it is.
        let old = rects(&l)[3].1;
        l.resize_to(id(4), old, Rect { y: old.y - 50, h: old.h + 50, ..old }, &ctx);
        let after = rects(&l);
        assert_eq!(after[1].1.h, before[1].1.h);
        assert!((after[3].1.h - before[3].1.h - 50).abs() <= 1, "{after:?}");
        assert!((after[2].1.h - before[2].1.h + 50).abs() <= 1, "{after:?}");
        // The edges of the screen do not move.
        l.resize_to(id(4), after[3].1, Rect { h: 900, w: 900, ..after[3].1 }, &ctx);
        assert_eq!(rects(&l), after);
        l.reset_sizes();
        assert_eq!(rects(&l), before);
    }

    #[test]
    fn weights_never_vanish() {
        let mut l = with(4);
        for n in 0..5000 {
            l.focus(id(2 + n % 2));
            l.resize(false, 0.9);
        }
        l.remove(id(3), &|w| w.0 as u64);
        l.focus(id(2));
        l.resize(false, -0.9);
        assert_eq!((rects(&l)[1].1.h, rects(&l)[2].1.h), (60, 540));
    }

    #[test]
    fn minimum_sizes_are_honored() {
        let mut l = with(3);
        l.focus(id(1));
        l.resize(true, -0.5);
        let min = |w: WindowId| match w.0 {
            1 => Size { w: 700, h: 1 },
            3 => Size { w: 200, h: 400 },
            _ => Size { w: 1, h: 1 },
        };
        let out = l.arrange(&ctx(&min));
        assert_eq!((out[0].1.w, out[2].1.h), (700, 400));
        assert_eq!(out[1].1.h, 200);
    }
}
