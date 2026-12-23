//! The overview: every workspace at once, as seen from further away.
//!
//! Each monitor shows its own workspaces one above the other, like niri. Only the geometry
//! and the choices are here, in pixels of the screen. Showing the windows is up to the
//! `reka` crate.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::action::Action;
use crate::anim::Curve;
use crate::geometry::{neighbor, Candidate, Direction, Point, Rect};
use crate::wm::WindowId;

/// A monitor and its workspaces, from top to bottom.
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
    Workspace(u8),
    Window(WindowId),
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

/// Sizes in logical pixels, except the zooms. Three workspaces fit, even on a small screen.
const MIN_ZOOM: f64 = 0.25;
const MAX_ZOOM: f64 = 0.6;
/// Above each workspace, for its title.
pub const TITLE: f64 = 38.0;
/// Between a workspace and the title of the next one.
const GAP: f64 = 12.0;
/// Around everything.
const MARGIN: f64 = 24.0;
/// Around each window, for its border.
const BORDER: f64 = 2.0;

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

    // ----- Where everything is -----

    /// Everything, from far away.
    pub fn far(&self) -> Places {
        self.stages.iter().flat_map(|stage| self.far_view(stage)).collect()
    }

    /// As without the overview, once the choice is made if `chosen` is set: the monitor
    /// that has it shows its workspace.
    pub fn near(&self, chosen: bool) -> Places {
        let view = |stage: &Stage| {
            let find = |f: &dyn Fn(&Scene) -> bool| stage.workspaces.iter().position(f);
            let target = find(&|scene| chosen && scene.number == self.choice.workspace);
            let shown = target.or_else(|| find(&|scene| scene.active)).unwrap_or(0);
            // The same distance as from far away, seen from here.
            let (zoom, gap) = stage.zoom();
            let step = f64::from(stage.area.h) + gap / zoom;
            let (x, y) = (f64::from(stage.area.x), f64::from(stage.area.y));
            stage.view(1.0, (x, y - step * shown as f64), step, 0, |_| 0.0)
        };
        self.stages.iter().flat_map(view).collect()
    }

    fn far_view(&self, stage: &Stage) -> Vec<(Part, Rect)> {
        let area = stage.area;
        let (zoom, gap) = stage.zoom();
        let (w, h) = (f64::from(area.w) * zoom, f64::from(area.h) * zoom);
        let step = h + gap;
        let total = step * stage.workspaces.len() as f64 - gap;
        let (first, last) = stage.room();
        // In the middle if everything fits, or else around what must be visible.
        let position = |f: &dyn Fn(&Scene) -> bool| stage.workspaces.iter().position(f);
        let wanted = position(&|scene| scene.number == self.camera.workspace)
            .or_else(|| position(&|scene| scene.active))
            .unwrap_or(0) as f64;
        let y = if total <= last - first {
            (first + last - total) / 2.0
        } else {
            let centered = (first + last - h) / 2.0 - step * wanted;
            centered.clamp(last - total, first)
        };
        let x = f64::from(area.x) + (f64::from(area.w) - w) / 2.0;

        // A long workspace slides sideways, to show the right window.
        let margin = MARGIN * stage.scale;
        let slide = |scene: &Scene| {
            let window = scene.windows.iter().find(|w| Some(w.id) == self.camera.window);
            let Some(rect) = window.map(|w| w.rect) else { return 0.0 };
            let left = x + f64::from(rect.x - area.x) * zoom;
            let right = left + f64::from(rect.w) * zoom;
            let (least, most) = (f64::from(area.x) + margin, f64::from(area.right()) - margin);
            if left < least {
                least - left
            } else {
                (most - right).min(0.0).max(least - left)
            }
        };
        let border = (BORDER * stage.scale).round() as i32;
        stage.view(zoom, (x, y), step, border, slide)
    }

    /// What is displayed at this point.
    pub fn at(&self, p: Point) -> Option<Choice> {
        let stage = self.stages.iter().find(|stage| stage.area.contains(p))?;
        let places: Places = self.far_view(stage).into_iter().collect();
        let is_there = |part: Part| places.get(&part).is_some_and(|rect| rect.contains(p));
        let window = stage.workspaces.iter().find_map(|scene| {
            let mut windows = scene.windows.iter().rev();
            let window = windows.find(|w| is_there(Part::Window(w.id)))?;
            Some(Choice { workspace: scene.number, window: Some(window.id) })
        });
        let card = || {
            let mut scenes = stage.workspaces.iter();
            let scene = scenes.find(|scene| is_there(Part::Workspace(scene.number)))?;
            Some(Choice { workspace: scene.number, window: None })
        };
        window.or_else(card)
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

    /// To the closest window in a direction: first in the same workspace, then in the same
    /// monitor, then anywhere.
    pub fn step(&mut self, dir: Direction) {
        let targets = self.targets();
        let Some(from) = targets.iter().find(|t| t.choice == self.choice).copied() else {
            // The mouse is over a workspace, between its windows.
            self.choose_workspace(self.choice.workspace);
            return;
        };
        let search = |diagonal: bool, wanted: &dyn Fn(&Shown) -> bool| {
            let others = targets.iter().filter(|t| t.choice != from.choice && wanted(t));
            let candidate =
                |t: &Shown| Candidate { item: t.choice, rect: t.rect, recency: t.recency };
            neighbor(from.rect, others.map(candidate), dir, diagonal)
        };
        let next = search(false, &|t| t.choice.workspace == from.choice.workspace)
            .or_else(|| {
                // Not further, even if nothing there is exactly in this direction.
                let scene = self.beside(dir == Direction::Down).filter(|_| !dir.is_horizontal())?;
                search(true, &|t| t.choice.workspace == scene.number)
            })
            .or_else(|| search(true, &|t| t.stage != from.stage));
        self.choose(next.unwrap_or(from.choice));
    }

    /// To the workspace above or below, on the same monitor.
    pub fn step_workspace(&mut self, down: bool) {
        if let Some(choice) = self.beside(down).map(enter) {
            self.choose(choice);
        }
    }

    /// The workspace above or below, on the same monitor.
    fn beside(&self, down: bool) -> Option<&Scene> {
        let is_chosen = |scene: &Scene| scene.number == self.choice.workspace;
        let stage = self.stages.iter().find(|stage| stage.workspaces.iter().any(is_chosen))?;
        let index = stage.workspaces.iter().position(is_chosen)?;
        let next = if down { index + 1 } else { index.checked_sub(1)? };
        stage.workspaces.get(next)
    }

    /// Everything that can be chosen: windows, and workspaces without any.
    fn targets(&self) -> Vec<Shown> {
        let places = self.far();
        let place = |part: Part| places.get(&part).copied().unwrap_or_default();
        let mut targets = Vec::new();
        for (index, stage) in self.stages.iter().enumerate() {
            for scene in &stage.workspaces {
                let shown = |window, rect, recency| Shown {
                    stage: index,
                    choice: Choice { workspace: scene.number, window },
                    rect,
                    recency,
                };
                if scene.windows.is_empty() {
                    targets.push(shown(None, place(Part::Workspace(scene.number)), 0));
                }
                let windows = scene.windows.iter();
                targets.extend(
                    windows.map(|w| shown(Some(w.id), place(Part::Window(w.id)), w.recency)),
                );
            }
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
    /// How far to go, and the distance between two workspaces from there.
    fn zoom(&self) -> (f64, f64) {
        let gap = (GAP + TITLE) * self.scale;
        let count = self.workspaces.len().max(1) as f64;
        let (first, last) = self.room();
        let zoom = (last - first - gap * (count - 1.0)) / (count * f64::from(self.area.h.max(1)));
        (zoom.clamp(MIN_ZOOM, MAX_ZOOM), gap)
    }

    /// From where to where there can be workspaces.
    fn room(&self) -> (f64, f64) {
        let (top, bottom) = ((TITLE + GAP) * self.scale, MARGIN * self.scale);
        (f64::from(self.area.y) + top, f64::from(self.area.bottom()) - bottom)
    }

    /// `corner` is where the first workspace goes, and `border` is taken off each side of
    /// the windows.
    fn view(
        &self,
        zoom: f64,
        corner: (f64, f64),
        step: f64,
        border: i32,
        slide: impl Fn(&Scene) -> f64,
    ) -> Vec<(Part, Rect)> {
        let mut places = Vec::new();
        for (index, scene) in self.workspaces.iter().enumerate() {
            let (x, y) = (corner.0, corner.1 + step * index as f64);
            places.push((Part::Workspace(scene.number), place(self.area, self.area, zoom, (x, y))));
            let x = x + slide(scene);
            places.extend(scene.windows.iter().map(|w| {
                let rect = place(w.rect, self.area, zoom, (x, y));
                let least = rect.w.min(rect.h) / 4;
                (Part::Window(w.id), rect.inset(border.min(least)))
            }));
        }
        places
    }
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
    fn everything_fits_when_there_are_few_workspaces() {
        let far = sample().far();
        let cards = [1, 2, 4].map(|n| card(&far, n));
        assert!(cards.iter().all(|card| AREA.contains_rect(card)), "{cards:?}");
        // With a title above each one.
        assert!(cards[0].y >= AREA.y + TITLE as i32);
        assert_eq!(cards[1].y - cards[0].bottom(), (GAP + TITLE) as i32);
        // In the middle, with the shape of the monitor.
        assert_eq!(cards[0].center().x, AREA.center().x);
        let shape = |r: Rect| f64::from(r.w) / f64::from(r.h);
        assert!((shape(cards[0]) - shape(AREA)).abs() < 0.01);
        // Windows are inside their workspace, or on its sides for the long one.
        assert!([1, 2].iter().all(|id| cards[0].contains_rect(&window(&far, *id))));
        assert!(window(&far, 10).right() < cards[1].x);
        assert!(window(&far, 14).x > cards[1].right());
        // There is room for their borders.
        assert!(window(&far, 2).x - window(&far, 1).right() >= 2 * BORDER as i32);
    }

    #[test]
    fn near_is_the_real_place() {
        let mut overview = sample();
        let near = overview.near(false);
        assert_eq!(card(&near, 1), AREA);
        assert_eq!(window(&near, 2), overview.stages()[0].workspaces[0].windows[1].rect);
        assert!(!card(&near, 2).intersects(&AREA));
        // After choosing another workspace, that one has the place.
        overview.choose_workspace(2);
        assert_eq!(card(&overview.near(true), 2), AREA);
        assert_eq!(card(&overview.near(false), 1), AREA);
    }

    #[test]
    fn arrows_go_everywhere() {
        use Direction::*;
        let mut overview = sample();
        for (dir, expected) in [
            (Left, chosen(1, 1)),
            (Right, chosen(1, 2)),
            (Right, chosen(1, 2)),
            (Down, chosen(2, 12)),
            (Right, chosen(2, 13)),
            (Right, chosen(2, 14)),
            (Right, chosen(2, 14)),
            (Down, empty(4)),
            (Down, empty(4)),
            (Up, chosen(2, 12)),
            (Left, chosen(2, 11)),
        ] {
            overview.step(dir);
            assert_eq!(overview.choice(), expected, "{dir:?}");
            // Always in sight.
            let rect = place_of(&overview, expected);
            assert!(AREA.contains_rect(&rect), "{expected:?} {rect:?}");
        }
        overview.step_workspace(false);
        assert_eq!(overview.choice(), chosen(1, 2));
        overview.step_workspace(false);
        overview.step_workspace(true);
        assert_eq!(overview.choice(), chosen(2, 14));
        assert!(!overview.choose_workspace(3));
        assert_eq!(chosen(2, 14).action(), Action::FocusWindow(WindowId(14)));
        overview.choose_workspace(4);
        assert_eq!(overview.choice().action(), Action::FocusWorkspace(4));
    }

    #[test]
    fn no_workspace_is_skipped() {
        // The second one has nothing under the window on the right.
        let stage = Stage {
            area: AREA,
            scale: 1.0,
            workspaces: vec![
                scene(1, true, vec![actor(1, 10, 940), actor(2, 970, 940)]),
                scene(2, false, vec![actor(3, 10, 940)]),
                scene(3, false, Vec::new()),
            ],
        };
        let mut overview = Overview::new(vec![stage], chosen(1, 2));
        for expected in [chosen(2, 3), empty(3), empty(3)] {
            overview.step(Direction::Down);
            assert_eq!(overview.choice(), expected);
        }
        overview.step(Direction::Up);
        assert_eq!(overview.choice(), chosen(2, 3));
    }

    fn place_of(overview: &Overview, choice: Choice) -> Rect {
        let part = choice.window.map_or(Part::Workspace(choice.workspace), Part::Window);
        overview.far()[&part]
    }

    #[test]
    fn the_mouse_finds_windows_then_workspaces() {
        let mut overview = sample();
        let far = overview.far();
        assert_eq!(overview.at(window(&far, 2).center()), Some(chosen(1, 2)));
        assert_eq!(overview.at(card(&far, 4).center()), Some(empty(4)));
        assert_eq!(overview.at(Point { x: AREA.x + 1, y: AREA.y + 1 }), None);
        assert_eq!(overview.at(Point { x: -5, y: 0 }), None);
        // Nothing moves under it.
        overview.point(chosen(2, 14));
        assert_eq!(overview.far(), far);
        // Between two windows, the keyboard starts from the last one that was used.
        let corner = Point { x: card(&far, 1).x, y: card(&far, 1).y };
        assert_eq!(overview.at(corner), Some(empty(1)));
        overview.point(empty(1));
        overview.step(Direction::Left);
        assert_eq!(overview.choice(), chosen(1, 2));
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
        // At the same height.
        overview.step(Direction::Left);
        assert_eq!(overview.choice().workspace, 2);
        let center = card(&overview.far(), 3).center();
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
        // Half-way, windows are still where they must be in their workspace.
        let half = motion.places(ms(50));
        let area = card(&half, 1);
        assert!(area.w < AREA.w && area.w > card(&overview.far(), 1).w);
        assert!(area.contains_rect(&window(&half, 1)));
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
            counts in prop::collection::vec(0usize..7, 1..12),
            width in 300i32..2500,
            height in 300i32..1500,
            scale in prop::sample::select(vec![1.0, 1.25, 1.5, 2.0]),
            steps in prop::collection::vec(0usize..6, 0..30),
        ) {
            let area = Rect::new(-100, 50, width, height);
            let mut id = 0;
            let workspaces = counts.iter().enumerate().map(|(n, count)| {
                let windows = (0..*count).map(|i| {
                    id += 1;
                    let x = area.x + (i as i32 - 1) * width / 2;
                    let rect = Rect::new(x, area.y, width / 2, height);
                    Actor { id: WindowId(id), rect, recency: id as u64 }
                });
                Scene { number: n as u8 + 1, active: n == 0, windows: windows.collect() }
            });
            let stage = Stage { area, scale, workspaces: workspaces.collect() };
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
                let found = overview.at(rect.center());
                prop_assert!(found.is_some() || !area.contains(rect.center()));
            }
            // Workspaces never overlap.
            let far = overview.far();
            for n in 1..counts.len() as u8 {
                prop_assert!(card(&far, n).bottom() < card(&far, n + 1).y);
            }
        }
    }
}
