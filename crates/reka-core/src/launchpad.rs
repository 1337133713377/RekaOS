//! The Launchpad: every application in a grid that covers the screen, on several pages next to
//! each other. Lengths are in logical pixels.

use crate::geometry::Direction;

const COLUMNS: usize = 7;
const ROWS: usize = 5;
/// Above the grid, for the search, and below it, for the dots of the pages.
const TOP: f32 = 96.0;
const BOTTOM: f32 = 46.0;
/// Part of the width that is free on each side.
const SIDE: f32 = 0.085;
/// Between an icon and its name, and the height of the name.
const GAP: f32 = 7.0;
pub const NAME: f32 = 18.0;
/// Icons of a cell, at least and at most.
const SMALLEST: f32 = 36.0;
const LARGEST: f32 = 112.0;

/// How icons are placed on a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Of the screen.
    pub width: f32,
    pub height: f32,
    /// Side of an icon.
    pub icon: f32,
    /// Free room at the bottom of the screen.
    pub dock: f32,
    pub count: usize,
}

/// Where something is: its corner, its width and its height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Cell {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

impl Grid {
    /// `dock` is the height of what covers the bottom of the screen.
    pub fn new((width, height): (f32, f32), dock: f32, count: usize) -> Self {
        let mut grid = Self { width, height, icon: 0.0, dock, count };
        let cell = grid.cell(0, 0.0);
        let room = (cell.w * 0.6).min(cell.h - GAP - NAME - 14.0);
        grid.icon = room.clamp(SMALLEST, LARGEST).floor();
        grid
    }

    pub fn per_page(&self) -> usize {
        COLUMNS * ROWS
    }

    pub fn pages(&self) -> usize {
        self.count.div_ceil(self.per_page()).max(1)
    }

    pub fn page_of(&self, index: usize) -> usize {
        index / self.per_page()
    }

    /// The place of an application when the screen shows the page `position`, which is between
    /// two of them while it moves.
    pub fn cell(&self, index: usize, position: f32) -> Cell {
        let place = index % self.per_page();
        let (column, row) = ((place % COLUMNS) as f32, (place / COLUMNS) as f32);
        let side = self.width * SIDE;
        let w = (self.width - 2.0 * side) / COLUMNS as f32;
        let h = (self.height - TOP - BOTTOM - self.dock).max(1.0) / ROWS as f32;
        let page = self.page_of(index) as f32 - position;
        Cell { x: side + column * w + page * self.width, y: TOP + row * h, w, h }
    }

    /// Of the icon in its cell.
    pub fn icon(&self, cell: Cell) -> Cell {
        let height = self.icon + GAP + NAME;
        let (x, y) = (cell.x + (cell.w - self.icon) / 2.0, cell.y + (cell.h - height) / 2.0);
        Cell { x, y, w: self.icon, h: self.icon }
    }

    /// Of its name.
    pub fn name(&self, cell: Cell) -> Cell {
        let icon = self.icon(cell);
        Cell { x: cell.x + 3.0, y: icon.y + icon.h + GAP, w: cell.w - 6.0, h: NAME }
    }

    /// The application at a point, on an icon or on its name.
    pub fn at(&self, x: f32, y: f32, position: f32) -> Option<usize> {
        let is_there = |index: &usize| {
            let cell = self.cell(*index, position);
            let icon = self.icon(cell);
            let height = icon.h + GAP + NAME;
            Cell { h: height, ..icon }.contains(x, y) || self.name(cell).contains(x, y)
        };
        (0..self.count).find(is_there)
    }

    /// The one next to another. Pages follow each other on the sides.
    pub fn step(&self, from: usize, direction: Direction) -> usize {
        let last = self.count.saturating_sub(1);
        let from = from.min(last);
        let per_page = self.per_page();
        let (page, place) = (from / per_page, from % per_page);
        let (column, row) = (place % COLUMNS, place / COLUMNS);
        let to = |page: usize, row: usize, column: usize| {
            // The last page may not have that many.
            (page * per_page + row * COLUMNS + column).min(last)
        };
        match direction {
            Direction::Left if column > 0 => from - 1,
            Direction::Left if page > 0 => to(page - 1, row, COLUMNS - 1),
            Direction::Right if column + 1 < COLUMNS => {
                // At the end of a line that is not full, nowhere to go but the next page.
                to(page, row, column + 1)
            }
            Direction::Right if page + 1 < self.pages() => to(page + 1, row, 0),
            Direction::Up if row > 0 => from - COLUMNS,
            Direction::Down if row + 1 < ROWS && from + COLUMNS <= last => from + COLUMNS,
            _ => from,
        }
    }

    /// Where the search is.
    pub fn field(&self) -> Cell {
        const WIDTH: f32 = 240.0;
        Cell { x: (self.width - WIDTH) / 2.0, y: 34.0, w: WIDTH, h: 30.0 }
    }

    /// The dot of a page.
    pub fn dot(&self, page: usize) -> Cell {
        const SIZE: f32 = 7.0;
        const STEP: f32 = 20.0;
        let whole = (self.pages() - 1) as f32 * STEP;
        let x = self.width / 2.0 - whole / 2.0 + page as f32 * STEP - SIZE / 2.0;
        let y = self.height - self.dock - BOTTOM + 14.0;
        Cell { x, y, w: SIZE, h: SIZE }
    }
}

/// The page to go to when the mouse lets go of them: `from` is the one that was there, and
/// `speed` in pages per second.
pub fn settle(from: usize, position: f32, speed: f32, pages: usize) -> usize {
    /// A quick gesture is enough, even a short one.
    const QUICK: f32 = 0.7;
    const FAR: f32 = 0.35;
    let moved = position - from as f32;
    let to = if speed > QUICK || moved > FAR {
        from + 1
    } else if speed < -QUICK || moved < -FAR {
        from.saturating_sub(1)
    } else {
        from
    };
    to.min(pages.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const SCREEN: (f32, f32) = (1440.0, 900.0);

    #[test]
    fn pages_hold_everything() {
        let grid = Grid::new(SCREEN, 80.0, 80);
        assert_eq!((grid.per_page(), grid.pages()), (35, 3));
        assert_eq!(Grid::new(SCREEN, 80.0, 0).pages(), 1);
        assert_eq!(Grid::new(SCREEN, 80.0, 35).pages(), 1);
        assert_eq!(Grid::new(SCREEN, 80.0, 36).pages(), 2);
        assert!(grid.icon > 60.0 && grid.icon < 112.0, "{}", grid.icon);
        // The second page is on the right of the first one.
        let (first, second) = (grid.cell(0, 0.0), grid.cell(35, 0.0));
        assert_eq!((second.x - first.x, second.y), (SCREEN.0, first.y));
        assert_eq!(grid.cell(35, 1.0), first);
    }

    #[test]
    fn everything_is_on_the_screen() {
        for screen in [SCREEN, (1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0), (1024.0, 600.0)]
        {
            let grid = Grid::new(screen, 76.0, 35);
            for index in 0..35 {
                let cell = grid.cell(index, 0.0);
                let (icon, name) = (grid.icon(cell), grid.name(cell));
                assert!(icon.y >= grid.field().y + grid.field().h, "{screen:?} {icon:?}");
                assert!(name.y + name.h <= grid.dot(0).y + 6.0, "{screen:?} {name:?}");
                assert!(icon.x >= cell.x && icon.x + icon.w <= cell.x + cell.w);
            }
            assert!(grid.dot(0).y + 7.0 < screen.1 - 76.0);
        }
    }

    #[test]
    fn keyboard() {
        let grid = Grid::new(SCREEN, 80.0, 45);
        let go = |from, direction| grid.step(from, direction);
        assert_eq!(go(0, Direction::Right), 1);
        assert_eq!(go(0, Direction::Left), 0);
        assert_eq!(go(0, Direction::Down), 7);
        assert_eq!(go(7, Direction::Up), 0);
        assert_eq!(go(3, Direction::Up), 3);
        // From one page to the other, on the same line if there is one.
        assert_eq!(go(6, Direction::Right), 35);
        assert_eq!(go(35, Direction::Left), 6);
        assert_eq!(go(34, Direction::Right), 44);
        assert_eq!(go(44, Direction::Right), 44);
        assert_eq!(go(38, Direction::Down), 38);
        assert_eq!(go(37, Direction::Down), 44);
    }

    #[test]
    fn gestures() {
        assert_eq!(settle(1, 1.1, 0.0, 3), 1);
        assert_eq!(settle(1, 1.5, 0.0, 3), 2);
        assert_eq!(settle(1, 1.05, 2.0, 3), 2);
        assert_eq!(settle(1, 0.9, -2.0, 3), 0);
        assert_eq!(settle(0, -0.4, -2.0, 3), 0);
        assert_eq!(settle(2, 2.4, 3.0, 3), 2);
    }

    proptest! {
        #[test]
        fn icons_are_found_where_they_are(
            count in 1usize..120, index in 0usize..120, w in 900f32..3000.0, h in 600f32..1700.0,
        ) {
            let index = index % count;
            let grid = Grid::new((w, h), 70.0, count);
            let position = grid.page_of(index) as f32;
            let icon = grid.icon(grid.cell(index, position));
            prop_assert_eq!(grid.at(icon.x + icon.w / 2.0, icon.y + icon.h / 2.0, position), Some(index));
            prop_assert_eq!(grid.at(2.0, 2.0, position), None);
            // Nobody gets lost.
            for direction in Direction::ALL {
                prop_assert!(grid.step(index, direction) < count);
            }
        }
    }
}
