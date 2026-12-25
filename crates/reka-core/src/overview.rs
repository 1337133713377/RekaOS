//! The overview: every window of a workspace at once, side by side, and every workspace in
//! small above them.
//!
//! Only the geometry and the choices are here, in pixels of the screen. Showing the windows is
//! up to the `reka` crate.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::action::{Action, MAX_WORKSPACE};
use crate::anim::Curve;
use crate::geometry::{neighbor, Candidate, Direction, Point, Rect};
use crate::wm::WindowId;

/// A monitor and its workspaces, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Stage {
    /// The part of the monitor that windows can use, covered by the overview.
    pub area: Rect,
    pub scale: f64,
    pub workspaces: Vec<Scene>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub number: u8,
    /// Currently shown by its monitor.
    pub active: bool,
    /// From back to front, where they are while the workspace is shown.
    pub windows: Vec<Actor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actor {
    pub id: WindowId,
    pub rect: Rect,
    /// Higher for the ones that had the focus last.
    pub recency: u64,
}

/// A workspace, and one of its windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub workspace: u8,
    pub window: Option<WindowId>,
}

impl Choice {
    /// What goes there.
    pub fn action(self) -> Action {
        match self.window {
            Some(id) => Action::FocusWindow(id),
            None => Action::FocusWorkspace(self.workspace),
        }
    }
}

/// Something that has a place in the overview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// In small, at the top.
    Workspace(u8),
    /// Large enough to be recognized.
    Window(WindowId),
    /// The same in its workspace, in small.
    Mini(WindowId),
    /// Opens another workspace, on the monitor at this position.
    Add(usize),
    /// Behind the workspaces in small.
    Strip(usize),
}

pub type Places = HashMap<Part, Rect>;

#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    stages: Vec<Stage>,
    choice: Choice,
    /// What must be visible: the last choice made with the keyboard. If it followed the
    /// mouse, everything would move under it.
    camera: Choice,
}

/// Sizes in logical pixels. Of the workspaces in small, whose shape is the one of the monitor.
const LEAST_CARD: f64 = 56.0;
const MOST_CARD: f64 = 96.0;
/// Between two of them, and around all of them.
const CARD_GAP: f64 = 18.0;
const STRIP_MARGIN: f64 = 14.0;
/// Below each one, for its name.
pub const CARD_TITLE: f64 = 24.0;
/// Of what adds one.
const ADD: f64 = 44.0;
/// Around the windows, and between them.
const MARGIN: f64 = 40.0;
const GAP: f64 = 34.0;
/// Below each window, for its title.
pub const TITLE: f64 = 34.0;
/// Windows never look larger than this.
const MAX_ZOOM: f64 = 0.92;

impl Overview {
    /// At least one stage must have a workspace.
    pub fn new(stages: Vec<Stage>, choice: Choice) -> Self {
        let mut overview = Self { stages: Vec::new(), choice, camera: choice };
        overview.update(stages);
        overview
    }

    pub fn stages(&self) -> &[Stage] {
        &self.stages
    }

    pub fn choice(&self) -> Choice {
        self.choice
    }

    /// Something changed: keeps the choice as long as it makes sense.
    pub fn update(&mut self, stages: Vec<Stage>) {
        self.stages = stages;
        self.choice = self.valid(self.choice);
        self.camera = self.valid(self.camera);
    }

    fn valid(&self, choice: Choice) -> Choice {
        let has_it = |scene: &&Scene| scene.windows.iter().any(|w| Some(w.id) == choice.window);
        if let Some(scene) = self.scenes().find(has_it) {
            // It may have been sent somewhere else.
            return Choice { workspace: scene.number, ..choice };
        }
        let known = self.scenes().find(|scene| scene.number == choice.workspace);
        let scene = known.or_else(|| self.scenes().find(|s| s.active));
        scene.or_else(|| self.scenes().next()).map_or(choice, enter)
    }

    fn scenes(&self) -> impl Iterator<Item = &Scene> {
        self.stages.iter().flat_map(|stage| &stage.workspaces)
    }

    /// The first number that no workspace has.
    fn unused(&self) -> Option<u8> {
        (1..=MAX_WORKSPACE).find(|n| self.scenes().all(|scene| scene.number != *n))
    }

    /// The workspace whose windows a monitor shows in large.
    pub fn shown(&self, stage: &Stage) -> Option<u8> {
        let has = |f: &dyn Fn(&&Scene) -> bool| stage.workspaces.iter().find(f);
        let camera = has(&|scene| scene.number == self.camera.workspace);
        let scene = camera.or_else(|| has(&|scene| scene.active));
        scene.or(stage.workspaces.first()).map(|scene| scene.number)
    }

    // ----- Where everything is -----

    /// Everything, once the overview is there.
    pub fn far(&self) -> Places {
        let views = self.stages.iter().enumerate();
        views.flat_map(|(index, stage)| self.view(index, stage, None)).collect()
    }

    /// As without the overview, once the choice is made if `chosen` is set: the monitor
    /// that has it shows its workspace.
    pub fn near(&self, chosen: bool) -> Places {
        let view = |(index, stage): (usize, &Stage)| {
            let find = |f: &dyn Fn(&&Scene) -> bool| stage.workspaces.iter().find(f);
            let target = find(&|scene| chosen && scene.number == self.choice.workspace);
            let shown = target.or_else(|| find(&|scene| scene.active));
            self.view(index, stage, Some(shown.map_or(0, |scene| scene.number)))
        };
        self.stages.iter().enumerate().flat_map(view).collect()
    }

    /// `real` is the workspace whose windows are in their own place, the rest being out of
    /// sight.
    fn view(&self, index: usize, stage: &Stage, real: Option<u8>) -> Vec<(Part, Rect)> {
        let shown = real.or_else(|| self.shown(stage)).unwrap_or(0);
        let position = stage.workspaces.iter().position(|scene| scene.number == shown).unwrap_or(0);
        let mut places = self.strip(index, stage, real.is_some());
        for (n, scene) in stage.workspaces.iter().enumerate() {
            // The others are next to it, on its sides.
            let away = (n as i32 - position as i32) * (stage.area.w + stage.pixels(GAP));
            let rects = match real {
                Some(_) => scene.windows.iter().map(|w| w.rect).collect(),
                None => stage.spread(scene),
            };
            let windows = scene.windows.iter().zip(rects);
            places.extend(windows.map(|(w, rect)| (Part::Window(w.id), rect.offset(away, 0))));
        }
        places
    }

    /// The workspaces in small.
    fn strip(&self, index: usize, stage: &Stage, is_away: bool) -> Vec<(Part, Rect)> {
        let area = stage.area;
        let (card, gap) = (stage.card(), stage.pixels(CARD_GAP));
        let height = stage.strip_height();
        let up = if is_away { -height } else { 0 };
        let count = stage.workspaces.len() as i32;
        let total = count * card.w + (count - 1) * gap;
        let (add, margin) = (stage.pixels(ADD), stage.pixels(STRIP_MARGIN));
        let (first, last) = (area.x + margin, area.right() - 2 * margin - add);
        // In the middle if everything fits, or else around what must be visible.
        let x = if total <= last - first && area.x + (area.w + total) / 2 <= last {
            area.x + (area.w - total) / 2
        } else if total <= last - first {
            last - total
        } else {
            let shown = self.shown(stage);
            let wanted = stage.workspaces.iter().position(|scene| Some(scene.number) == shown);
            let wanted = wanted.unwrap_or(0) as i32 * (card.w + gap);
            ((first + last - card.w) / 2 - wanted).clamp(last - total, first)
        };
        let y = area.y + margin + up;
        let mut places = vec![
            (Part::Strip(index), Rect { h: height, ..area }.offset(0, up)),
            (Part::Add(index), Rect::new(last + margin, y + (card.h - add) / 2, add, add)),
        ];
        for (n, scene) in stage.workspaces.iter().enumerate() {
            let card = Rect { x: x + n as i32 * (card.w + gap), y, ..card };
            places.push((Part::Workspace(scene.number), card));
            let zoom = f64::from(card.w) / f64::from(area.w.max(1));
            let corner = (f64::from(card.x), f64::from(card.y));
            places.extend(scene.windows.iter().filter_map(|w| {
                // Long workspaces go out of the monitor.
                let seen = place(w.rect.intersection(&area)?, area, zoom, corner);
                Some((Part::Mini(w.id), seen))
            }));
        }
        places
    }

    /// What is displayed at this point.
    pub fn at(&self, p: Point) -> Option<Choice> {
        let (index, stage) =
            self.stages.iter().enumerate().find(|(_, stage)| stage.area.contains(p))?;
        let places: Places = self.view(index, stage, None).into_iter().collect();
        let is_there = |part: Part| places.get(&part).is_some_and(|rect| rect.contains(p));
        if is_there(Part::Strip(index)) {
            if is_there(Part::Add(index)) {
                return Some(Choice { workspace: self.unused()?, window: None });
            }
            let title = stage.pixels(CARD_TITLE);
            let is_card = |scene: &&Scene| {
                let card = places.get(&Part::Workspace(scene.number));
                card.is_some_and(|card| Rect { h: card.h + title, ..*card }.contains(p))
            };
            let scene = stage.workspaces.iter().find(is_card)?;
            return Some(Choice { workspace: scene.number, window: None });
        }
        let shown = self.shown(stage)?;
        let scene = stage.workspaces.iter().find(|scene| scene.number == shown)?;
        let window = scene.windows.iter().rev().find(|w| is_there(Part::Window(w.id)))?;
        Some(Choice { workspace: shown, window: Some(window.id) })
    }

    // ----- Choosing -----

    /// With the mouse.
    pub fn point(&mut self, choice: Choice) {
        self.choice = choice;
    }

    fn choose(&mut self, choice: Choice) {
        self.choice = choice;
        self.camera = choice;
    }

    /// Goes to a workspace, if it is displayed.
    pub fn choose_workspace(&mut self, number: u8) -> bool {
        let choice = self.scenes().find(|scene| scene.number == number).map(enter);
        choice.map(|choice| self.choose(choice)).is_some()
    }

    /// To the closest window in a direction: first in the same workspace, then in another
    /// monitor, and in the workspace before or after it at last.
    pub fn step(&mut self, dir: Direction) {
        let targets = self.targets();
        let Some(from) = targets.iter().find(|t| t.choice == self.choice).copied() else {
            // The mouse is over something else than a window.
            if !self.choose_workspace(self.choice.workspace) {
                self.choose(self.camera);
            }
            return;
        };
        let search = |diagonal: bool, wanted: &dyn Fn(&Shown) -> bool| {
            let others = targets.iter().filter(|t| t.choice != from.choice && wanted(t));
            let candidate =
                |t: &Shown| Candidate { item: t.choice, rect: t.rect, recency: t.recency };
            neighbor(from.rect, others.map(candidate), dir, diagonal)
        };
        let is_forward = matches!(dir, Direction::Right | Direction::Down);
        let next = search(true, &|t| t.choice.workspace == from.choice.workspace)
            .or_else(|| search(true, &|t| t.stage != from.stage))
            .or_else(|| self.beside(is_forward).map(enter));
        self.choose(next.unwrap_or(from.choice));
    }

    /// To the workspace before or after it, on the same monitor.
    pub fn step_workspace(&mut self, forward: bool) {
        if let Some(choice) = self.beside(forward).map(enter) {
            self.choose(choice);
        }
    }

    /// The workspace before or after it, on the same monitor.
    fn beside(&self, forward: bool) -> Option<&Scene> {
        let is_chosen = |scene: &Scene| scene.number == self.camera.workspace;
        let stage = self.stages.iter().find(|stage| stage.workspaces.iter().any(is_chosen))?;
        let index = stage.workspaces.iter().position(is_chosen)?;
        let next = if forward { index + 1 } else { index.checked_sub(1)? };
        stage.workspaces.get(next)
    }

    /// Everything that can be chosen: the windows in large, and the workspace if it has none.
    fn targets(&self) -> Vec<Shown> {
        let places = self.far();
        let mut targets = Vec::new();
        for (index, stage) in self.stages.iter().enumerate() {
            let number = self.shown(stage);
            let Some(scene) = stage.workspaces.iter().find(|s| Some(s.number) == number) else {
                continue;
            };
            let shown = |window, rect, recency| Shown {
                stage: index,
                choice: Choice { workspace: scene.number, window },
                rect,
                recency,
            };
            if scene.windows.is_empty() {
                targets.push(shown(None, stage.room(), 0));
            }
            targets.extend(scene.windows.iter().filter_map(|w| {
                Some(shown(Some(w.id), *places.get(&Part::Window(w.id))?, w.recency))
            }));
        }
        targets
    }
}

/// A workspace, with the window that had the focus last.
fn enter(scene: &Scene) -> Choice {
    let window = scene.windows.iter().max_by_key(|w| w.recency).map(|w| w.id);
    Choice { workspace: scene.number, window }
}

#[derive(Clone, Copy)]
struct Shown {
    stage: usize,
    choice: Choice,
    rect: Rect,
    recency: u64,
}

impl Stage {
    fn pixels(&self, length: f64) -> i32 {
        (length * self.scale).round() as i32
    }

    /// A workspace in small, somewhere.
    fn card(&self) -> Rect {
        let height = (f64::from(self.area.h) / self.scale * 0.1).clamp(LEAST_CARD, MOST_CARD);
        let h = self.pixels(height).min(self.area.h / 4).max(1);
        let w = (f64::from(h) * f64::from(self.area.w) / f64::from(self.area.h.max(1))) as i32;
        Rect::new(0, 0, w.clamp(1, self.area.w.max(1)), h)
    }

    fn strip_height(&self) -> i32 {
        self.card().h + self.pixels(STRIP_MARGIN + CARD_TITLE + 4.0)
    }

    /// Where the windows go.
    fn room(&self) -> Rect {
        let strip = self.strip_height();
        let (x, y) = (self.pixels(MARGIN), self.pixels(MARGIN * 0.7));
        let bottom = self.pixels(TITLE + 6.0);
        let w = (self.area.w - 2 * x).max(1);
        let h = (self.area.h - strip - y - bottom).max(1);
        Rect::new(self.area.x + x, self.area.y + strip + y, w, h)
    }

    /// Places the windows of a workspace side by side, as large as possible.
    fn spread(&self, scene: &Scene) -> Vec<Rect> {
        let room = self.room();
        let count = scene.windows.len();
        if count == 0 {
            return Vec::new();
        }
        // As one would read them: from left to right, one line after the other.
        let mut order: Vec<usize> = (0..count).collect();
        let line = |rect: Rect| (rect.center().y - self.area.y) * 3 / self.area.h.max(1);
        order.sort_by_key(|i| {
            let rect = scene.windows[*i].rect;
            // What scrolls out of the monitor is on one line.
            (if rect.h * 3 > self.area.h * 2 { 0 } else { line(rect) }, rect.center().x, *i)
        });
        let best = (1..=count.min(5))
            .map(|rows| (self.fit(scene, &order, rows, room), rows))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let (zoom, rows) = best.unwrap_or((0.1, 1));
        let gap = self.gaps(count, rows, room);

        let mut places = vec![Rect::default(); count];
        let lines: Vec<&[usize]> = split(&order, rows);
        let height = |line: &[usize]| {
            let heights = line.iter().map(|i| f64::from(scene.windows[*i].rect.h));
            heights.fold(0.0, f64::max) * zoom
        };
        let total: f64 =
            lines.iter().map(|line| height(line)).sum::<f64>() + gap.1 * (rows - 1) as f64;
        let mut y = f64::from(room.y) + (f64::from(room.h) - total) / 2.0;
        for line in lines {
            let widths = line.iter().map(|i| f64::from(scene.windows[*i].rect.w) * zoom);
            let width = widths.sum::<f64>() + gap.0 * (line.len() - 1) as f64;
            let mut x = f64::from(room.x) + (f64::from(room.w) - width) / 2.0;
            let high = height(line);
            for i in line {
                let rect = scene.windows[*i].rect;
                let (w, h) = (f64::from(rect.w) * zoom, f64::from(rect.h) * zoom);
                let top = y + (high - h) / 2.0;
                let round = |v: f64| v.round() as i32;
                places[*i] = Rect::new(round(x), round(top), round(w).max(1), round(h).max(1));
                x += w + gap.0;
            }
            y += high + gap.1;
        }
        places
    }

    /// Between two windows side by side, and between two lines of them. They cannot take all the
    /// room of a tiny screen.
    fn gaps(&self, count: usize, rows: usize, room: Rect) -> (f64, f64) {
        const MOST: f64 = 0.35;
        let limited = |gap: f64, room: i32, count: usize| {
            let most = f64::from(room) * MOST / count.saturating_sub(1).max(1) as f64;
            f64::from(self.pixels(gap)).min(most)
        };
        let columns = count.div_ceil(rows.max(1));
        (limited(GAP, room.w, columns), limited(TITLE + 10.0, room.h, rows))
    }

    /// How large windows can be in so many lines.
    fn fit(&self, scene: &Scene, order: &[usize], rows: usize, room: Rect) -> f64 {
        let lines = split(order, rows);
        let gap = self.gaps(order.len(), rows, room);
        let size = |i: &usize| scene.windows[*i].rect;
        let mut zoom = MAX_ZOOM;
        let mut heights = 0.0;
        for line in &lines {
            let widths: f64 = line.iter().map(|i| f64::from(size(i).w.max(1))).sum();
            let free = f64::from(room.w) - gap.0 * (line.len().max(1) - 1) as f64;
            zoom = zoom.min(free / widths);
            heights += line.iter().map(|i| f64::from(size(i).h.max(1))).fold(0.0, f64::max);
        }
        let free = f64::from(room.h) - gap.1 * (rows - 1) as f64;
        // Something must be visible, whatever happens.
        zoom.min(free / heights).max(0.01)
    }
}

/// Cuts a list into lines of about the same length.
fn split(order: &[usize], rows: usize) -> Vec<&[usize]> {
    let count = order.len();
    (0..rows).map(|n| &order[count * n / rows..count * (n + 1) / rows]).collect()
}

/// A rectangle seen from further away. `area` is what has its corner at `to`.
fn place(rect: Rect, area: Rect, zoom: f64, to: (f64, f64)) -> Rect {
    let x = |v: i32| (to.0 + f64::from(v - area.x) * zoom).round() as i32;
    let y = |v: i32| (to.1 + f64::from(v - area.y) * zoom).round() as i32;
    let (left, top) = (x(rect.x), y(rect.y));
    Rect::new(left, top, (x(rect.right()) - left).max(1), (y(rect.bottom()) - top).max(1))
}

/// Everything going from one place to another at once.
#[derive(Clone, Debug)]
pub struct Motion {
    from: Places,
    to: Places,
    start: Instant,
    duration: Duration,
    curve: Curve,
}

impl Motion {
    /// Everything is still, at first.
    pub fn new(at: Places, duration: Duration, curve: Curve, now: Instant) -> Self {
        let start = now.checked_sub(duration).unwrap_or(now);
        Self { from: Places::new(), to: at, start, duration, curve }
    }

    /// Goes elsewhere, from wherever everything is now.
    pub fn go(&mut self, to: Places, now: Instant) {
        if to != self.to {
            self.from = self.places(now);
            self.to = to;
            self.start = now;
        }
    }

    pub fn is_over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }

    /// Where everything is at this time. What was not there before does not move.
    pub fn places(&self, now: Instant) -> Places {
        if self.is_over(now) {
            return self.to.clone();
        }
        let elapsed = now.saturating_duration_since(self.start).as_secs_f64();
        let t = self.curve.at(elapsed / self.duration.as_secs_f64());
        let between = |a: i32, b: i32| a + (f64::from(b - a) * t).round() as i32;
        let along = |(part, to): (&Part, &Rect)| {
            let from = self.from.get(part).unwrap_or(to);
            let (x, y) = (between(from.x, to.x), between(from.y, to.y));
            let (right, bottom) =
                (between(from.right(), to.right()), between(from.bottom(), to.bottom()));
            (*part, Rect::new(x, y, right - x, bottom - y))
        };
        self.to.iter().map(along).collect()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const AREA: Rect = Rect::new(0, 40, 1920, 1000);

    fn actor(id: i64, x: i32, w: i32) -> Actor {
        let rect = Rect::new(AREA.x + x, AREA.y + 10, w, AREA.h - 20);
        Actor { id: WindowId(id), rect, recency: id as u64 }
    }

    fn scene(number: u8, active: bool, windows: Vec<Actor>) -> Scene {
        Scene { number, active, windows }
    }

    fn chosen(workspace: u8, window: i64) -> Choice {
        Choice { workspace, window: Some(WindowId(window)) }
    }

    fn empty(workspace: u8) -> Choice {
        Choice { workspace, window: None }
    }

    /// Three workspaces: two windows side by side, a strip of five, and nothing.
    fn sample() -> Overview {
        let strip = (0..5).map(|i| actor(10 + i, (i as i32 - 1) * 960, 940)).collect();
        let stage = Stage {
            area: AREA,
            scale: 1.0,
            workspaces: vec![
                scene(1, true, vec![actor(1, 10, 940), actor(2, 970, 940)]),
                scene(2, false, strip),
                scene(4, false, Vec::new()),
            ],
        };
        Overview::new(vec![stage], chosen(1, 1))
    }

    fn card(places: &Places, number: u8) -> Rect {
        places[&Part::Workspace(number)]
    }

    fn window(places: &Places, id: i64) -> Rect {
        places[&Part::Window(WindowId(id))]
    }

    #[test]
    fn workspaces_are_above_the_windows() {
        let far = sample().far();
        let strip = far[&Part::Strip(0)];
        let cards = [1, 2, 4].map(|n| card(&far, n));
        assert!(cards.iter().all(|card| strip.contains_rect(card)), "{cards:?} {strip:?}");
        assert!(strip.contains_rect(&far[&Part::Add(0)]));
        // In the middle, with the shape of the monitor.
        assert!((cards[1].center().x - AREA.center().x).abs() <= 1);
        let shape = |r: Rect| f64::from(r.w) / f64::from(r.h);
        assert!((shape(cards[0]) - shape(AREA)).abs() < 0.03);
        // Windows are there twice, with their own shape.
        let (large, small) = (window(&far, 1), far[&Part::Mini(WindowId(1))]);
        assert!(cards[0].contains_rect(&small));
        assert!(large.y >= strip.bottom() && AREA.contains_rect(&large));
        assert!((shape(large) - 940.0 / 980.0).abs() < 0.01 && large.w > 4 * small.w);
        // The others are out of sight, as is what goes out of the monitor.
        assert!(!window(&far, 10).intersects(&AREA));
        assert!(!far.contains_key(&Part::Mini(WindowId(14))));
    }

    #[test]
    fn near_is_the_real_place() {
        let mut overview = sample();
        let near = overview.near(false);
        assert_eq!(window(&near, 2), overview.stages()[0].workspaces[0].windows[1].rect);
        assert!(!near[&Part::Strip(0)].intersects(&AREA) && !card(&near, 2).intersects(&AREA));
        // After choosing another workspace, that one has the place.
        overview.choose_workspace(2);
        let real = overview.stages()[0].workspaces[1].windows[1].rect;
        assert_eq!(window(&overview.near(true), 11), real);
        assert!(!window(&overview.near(false), 11).intersects(&AREA));
    }

    #[test]
    fn arrows_go_everywhere() {
        use Direction::*;
        let mut overview = sample();
        for (dir, expected) in [
            (Left, chosen(1, 1)),
            (Right, chosen(1, 2)),
            // Then to the next workspace.
            (Right, chosen(2, 14)),
            (Left, chosen(2, 13)),
            (Down, empty(4)),
            (Down, empty(4)),
            (Up, chosen(2, 14)),
            (Up, chosen(2, 11)),
            (Up, chosen(1, 2)),
        ] {
            overview.step(dir);
            assert_eq!(overview.choice(), expected, "{dir:?}");
            // Always in sight.
            let rect = place_of(&overview, expected);
            assert!(AREA.contains_rect(&rect), "{expected:?} {rect:?}");
        }
        overview.step_workspace(true);
        assert_eq!(overview.choice(), chosen(2, 14));
        assert!(!overview.choose_workspace(3));
        assert_eq!(chosen(2, 14).action(), Action::FocusWindow(WindowId(14)));
        overview.choose_workspace(4);
        assert_eq!(overview.choice().action(), Action::FocusWorkspace(4));
    }

    fn place_of(overview: &Overview, choice: Choice) -> Rect {
        let part = choice.window.map_or(Part::Workspace(choice.workspace), Part::Window);
        overview.far()[&part]
    }

    #[test]
    fn the_mouse_finds_windows_and_workspaces() {
        let mut overview = sample();
        let far = overview.far();
        assert_eq!(overview.at(window(&far, 2).center()), Some(chosen(1, 2)));
        assert_eq!(overview.at(card(&far, 4).center()), Some(empty(4)));
        assert_eq!(overview.at(Point { x: AREA.x + 1, y: AREA.y + 1 }), None);
        assert_eq!(overview.at(Point { x: -5, y: 0 }), None);
        // A new workspace takes the first free number.
        assert_eq!(overview.at(far[&Part::Add(0)].center()), Some(empty(3)));
        // Nothing moves under it.
        overview.point(empty(2));
        assert_eq!(overview.far(), far);
        // Over something else, the keyboard starts with what this is about.
        overview.step(Direction::Left);
        assert_eq!(overview.choice(), chosen(2, 14));
        overview.point(empty(3));
        overview.step(Direction::Left);
        assert_eq!(overview.choice(), chosen(2, 14));
    }

    #[test]
    fn choices_survive_changes() {
        let mut overview = sample();
        overview.point(chosen(2, 11));
        let mut stages = overview.stages().to_vec();
        // The window goes to another workspace.
        let moved = stages[0].workspaces[1].windows.remove(1);
        stages[0].workspaces[0].windows.push(moved);
        overview.update(stages.clone());
        assert_eq!(overview.choice(), chosen(1, 11));
        // It is closed: the last one that had the focus replaces it.
        stages[0].workspaces[0].windows.pop();
        overview.update(stages.clone());
        assert_eq!(overview.choice(), chosen(1, 2));
        // The workspace is gone.
        stages[0].workspaces.remove(0);
        overview.update(stages);
        assert_eq!(overview.choice(), chosen(2, 14));
    }

    #[test]
    fn two_monitors() {
        let right = Rect::new(1920, 0, 2560, 1400);
        let actor = Actor { id: WindowId(50), rect: right.inset(20), recency: 9 };
        let mut stages = sample().stages().to_vec();
        stages.push(Stage {
            area: right,
            scale: 1.5,
            workspaces: vec![scene(3, true, vec![actor])],
        });
        let mut overview = Overview::new(stages, chosen(1, 2));
        overview.step(Direction::Right);
        assert_eq!(overview.choice(), chosen(3, 50));
        // The first one still shows what it did.
        assert!(window(&overview.far(), 2).intersects(&AREA));
        overview.step(Direction::Left);
        assert_eq!(overview.choice(), chosen(1, 2));
        let center = window(&overview.far(), 50).center();
        assert_eq!(overview.at(center), Some(chosen(3, 50)));
    }

    #[test]
    fn everything_moves_together() {
        let overview = sample();
        let start = Instant::now();
        let ms = |ms: u64| start + Duration::from_millis(ms);
        let mut motion =
            Motion::new(overview.near(false), Duration::from_millis(100), Curve::Linear, start);
        assert!(motion.is_over(start));
        assert_eq!(motion.places(start), overview.near(false));
        motion.go(overview.far(), start);
        assert!(!motion.is_over(ms(99)));
        assert_eq!(motion.places(start), overview.near(false));
        assert_eq!(motion.places(ms(100)), overview.far());
        let half = motion.places(ms(50));
        let (near, far) = (window(&overview.near(false), 1).w, window(&overview.far(), 1).w);
        assert!((window(&half, 1).w - (near + far) / 2).abs() <= 1);
        // Turning back starts from there, without a jump.
        motion.go(overview.near(false), ms(50));
        assert_eq!(motion.places(ms(50)), half);
        assert_eq!(motion.places(ms(150)), overview.near(false));
        // Going where it already goes changes nothing.
        motion.go(overview.near(false), ms(120));
        assert!(motion.is_over(ms(150)));
    }

    proptest! {
        #[test]
        fn the_choice_is_always_visible(
            counts in prop::collection::vec(0usize..9, 1..12),
            width in 400i32..2500,
            height in 400i32..1500,
            scale in prop::sample::select(vec![1.0, 1.25, 1.5, 2.0]),
            steps in prop::collection::vec(0usize..6, 0..30),
        ) {
            let area = Rect::new(-100, 50, width, height);
            let mut id = 0;
            let workspaces = counts.iter().enumerate().map(|(n, count)| {
                let windows = (0..*count).map(|i| {
                    id += 1;
                    let (x, y) = (area.x + (i as i32 - 1) * width / 2, area.y + id as i32 % 90);
                    let rect = Rect::new(x, y, width / 2, height / (1 + id as i32 % 3));
                    Actor { id: WindowId(id), rect, recency: id as u64 }
                });
                Scene { number: n as u8 + 1, active: n == 0, windows: windows.collect() }
            });
            let stage = Stage { area, scale, workspaces: workspaces.collect() };
            let room = stage.room();
            let mut overview = Overview::new(vec![stage], empty(1));
            for step in steps {
                match step {
                    4 => overview.step_workspace(true),
                    5 => overview.step_workspace(false),
                    _ => overview.step(Direction::ALL[step]),
                }
                let choice = overview.choice();
                let rect = place_of(&overview, choice);
                prop_assert!(rect.intersects(&area), "{:?} {:?}", rect, area);
                prop_assert!(overview.at(rect.center()).is_some());
            }
            // Nothing overlaps.
            let far = overview.far();
            for n in 1..counts.len() as u8 {
                prop_assert!(card(&far, n).right() < card(&far, n + 1).x);
            }
            let shown = overview.shown(&overview.stages()[0]).unwrap();
            let windows = &overview.stages()[0].workspaces[usize::from(shown) - 1].windows;
            let rects: Vec<Rect> = windows.iter().map(|w| far[&Part::Window(w.id)]).collect();
            for (i, rect) in rects.iter().enumerate() {
                prop_assert!(room.inset(-3).contains_rect(rect), "{:?} {:?}", rect, room);
                for other in &rects[..i] {
                    prop_assert!(!rect.intersects(other), "{:?} {:?}", rect, other);
                }
            }
        }
    }
}
