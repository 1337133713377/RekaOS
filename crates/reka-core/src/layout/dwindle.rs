//! Hyprland-style layout: each new window splits the focused one in two.

use super::{LayoutCtx, Place, MAX_SHARE, MIN_SHARE};
use crate::geometry::{neighbor, Candidate, Direction, Rect, Size};
use crate::wm::WindowId;

#[derive(Clone, Debug)]
enum Node {
    Leaf(WindowId),
    Split {
        /// Side by side when true, stacked otherwise.
        horizontal: bool,
        /// Share of the first child.
        ratio: f64,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    fn leaves(&self, out: &mut Vec<WindowId>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { first, second, .. } => {
                first.leaves(out);
                second.leaves(out);
            }
        }
    }

    fn contains(&self, id: WindowId) -> bool {
        match self {
            Self::Leaf(leaf) => *leaf == id,
            Self::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    fn leaf_mut(&mut self, id: WindowId) -> Option<&mut Node> {
        match self {
            Self::Leaf(leaf) => (*leaf == id).then_some(self),
            Self::Split { first, second, .. } => first.leaf_mut(id).or_else(|| second.leaf_mut(id)),
        }
    }

    /// The smallest subtree that has all of them. `None` if some are not there.
    fn around(&mut self, ids: &[WindowId]) -> Option<&mut Node> {
        let has_all = |node: &Node| !ids.is_empty() && ids.iter().all(|id| node.contains(*id));
        if !has_all(self) {
            return None;
        }
        let deeper = match self {
            Self::Leaf(_) => None,
            Self::Split { first, .. } if has_all(first) => Some(true),
            Self::Split { second, .. } => has_all(second).then_some(false),
        };
        match (self, deeper) {
            (Self::Split { first, .. }, Some(true)) => first.around(ids),
            (Self::Split { second, .. }, Some(false)) => second.around(ids),
            (node, _) => Some(node),
        }
    }

    /// Smallest size the subtree fits in.
    fn min_size(&self, ctx: &LayoutCtx) -> Size {
        match self {
            Self::Leaf(id) => (ctx.min_size)(*id),
            Self::Split { horizontal, first, second, .. } => {
                let (a, b) = (first.min_size(ctx), second.min_size(ctx));
                if *horizontal {
                    Size { w: a.w + ctx.gap + b.w, h: a.h.max(b.h) }
                } else {
                    Size { w: a.w.max(b.w), h: a.h + ctx.gap + b.h }
                }
            }
        }
    }

    fn arrange(&self, area: Rect, ctx: &LayoutCtx, visit: &mut dyn FnMut(&Node, Rect)) {
        visit(self, area);
        let Self::Split { horizontal, ratio, first, second } = self else { return };
        let (a, b) = if *horizontal {
            let (w1, w2) =
                split(area.w, ctx.gap, *ratio, first.min_size(ctx).w, second.min_size(ctx).w);
            (Rect { w: w1, ..area }, Rect { x: area.x + w1 + ctx.gap, w: w2, ..area })
        } else {
            let (h1, h2) =
                split(area.h, ctx.gap, *ratio, first.min_size(ctx).h, second.min_size(ctx).h);
            (Rect { h: h1, ..area }, Rect { y: area.y + h1 + ctx.gap, h: h2, ..area })
        };
        first.arrange(a, ctx, visit);
        second.arrange(b, ctx, visit);
    }

    /// Depth of the deepest split satisfying `wanted(horizontal, id is in first)`
    /// among the ancestors of `id`, which must be in the tree.
    fn split_depth(&self, id: WindowId, wanted: &dyn Fn(bool, bool) -> bool) -> Option<usize> {
        let Self::Split { horizontal, first, second, .. } = self else { return None };
        let in_first = first.contains(id);
        let child = if in_first { first } else { second };
        match child.split_depth(id, wanted) {
            Some(depth) => Some(depth + 1),
            None => wanted(*horizontal, in_first).then_some(0),
        }
    }

    fn split_mut(
        &mut self,
        id: WindowId,
        wanted: &dyn Fn(bool, bool) -> bool,
    ) -> Option<&mut Node> {
        let mut node = self;
        for _ in 0..node.split_depth(id, wanted)? {
            let Self::Split { first, second, .. } = node else { return None };
            node = if first.contains(id) { first } else { second };
        }
        Some(node)
    }
}

/// Splits a length in two around a gap, honoring minimums when both fit.
fn split(total: i32, gap: i32, ratio: f64, min1: i32, min2: i32) -> (i32, i32) {
    let free = (total - gap).max(2);
    let first = (f64::from(free) * ratio).round() as i32;
    let first = if min1.max(1) + min2.max(1) <= free {
        first.clamp(min1.max(1), free - min2.max(1))
    } else {
        first.clamp(1, free - 1)
    };
    (first, free - first)
}

#[derive(Clone, Debug, Default)]
pub struct Dwindle {
    root: Option<Node>,
    /// `Some` exactly when `root` is.
    focused: Option<WindowId>,
}

impl Dwindle {
    pub fn windows(&self) -> Vec<WindowId> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.leaves(&mut out);
        }
        out
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.focused
    }

    pub fn place_of(&self, id: WindowId) -> Option<Place> {
        let mut node = self.root.as_ref()?;
        while let Node::Split { horizontal, ratio, first, second } = node {
            let in_first = first.contains(id);
            let (own, other) = if in_first { (first, second) } else { (second, first) };
            if matches!(**own, Node::Leaf(leaf) if leaf == id) {
                let mut beside = Vec::new();
                other.leaves(&mut beside);
                let side = match (horizontal, in_first) {
                    (true, true) => Direction::Left,
                    (true, false) => Direction::Right,
                    (false, true) => Direction::Up,
                    (false, false) => Direction::Down,
                };
                if !in_first {
                    beside.reverse();
                }
                let share = if in_first { *ratio } else { 1.0 - ratio };
                return Some(Place { beside, side, share });
            }
            node = own;
        }
        None
    }

    pub fn put_back(&mut self, id: WindowId, place: &Place) -> bool {
        let Some(root) = &mut self.root else { return false };
        let there = place.beside.iter().copied().filter(|other| root.contains(*other));
        let there: Vec<WindowId> = there.collect();
        let Some(node) = root.around(&there) else { return false };
        let old = Box::new(std::mem::replace(node, Node::Leaf(id)));
        let new = Box::new(Node::Leaf(id));
        let before = matches!(place.side, Direction::Left | Direction::Up);
        let (first, second) = if before { (new, old) } else { (old, new) };
        let ratio = if before { place.share } else { 1.0 - place.share };
        *node = Node::Split { horizontal: place.side.is_horizontal(), ratio, first, second };
        self.focused = Some(id);
        true
    }

    /// Whether a single window takes all the room.
    pub fn is_filled_by_one(&self) -> bool {
        matches!(self.root, Some(Node::Leaf(_)))
    }

    /// Back to halves.
    pub fn reset_sizes(&mut self) {
        fn reset(node: &mut Node) {
            if let Node::Split { ratio, first, second, .. } = node {
                *ratio = 0.5;
                reset(first);
                reset(second);
            }
        }
        if let Some(root) = &mut self.root {
            reset(root);
        }
    }

    pub fn focus(&mut self, id: WindowId) {
        if self.root.as_ref().is_some_and(|r| r.contains(id)) {
            self.focused = Some(id);
        }
    }

    pub fn insert(&mut self, id: WindowId, ctx: &LayoutCtx) {
        match self.focused {
            Some(target) => {
                let rect = self.rect_of(target, ctx);
                let wide = rect.is_none_or(|r| r.w >= r.h);
                let side = if wide { Direction::Right } else { Direction::Down };
                self.insert_beside(id, target, side);
            }
            None => {
                self.root = Some(Node::Leaf(id));
                self.focused = Some(id);
            }
        }
    }

    pub fn insert_beside(&mut self, id: WindowId, target: WindowId, side: Direction) {
        let leaf = self.root.as_mut().and_then(|root| root.leaf_mut(target));
        if let Some(leaf) = leaf {
            let (old, new) = (Box::new(Node::Leaf(target)), Box::new(Node::Leaf(id)));
            let before = matches!(side, Direction::Left | Direction::Up);
            let (first, second) = if before { (new, old) } else { (old, new) };
            *leaf = Node::Split { horizontal: side.is_horizontal(), ratio: 0.5, first, second };
        } else if let Some(root) = self.root.take() {
            // Unknown target: split the whole tree.
            self.root = Some(Node::Split {
                horizontal: true,
                ratio: 0.5,
                first: Box::new(root),
                second: Box::new(Node::Leaf(id)),
            });
        } else {
            self.root = Some(Node::Leaf(id));
        }
        self.focused = Some(id);
    }

    pub fn remove(&mut self, id: WindowId, recency: &dyn Fn(WindowId) -> u64) {
        /// Returns what is left of `node`, and the leaves that took the free space.
        fn prune(node: Node, id: WindowId, heirs: &mut Vec<WindowId>) -> Option<Node> {
            match node {
                Node::Leaf(leaf) => (leaf != id).then_some(node),
                Node::Split { horizontal, ratio, first, second } => {
                    let first = prune(*first, id, heirs);
                    let second = prune(*second, id, heirs);
                    match (first, second) {
                        (Some(a), Some(b)) => Some(Node::Split {
                            horizontal,
                            ratio,
                            first: Box::new(a),
                            second: Box::new(b),
                        }),
                        (one, other) => {
                            let left = one.or(other);
                            if let Some(node) = &left {
                                node.leaves(heirs);
                            }
                            left
                        }
                    }
                }
            }
        }

        let mut heirs = Vec::new();
        self.root = self.root.take().and_then(|root| prune(root, id, &mut heirs));
        if self.focused == Some(id) {
            self.focused = heirs.into_iter().max_by_key(|w| recency(*w));
        }
    }

    pub fn arrange(&self, ctx: &LayoutCtx) -> Vec<(WindowId, Rect)> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.arrange(ctx.area, ctx, &mut |node, rect| {
                if let Node::Leaf(id) = node {
                    out.push((*id, rect));
                }
            });
        }
        out
    }

    fn rect_of(&self, id: WindowId, ctx: &LayoutCtx) -> Option<Rect> {
        self.arrange(ctx).into_iter().find(|(w, _)| *w == id).map(|(_, r)| r)
    }

    pub fn neighbor(&self, dir: Direction, ctx: &LayoutCtx) -> Option<WindowId> {
        let focused = self.focused?;
        let from = self.rect_of(focused, ctx)?;
        let candidates = self.arrange(ctx).into_iter().map(|(item, rect)| Candidate {
            item,
            rect,
            recency: (ctx.recency)(item),
        });
        neighbor(from, candidates.filter(|c| c.item != focused), dir, false)
    }

    pub fn move_focused(&mut self, dir: Direction, ctx: &LayoutCtx) -> bool {
        let (Some(a), Some(b)) = (self.focused, self.neighbor(dir, ctx)) else {
            return false;
        };
        self.swap(a, b);
        true
    }

    fn swap(&mut self, a: WindowId, b: WindowId) {
        fn walk(node: &mut Node, a: WindowId, b: WindowId) {
            match node {
                Node::Leaf(id) if *id == a => *id = b,
                Node::Leaf(id) if *id == b => *id = a,
                Node::Leaf(_) => {}
                Node::Split { first, second, .. } => {
                    walk(first, a, b);
                    walk(second, a, b);
                }
            }
        }
        if let Some(root) = &mut self.root {
            walk(root, a, b);
        }
    }

    /// Grows the focused window by `delta` of the closest split on that axis.
    pub fn resize(&mut self, horizontal: bool, delta: f64) {
        let (Some(root), Some(id)) = (&mut self.root, self.focused) else { return };
        if let Some(Node::Split { ratio, first, .. }) = root.split_mut(id, &|h, _| h == horizontal)
        {
            let delta = if first.contains(id) { delta } else { -delta };
            *ratio = (*ratio + delta).clamp(MIN_SHARE, MAX_SHARE);
        }
    }

    pub fn toggle_split(&mut self) {
        let (Some(root), Some(id)) = (&mut self.root, self.focused) else { return };
        if let Some(Node::Split { horizontal, .. }) = root.split_mut(id, &|_, _| true) {
            *horizontal = !*horizontal;
        }
    }

    pub fn resize_to(&mut self, id: WindowId, old: Rect, new: Rect, ctx: &LayoutCtx) {
        if !self.root.as_ref().is_some_and(|r| r.contains(id)) {
            return;
        }
        // An edge can only move the split it touches: the right edge of a window is
        // that of the closest horizontal split where the window is on the first side.
        let edges = [
            (true, false, new.x - old.x),
            (true, true, new.right() - old.right()),
            (false, false, new.y - old.y),
            (false, true, new.bottom() - old.bottom()),
        ];
        for (horizontal, is_first, delta) in edges {
            if delta == 0 {
                continue;
            }
            let Some(root) = &mut self.root else { return };
            let Some(node) = root.split_mut(id, &|h, f| h == horizontal && f == is_first) else {
                continue;
            };
            // Any leaf identifies the split, whose area is needed to convert pixels.
            let mut leaves = Vec::new();
            node.leaves(&mut leaves);
            let Some(area) = self.split_area(&leaves, ctx) else { continue };
            let free = (if horizontal { area.w } else { area.h } - ctx.gap).max(1);
            let Some(root) = &mut self.root else { return };
            if let Some(Node::Split { ratio, .. }) =
                root.split_mut(id, &|h, f| h == horizontal && f == is_first)
            {
                *ratio = (*ratio + f64::from(delta) / f64::from(free)).clamp(MIN_SHARE, MAX_SHARE);
            }
        }
    }

    /// Area covered by a set of tiles.
    fn split_area(&self, leaves: &[WindowId], ctx: &LayoutCtx) -> Option<Rect> {
        self.arrange(ctx)
            .into_iter()
            .filter(|(id, _)| leaves.contains(id))
            .map(|(_, r)| r)
            .reduce(|a, b| a.union(&b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::CenterFocused;

    const AREA: Rect = Rect::new(10, 10, 990, 580);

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

    const ONE: &dyn Fn(WindowId) -> Size = &|_| Size { w: 1, h: 1 };

    fn tree(n: i64) -> Dwindle {
        let mut l = Dwindle::default();
        for i in 1..=n {
            l.insert(id(i), &ctx(ONE));
        }
        l
    }

    fn rects(l: &Dwindle) -> Vec<(i64, Rect)> {
        l.arrange(&ctx(ONE)).into_iter().map(|(i, r)| (i.0, r)).collect()
    }

    #[test]
    fn spiral() {
        assert_eq!(rects(&tree(1)), [(1, AREA)]);
        assert_eq!(
            rects(&tree(4)),
            [
                (1, Rect::new(10, 10, 490, 580)),
                (2, Rect::new(510, 10, 490, 285)),
                (3, Rect::new(510, 305, 240, 285)),
                (4, Rect::new(760, 305, 240, 285)),
            ]
        );
    }

    #[test]
    fn removal_gives_space_to_the_sibling() {
        let mut l = tree(4);
        l.remove(id(4), &|w| w.0 as u64);
        assert_eq!(l.focused(), Some(id(3)));
        assert_eq!(rects(&l), rects(&tree(3)));
        // Removing something unfocused leaves the focus alone.
        l.remove(id(1), &|w| w.0 as u64);
        assert_eq!(l.focused(), Some(id(3)));
        l.remove(id(3), &|w| w.0 as u64);
        assert_eq!(rects(&l), [(2, AREA)]);
        l.remove(id(2), &|w| w.0 as u64);
        assert_eq!((l.focused(), l.windows()), (None, vec![]));
        // Unknown windows are ignored.
        let mut l = tree(2);
        l.remove(id(9), &|_| 0);
        assert_eq!(rects(&l), rects(&tree(2)));
    }

    #[test]
    fn navigation_follows_geometry() {
        let mut l = tree(4);
        let c = ctx(ONE);
        assert_eq!(l.neighbor(Direction::Left, &c), Some(id(3)));
        assert_eq!(l.neighbor(Direction::Up, &c), Some(id(2)));
        assert_eq!(l.neighbor(Direction::Right, &c), None);
        assert_eq!(l.neighbor(Direction::Down, &c), None);
        l.focus(id(1));
        assert_eq!(l.neighbor(Direction::Right, &c), Some(id(3)));
        assert_eq!(l.neighbor(Direction::Down, &c), None);
    }

    #[test]
    fn moving_swaps_and_keeps_focus() {
        let mut l = tree(3);
        assert!(l.move_focused(Direction::Left, &ctx(ONE)));
        assert_eq!(l.windows(), [id(3), id(2), id(1)]);
        assert_eq!(l.focused(), Some(id(3)));
        assert!(!l.move_focused(Direction::Left, &ctx(ONE)));
    }

    #[test]
    fn keyboard_resize_grows_the_focused_window() {
        let mut l = tree(2);
        l.resize(true, 0.1);
        assert_eq!(rects(&l)[1].1.w, 588);
        l.focus(id(1));
        l.resize(true, 0.1);
        assert_eq!(rects(&l)[0].1.w, 490);
        // No split on that axis: nothing happens.
        let before = rects(&l);
        l.resize(false, 0.1);
        assert_eq!(rects(&l), before);
    }

    #[test]
    fn mouse_resize_moves_the_touched_split() {
        let mut l = tree(4);
        let old = rects(&l)[2].1;
        // Dragging the left edge of 3 moves the outermost split.
        l.resize_to(id(3), old, Rect::new(old.x - 100, old.y, old.w + 100, old.h), &ctx(ONE));
        let r = rects(&l);
        assert_eq!(r[0].1.w, 390);
        assert_eq!(r[1].1.x, 410);
        // Dragging its right edge moves the split it shares with 4.
        let old = r[2].1;
        l.resize_to(id(3), old, Rect { w: old.w + 50, ..old }, &ctx(ONE));
        let new = rects(&l)[2].1;
        assert_eq!((new.x, new.w), (old.x, old.w + 50));
        // An outer edge has no split to move.
        let before = rects(&l);
        let old = before[0].1;
        l.resize_to(id(1), old, Rect { h: old.h - 80, ..old }, &ctx(ONE));
        assert_eq!(rects(&l), before);
    }

    #[test]
    fn toggling_the_split() {
        let mut l = tree(2);
        l.toggle_split();
        assert_eq!(
            rects(&l),
            [(1, Rect::new(10, 10, 990, 285)), (2, Rect::new(10, 305, 990, 285))]
        );
    }

    #[test]
    fn minimums_bend_the_ratio() {
        let l = tree(2);
        let min: &dyn Fn(WindowId) -> Size = &|w| Size { w: if w.0 == 2 { 700 } else { 1 }, h: 1 };
        let r = l.arrange(&ctx(min));
        assert_eq!((r[0].1.w, r[1].1.w), (280, 700));
    }

    #[test]
    fn insert_beside_every_side() {
        for (side, expected) in [
            (Direction::Left, [2, 1]),
            (Direction::Right, [1, 2]),
            (Direction::Up, [2, 1]),
            (Direction::Down, [1, 2]),
        ] {
            let mut l = tree(1);
            l.insert_beside(id(2), id(1), side);
            assert_eq!(l.windows(), expected.map(id));
            assert_eq!(rects(&l)[0].1.w == 490, side.is_horizontal());
        }
    }
}
