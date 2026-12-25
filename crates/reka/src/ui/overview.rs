//! Mission Control: live pictures of all the windows of a workspace, side by side over the
//! wallpaper, and every workspace in small above them.
//!
//! Each monitor has its own window, over everything but its bar and the Dock. The system draws
//! the pictures, so what remains to draw is what goes around them.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::{one_line, Command};
use reka_core::frame::HEIGHT;
use reka_core::image::Image;
use reka_core::keys::Mods;
use reka_core::overview::{
    Actor, Choice, Motion, Overview as Plan, Part, Places, Scene, Stage, CARD_TITLE, TITLE,
};
use reka_core::symbols::Symbol;
use reka_core::{Action, Config, Direction, Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::canvas::{Align, Area, Canvas, Weight};
use super::catalog::{Catalog, Message};
use super::kit::{Kit, BLACK, WHITE};
use super::panel::{Kind, Panel};
use super::thumbnail::Thumbnail;
use super::titlebar::{self, Tints, Title};
use super::{borders, key, Input, Live, Reaction, View};
use crate::window::{self, Caption};

/// The window manager moves the real windows below, at the same time: until it is done.
const HOLD: Duration = Duration::from_millis(80);
/// Of the line around what is chosen, in logical pixels.
const RING: f32 = 3.5;
/// Of the icons, next to the titles.
const ICON: f32 = 20.0;
/// Of the corners of the workspaces in small.
const CARD_RADIUS: f32 = 7.0;
/// The mouse must move this much to take a window, in logical pixels.
const DRAG: f64 = 6.0;
/// Of a window that the mouse holds: what is behind matters too.
const HELD_SIZE: f64 = 0.7;
const HELD_OPACITY: u8 = 215;

pub struct Overview {
    config: Arc<Config>,
    catalog: Arc<Catalog>,
    messages: Sender<Message>,
    plan: Plan,
    motion: Motion,
    /// One for each stage, in the same order.
    screens: Vec<Screen>,
    /// The one that has the keyboard.
    main: usize,
    leaving: bool,
    pressed: Option<Press>,
    /// Turns of the wheel that did not make a whole step yet.
    turns: i32,
    names: HashMap<WindowId, Name>,
    pace: Pace,
}

/// What the wallpaper looks like in a part of the screen.
pub type Wallpapers<'a> = &'a dyn Fn(Rect) -> Option<Arc<Image>>;

struct Screen {
    panel: Panel,
    area: Rect,
    scale: f64,
    wallpaper: Option<Arc<Image>>,
    /// The last ones are in front.
    pictures: Vec<Picture>,
    drawn: Option<Look>,
}

struct Picture {
    part: Part,
    /// `None` if the system cannot do it: then we draw something else.
    thumbnail: Option<Thumbnail>,
}

/// A button of the mouse is held.
struct Press {
    /// Where it was pressed.
    from: Point,
    /// Where it is now.
    at: Point,
    window: Option<WindowId>,
    dragging: bool,
}

#[derive(Clone, Default, PartialEq)]
struct Name {
    title: String,
    /// Path of the program, which is also the name of its icon.
    exe: String,
    bar: Bar,
}

/// The title bar that a window has in front of the others: its height in the real window, and
/// what it hides of the application, in pixels.
#[derive(Clone, Copy, Default, PartialEq)]
struct Bar {
    height: i32,
    hidden: i32,
}

impl Bar {
    fn of(id: WindowId, scale: f64, config: &Config) -> Self {
        if !config.windows.title_bars {
            return Self::default();
        }
        match window::caption(id, scale) {
            Caption::Standard(height) => Self { height, hidden: height },
            Caption::Own => Self { height: (f64::from(HEIGHT) * scale).round() as i32, hidden: 0 },
            Caption::None => Self::default(),
        }
    }

    /// The part of a window for the application, once it is somewhere in small. `real` is the
    /// height of the whole window.
    fn rest(&self, shown: Rect, real: i32) -> Rect {
        let top = (f64::from(shown.h) * f64::from(self.height) / f64::from(real.max(1))).round();
        let top = (top as i32).clamp(0, shown.h - 1);
        Rect { y: shown.y + top, h: shown.h - top, ..shown }
    }
}

/// Everything that the drawing of a screen depends on.
#[derive(PartialEq)]
struct Look {
    places: Vec<Rect>,
    choice: Choice,
    /// The workspace below the window that the mouse holds.
    target: Option<u8>,
    names: Vec<Option<Name>>,
    icons: Vec<Option<u64>>,
}

/// How well the last motion went, for the log.
#[derive(Default)]
struct Pace {
    start: Option<Instant>,
    frames: u32,
    longest: Duration,
}

impl Overview {
    pub fn open(
        canvas: &Canvas,
        stages: Vec<Stage>,
        choice: Choice,
        catalog: &Arc<Catalog>,
        messages: &Sender<Message>,
        wallpaper: Wallpapers,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let has_choice = |stage: &Stage| has_workspace(stage, choice.workspace);
        let main = stages.iter().position(has_choice).unwrap_or(0);
        let screen = |stage: &Stage| {
            let panel = Panel::new(Kind::Opaque)?;
            let (area, scale, wallpaper) = (stage.area, stage.scale, wallpaper(stage.area));
            Ok(Screen { panel, area, scale, wallpaper, pictures: Vec::new(), drawn: None })
        };
        let screens = stages.iter().map(screen).collect::<Result<Vec<Screen>>>()?;
        let scale = stages.iter().map(|stage| stage.scale).fold(1.0, f64::max);
        let _ = messages.send(Message::Open(super::catalog::side(scale)));

        // Preparing all this may have taken some time.
        let now = Instant::now();
        let plan = Plan::new(stages, choice);
        let animations = &config.animations;
        let mut motion =
            Motion::new(plan.near(false), animations.duration(), animations.curve, now);
        motion.go(plan.far(), now);
        let mut overview = Self {
            config: config.clone(),
            catalog: catalog.clone(),
            messages: messages.clone(),
            plan,
            motion,
            screens,
            main,
            leaving: false,
            pressed: None,
            turns: 0,
            names: HashMap::new(),
            pace: Pace::default(),
        };
        overview.learn_names();
        overview.draw(canvas, now)?;
        Ok(overview)
    }

    fn learn_names(&mut self) {
        let known = std::mem::take(&mut self.names);
        for stage in self.plan.stages() {
            for id in stage.workspaces.iter().flat_map(|scene| &scene.windows).map(|w| w.id) {
                // The program does not change.
                let exe = known.get(&id).map(|name| name.exe.clone());
                let exe = exe.unwrap_or_else(|| window::program(id));
                let bar = Bar::of(id, stage.scale, &self.config);
                self.names.insert(id, Name { title: window::title(id), exe, bar });
            }
        }
        let is_new = |id: &WindowId| !known.contains_key(id);
        if self.names.keys().any(is_new) {
            let programs = self.names.values().map(|name| name.exe.clone()).collect();
            let _ = self.messages.send(Message::Want(programs));
        }
    }

    /// Goes to where everything must be now.
    fn aim(&mut self, now: Instant) {
        let to = if self.leaving { self.plan.near(true) } else { self.plan.far() };
        self.motion.go(to, now);
    }

    // ----- Input -----

    /// Closes the overview and goes there.
    fn enter(&mut self, choice: Choice) -> Reaction {
        self.plan.point(choice);
        Reaction { close: true, run: Some(Command::Run(choice.action())) }
    }

    /// Closes the overview without going anywhere else.
    fn cancel(&mut self) -> Reaction {
        // Each monitor goes back to what it shows.
        let mut scenes = self.plan.stages().iter().flat_map(|stage| &stage.workspaces);
        let here = self.plan.stages().get(self.main);
        let active = here.and_then(|stage| stage.workspaces.iter().find(|scene| scene.active));
        if let Some(scene) = active.or_else(|| scenes.find(|scene| scene.active)) {
            let choice = Choice { workspace: scene.number, window: None };
            self.plan.point(choice);
        }
        Reaction::CLOSE
    }

    fn go_to_workspace(&mut self, number: u8) -> Reaction {
        // It may not exist yet.
        self.enter(Choice { workspace: number, window: None })
    }

    fn press_key(&mut self, vk: u8, mods: Mods) -> Reaction {
        let digit = |first: VIRTUAL_KEY| vk.wrapping_sub(first.0 as u8);
        match key(vk) {
            VK_ESCAPE => return self.cancel(),
            VK_RETURN | VK_SPACE => return self.enter(self.plan.choice()),
            VK_LEFT | VK_H => self.plan.step(Direction::Left),
            VK_RIGHT | VK_L => self.plan.step(Direction::Right),
            VK_UP | VK_K => self.plan.step(Direction::Up),
            VK_DOWN | VK_J => self.plan.step(Direction::Down),
            VK_TAB => self.plan.step_workspace(!mods.shift),
            VK_NEXT => self.plan.step_workspace(true),
            VK_PRIOR => self.plan.step_workspace(false),
            VK_DELETE => return close(self.plan.choice().window),
            _ if (1..=9).contains(&digit(VK_0)) => return self.go_to_workspace(digit(VK_0)),
            _ if (1..=9).contains(&digit(VK_NUMPAD0)) => {
                return self.go_to_workspace(digit(VK_NUMPAD0));
            }
            _ => {}
        }
        Reaction::default()
    }

    fn turn_wheel(&mut self, delta: i32) {
        const NOTCH: i32 = 120;
        self.turns -= delta;
        for _ in 0..(self.turns / NOTCH).abs() {
            self.plan.step_workspace(self.turns > 0);
        }
        self.turns %= NOTCH;
    }

    fn drag(&mut self, at: Point) {
        let Some(press) = &mut self.pressed else { return };
        press.at = at;
        let (x, y) = (f64::from(at.x - press.from.x), f64::from(at.y - press.from.y));
        let scale = self.screens.iter().find(|s| s.area.contains(at)).map_or(1.0, |s| s.scale);
        press.dragging |= press.window.is_some() && x.hypot(y) > DRAG * scale;
    }

    /// Where the window that the mouse holds would go.
    fn target(&self) -> Option<(WindowId, u8)> {
        let press = self.pressed.as_ref().filter(|press| press.dragging)?;
        Some((press.window?, self.plan.at(press.at)?.workspace))
    }

    fn release(&mut self, at: Point) -> Reaction {
        self.drag(at);
        let target = self.target();
        match self.pressed.take() {
            Some(press) if press.dragging => {
                let run = target.map(|(id, n)| Command::SendWindow(id, n));
                Reaction { close: false, run }
            }
            // The other part of the click was somewhere else.
            None => Reaction::default(),
            Some(_) => match self.plan.at(at) {
                Some(choice) => self.enter(choice),
                None => self.cancel(),
            },
        }
    }

    // ----- Drawing -----

    /// Everything as it is now, including the window that the mouse holds.
    fn places(&self, now: Instant) -> Places {
        let mut places = self.motion.places(now);
        let Some(press) = self.pressed.as_ref().filter(|press| press.dragging) else {
            return places;
        };
        if let Some(rect) = press.window.and_then(|id| places.get_mut(&Part::Window(id))) {
            // Around the mouse, which holds the same point of it.
            let along = |start: i32, from: i32, at: i32| {
                at - (f64::from(from - start) * HELD_SIZE).round() as i32
            };
            let size = |length: i32| (f64::from(length) * HELD_SIZE).round() as i32;
            *rect = Rect::new(
                along(rect.x, press.from.x, press.at.x),
                along(rect.y, press.from.y, press.at.y),
                size(rect.w),
                size(rect.h),
            );
        }
        places
    }

    fn draw(&mut self, canvas: &Canvas, now: Instant) -> Result<()> {
        let places = self.places(now);
        let held = self.pressed.as_ref().filter(|press| press.dragging);
        let held = held.and_then(|press| press.window);
        let target = self.target().map(|(_, n)| n);
        for (index, stage) in self.plan.stages().iter().enumerate() {
            let Some(screen) = self.screens.get_mut(index) else { continue };
            screen.choose_pictures(stage, held);
            let painter = Painter {
                config: &self.config,
                catalog: &self.catalog,
                names: &self.names,
                index,
                stage,
                shown: self.plan.shown(stage),
                places: &places,
                pictures: &screen.pictures,
                wallpaper: screen.wallpaper.clone(),
                choice: self.plan.choice(),
                target,
                held,
                distance: distance(index, stage, &places),
            };
            let look = Some(painter.look());
            if look != screen.drawn {
                let background = self.config.theme.base.into();
                let (area, scale) = (screen.area, screen.scale);
                screen
                    .panel
                    .paint(canvas, area, scale, background, |canvas| painter.paint(canvas))?;
                screen.drawn = look;
            }
            screen.place_pictures(stage, &self.names, &places, held);
        }
        Ok(())
    }
}

fn has_workspace(stage: &Stage, number: u8) -> bool {
    stage.workspaces.iter().any(|scene| scene.number == number)
}

fn close(window: Option<WindowId>) -> Reaction {
    Reaction { close: false, run: window.map(Command::CloseWindow) }
}

/// From 0, as without the overview, to 1.
fn distance(index: usize, stage: &Stage, places: &Places) -> f32 {
    let Some(strip) = places.get(&Part::Strip(index)) else { return 1.0 };
    let seen = strip.bottom() - stage.area.y;
    (seen as f32 / strip.h.max(1) as f32).clamp(0.0, 1.0)
}

impl Screen {
    /// Pictures have the depth of their creation: when something changes, those that are in
    /// front of it are created again.
    fn choose_pictures(&mut self, stage: &Stage, held: Option<WindowId>) {
        let all = || stage.workspaces.iter().flat_map(|scene| &scene.windows).map(|w| w.id);
        let windows = all().filter(|id| Some(*id) != held).map(Part::Window);
        // It can come from another monitor.
        let parts: Vec<Part> =
            all().map(Part::Mini).chain(windows).chain(held.map(Part::Window)).collect();
        let known = self.pictures.iter().map(|picture| picture.part);
        let same = parts.iter().zip(known).take_while(|(a, b)| **a == *b).count();
        self.pictures.truncate(same);
        for part in &parts[same..] {
            let thumbnail = match part {
                Part::Window(id) | Part::Mini(id) => Thumbnail::new(self.panel.hwnd, *id),
                _ => continue,
            };
            if let Err(e) = &thumbnail {
                log::debug!("no picture of {part:?}: {e}");
            }
            self.pictures.push(Picture { part: *part, thumbnail: thumbnail.ok() });
        }
    }

    fn place_pictures(
        &mut self,
        stage: &Stage,
        names: &HashMap<WindowId, Name>,
        places: &Places,
        held: Option<WindowId>,
    ) {
        let windows = || stage.workspaces.iter().flat_map(|scene| &scene.windows);
        for picture in &mut self.pictures {
            let Some(thumbnail) = picture.thumbnail.as_mut() else { continue };
            // What scrolls out of a workspace is not there in small.
            let Some(rect) = places.get(&picture.part) else {
                thumbnail.hide();
                continue;
            };
            let is_held = held.is_some_and(|id| picture.part == Part::Window(id));
            let opacity = if is_held { HELD_OPACITY } else { u8::MAX };
            // Below the title bar, which is drawn apart.
            let (Part::Window(id) | Part::Mini(id)) = picture.part else { continue };
            let bar = names.get(&id).map(|name| name.bar).unwrap_or_default();
            let real = windows().find(|w| w.id == id).map_or(rect.h, |w| w.rect.h);
            let rect = bar.rest(*rect, real).offset(-self.area.x, -self.area.y);
            if let Err(e) = thumbnail.show(rect, bar.hidden, opacity) {
                log::debug!("lost the picture of {:?}: {e}", picture.part);
                picture.thumbnail = None;
                self.drawn = None;
            }
        }
    }
}

/// Draws one screen.
struct Painter<'a> {
    config: &'a Config,
    catalog: &'a Catalog,
    names: &'a HashMap<WindowId, Name>,
    index: usize,
    stage: &'a Stage,
    /// The workspace whose windows are in large.
    shown: Option<u8>,
    places: &'a Places,
    pictures: &'a [Picture],
    wallpaper: Option<Arc<Image>>,
    choice: Choice,
    target: Option<u8>,
    held: Option<WindowId>,
    /// See [`distance`].
    distance: f32,
}

impl Painter<'_> {
    fn look(&self) -> Look {
        let windows = || self.stage.workspaces.iter().flat_map(|scene| &scene.windows);
        let names: Vec<_> = windows().map(|w| self.names.get(&w.id).cloned()).collect();
        let icons = windows().map(|w| self.icon(w.id).map(|icon| icon.id()));
        let cards = self.stage.workspaces.iter().map(|scene| Part::Workspace(scene.number));
        let parts = self.pictures.iter().map(|p| p.part).chain(cards);
        Look {
            places: parts.filter_map(|part| self.places.get(&part).copied()).collect(),
            choice: self.choice,
            target: self.target,
            icons: icons.collect(),
            names,
        }
    }

    fn icon(&self, id: WindowId) -> Option<Arc<Image>> {
        self.catalog.icon(&self.names.get(&id)?.exe)
    }

    /// In logical pixels from the corner of the screen.
    fn area(&self, rect: Rect) -> Area {
        let logical = |v: i32| (f64::from(v) / self.stage.scale) as f32;
        let corner = self.stage.area;
        let (x, y) = (logical(rect.x - corner.x), logical(rect.y - corner.y));
        Area::new(x, y, logical(rect.w), logical(rect.h))
    }

    fn place(&self, part: Part) -> Option<Area> {
        self.places.get(&part).map(|rect| self.area(*rect))
    }

    fn paint(&self, canvas: &Canvas) -> Result<()> {
        let kit = Kit::new(canvas, self.config);
        let whole = self.area(self.stage.area);
        let part = |alpha: f32| (alpha * self.distance * 255.0) as u8;
        if let Some(wallpaper) = &self.wallpaper {
            canvas.image(wallpaper, whole, 0.0);
        }
        canvas.fill(whole, 0.0, BLACK.alpha(part(0.12)));
        if let Some(strip) = self.place(Part::Strip(self.index)) {
            canvas.fill(strip, 0.0, self.config.theme.base.alpha(part(0.42)));
            let line = Area { y: strip.bottom() - 1.0, h: 1.0, ..strip };
            canvas.fill(line, 0.0, WHITE.alpha(part(0.1)));
        }
        for scene in &self.stage.workspaces {
            if let Some(card) = self.place(Part::Workspace(scene.number)) {
                self.paint_card(&kit, scene, card);
            }
        }
        if let Some(add) = self.place(Part::Add(self.index)) {
            let is_known = |n: u8| self.stage.workspaces.iter().any(|scene| scene.number == n);
            let is_chosen = self.choice.window.is_none() && !is_known(self.choice.workspace);
            canvas.pebble(add, 10.0, WHITE.alpha(part(if is_chosen { 0.34 } else { 0.18 })));
            canvas.symbol(Symbol::Plus, add.square(18.0), kit.ink(0.95 * self.distance));
        }
        for scene in &self.stage.workspaces {
            for actor in &scene.windows {
                let Some(area) = self.place(Part::Window(actor.id)) else { continue };
                if area.right() > 0.0 && area.x < whole.right() {
                    self.paint_window(&kit, actor, area);
                }
            }
        }
        Ok(())
    }

    fn paint_card(&self, kit: &Kit, scene: &Scene, card: Area) {
        let canvas = kit.canvas;
        canvas.soft_shadow(card.offset(0.0, 1.5), CARD_RADIUS, 4.0, 0.35);
        match &self.wallpaper {
            Some(wallpaper) => canvas.image(wallpaper, card, CARD_RADIUS),
            None => canvas.pebble(card, CARD_RADIUS, self.config.theme.surface),
        }
        for actor in &scene.windows {
            let Some(mini) = self.place(Part::Mini(actor.id)) else { continue };
            canvas.soft_shadow(mini, 2.0, 1.6, 0.4);
            if self.is_live(Part::Mini(actor.id)) {
                self.paint_bar(kit, actor, mini);
            } else {
                self.paint_picture(kit, actor.id, mini, 2.0);
            }
        }
        let is_shown = self.shown == Some(scene.number);
        let is_chosen = self.choice.workspace == scene.number && self.choice.window.is_none();
        let is_target = self.target == Some(scene.number) || is_chosen;
        if is_target {
            canvas.edge(card.inset(-3.0), CARD_RADIUS + 3.0, 3.0, kit.theme.accent);
        } else if is_shown {
            canvas.edge(card.inset(-3.0), CARD_RADIUS + 3.0, 2.0, WHITE.alpha(235));
        }
        let title = Area {
            x: card.x - 8.0,
            y: card.bottom() + 5.0,
            w: card.w + 16.0,
            h: CARD_TITLE as f32 - 6.0,
        };
        let weight = if is_shown { Weight::Bold } else { Weight::Medium };
        let ink = kit.ink(if is_shown || is_target { 1.0 } else { 0.75 });
        kit.write(&self.name_of(scene.number), (12.0, weight), title, Align::Center, ink);
    }

    fn name_of(&self, number: u8) -> String {
        let name = one_line(&self.config.workspace_name(number));
        if name == number.to_string() {
            format!("Bureau {number}")
        } else {
            name
        }
    }

    fn is_live(&self, part: Part) -> bool {
        self.pictures.iter().any(|p| p.part == part && p.thumbnail.is_some())
    }

    fn paint_window(&self, kit: &Kit, actor: &Actor, area: Area) {
        let canvas = kit.canvas;
        canvas.soft_shadow(area.offset(0.0, 7.0), 8.0, 13.0, 0.42);
        let is_held = self.held == Some(actor.id);
        let is_chosen = self.choice.window == Some(actor.id) && !is_held;
        if is_chosen && self.distance > 0.5 {
            canvas.pebble(area.inset(-RING), 6.0, kit.theme.accent);
        }
        if self.is_live(Part::Window(actor.id)) {
            self.paint_bar(kit, actor, area);
        } else {
            self.paint_picture(kit, actor.id, area, 6.0);
        }
        let Some(name) = self.names.get(&actor.id).filter(|_| is_chosen && self.distance >= 1.0)
        else {
            return;
        };
        // Its icon and its title, on a bubble that holds to its bottom.
        let Some(title) = kit.measure(&one_line(&name.title), 13.0, Weight::Medium) else { return };
        let icon = self.icon(actor.id);
        let room = icon.as_ref().map_or(0.0, |_| ICON + 7.0);
        let most = (area.w + 60.0).max(160.0);
        let w = (title.width + room + 24.0).min(most);
        let y = area.bottom() + RING + 3.0;
        let bubble = Area::new(area.x + (area.w - w) / 2.0, y, w, TITLE as f32 - 6.0);
        canvas.pebble(bubble, bubble.h / 2.0, kit.theme.surface.alpha(214));
        let mut inner = bubble.inset(4.0);
        inner = Area { x: bubble.x + 12.0, w: w - 24.0, ..inner };
        if let Some(icon) = icon {
            let square = Area::new(inner.x - 3.0, inner.y, ICON, inner.h).square(ICON);
            canvas.image(&icon, square, 0.0);
            inner = Area { x: inner.x + room, w: inner.w - room, ..inner };
        }
        canvas.write(&title, inner, Align::Left, kit.ink(1.0));
    }

    /// The title bar of a window, on the picture that the system draws without it.
    fn paint_bar(&self, kit: &Kit, actor: &Actor, area: Area) {
        let Some(name) = self.names.get(&actor.id).filter(|name| name.bar.height > 0) else {
            return;
        };
        let scale = self.stage.scale;
        let all = self.stage.workspaces.iter().flat_map(|scene| &scene.windows);
        let last = all.map(|window| window.recency).max();
        let zoom = area.w / (f64::from(actor.rect.w.max(1)) / scale) as f32;
        let title = Title {
            text: name.title.clone(),
            height: name.bar.height,
            radius: 0,
            scale,
            is_outside: false,
            is_active: Some(actor.recency) == last,
            can_minimize: true,
            can_zoom: true,
            can_resize: false,
            buttons: None,
        };
        let own = (name.bar.hidden == 0).then_some(actor.id);
        let tints = Tints { bar: own.and_then(borders::color_of), patch: None };
        kit.canvas.zoomed(zoom, area.x, area.y, || {
            let look = (tints, false, None);
            titlebar::draw(kit.canvas, actor.rect.w, &title, look, self.config);
        });
    }

    /// What replaces the picture of a window that the system does not give.
    fn paint_picture(&self, kit: &Kit, id: WindowId, area: Area, radius: f32) {
        let canvas = kit.canvas;
        canvas.pebble(area, radius, self.config.theme.surface);
        let side = (area.w.min(area.h) * 0.42).min(64.0);
        match self.icon(id) {
            Some(icon) => canvas.image(&icon, area.square(side), 0.0),
            None => canvas.pebble(area.square(side), side / 4.0, kit.ink(0.15)),
        }
    }
}

impl View for Overview {
    fn panel(&self) -> &Panel {
        &self.screens[self.main].panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.screens[self.main].panel
    }

    fn offset(&self, window: HWND) -> Option<Point> {
        let screen = self.screens.iter().find(|screen| screen.panel.hwnd == window)?;
        Some(Point { x: screen.area.x, y: screen.area.y })
    }

    fn show(&mut self) {
        let now = Instant::now();
        let places = self.motion.places(now);
        for (screen, stage) in self.screens.iter_mut().zip(self.plan.stages()) {
            screen.panel.set_cloaked(true);
            screen.panel.set_visible(true);
            screen.panel.present();
            screen.place_pictures(stage, &self.names, &places, None);
        }
        for screen in &self.screens {
            screen.panel.set_cloaked(false);
        }
    }

    fn fades(&self) -> bool {
        false
    }

    fn outlives_focus(&self) -> bool {
        true
    }

    fn leave(&mut self) -> Duration {
        self.leaving = true;
        self.pressed = None;
        self.aim(Instant::now());
        self.config.animations.duration() + HOLD
    }

    fn toggled(&mut self) -> Reaction {
        self.enter(self.plan.choice())
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        let now = Instant::now();
        if self.is_animated() {
            self.pace.start.get_or_insert(now);
        } else {
            self.learn_names();
        }
        self.draw(canvas, now)?;
        let is_over = !self.is_animated();
        self.pace.count(now, is_over);
        Ok(())
    }

    fn is_moving(&self) -> bool {
        // Titles change.
        true
    }

    fn is_animated(&self) -> bool {
        !self.motion.is_over(Instant::now()) || self.pressed.as_ref().is_some_and(|p| p.dragging)
    }

    fn choice(&self) -> Option<Choice> {
        Some(self.plan.choice())
    }

    fn update(&mut self, stages: Vec<Stage>) -> Reaction {
        let same = |(stage, screen): (&Stage, &Screen)| {
            (stage.area, stage.scale) == (screen.area, screen.scale)
        };
        let is_known = stages.len() == self.screens.len();
        if !is_known || !stages.iter().zip(&self.screens).all(same) {
            log::debug!("the monitors changed");
            return Reaction::CLOSE;
        }
        self.plan.update(stages);
        self.learn_names();
        self.aim(Instant::now());
        Reaction::default()
    }

    fn steer(&mut self, action: Action) -> Reaction {
        let reaction = match action {
            Action::FocusWorkspace(n) => return self.go_to_workspace(n),
            Action::Focus(dir) => {
                self.plan.step(dir);
                Reaction::default()
            }
            Action::FocusWorkspaceNext | Action::FocusWorkspacePrev => {
                self.plan.step_workspace(action == Action::FocusWorkspaceNext);
                Reaction::default()
            }
            other => Reaction { close: true, run: Some(Command::Run(other)) },
        };
        self.aim(Instant::now());
        reaction
    }

    fn handle(&mut self, input: Input) -> Reaction {
        if self.leaving {
            return Reaction::default();
        }
        let mut reaction = Reaction::default();
        match input {
            Input::Hover(at) => {
                // The button was released without us knowing.
                self.pressed = None;
                if let Some(choice) = self.plan.at(at) {
                    self.plan.point(choice);
                }
            }
            Input::Press(at) => {
                let window = self.plan.at(at).and_then(|choice| choice.window);
                self.pressed = Some(Press { from: at, at, window, dragging: false });
            }
            Input::Drag(at) => self.drag(at),
            Input::Click(at) => reaction = self.release(at),
            Input::MiddleClick(at) => return close(self.plan.at(at).and_then(|c| c.window)),
            Input::Wheel(delta, _) => self.turn_wheel(delta),
            Input::Key(vk, mods) => reaction = self.press_key(vk, mods),
            _ => {}
        }
        self.aim(Instant::now());
        reaction
    }

    fn describe(&self) -> Value {
        let far = self.plan.far();
        let choice = self.plan.choice();
        let is_live = |id: WindowId| {
            let mut pictures = self.screens.iter().flat_map(|screen| &screen.pictures);
            pictures.any(|p| p.part == Part::Window(id) && p.thumbnail.is_some())
        };
        let window = |w: &Actor| {
            json!({
                "id": w.id,
                "rect": far.get(&Part::Window(w.id)),
                "live": is_live(w.id),
                "chosen": choice.window == Some(w.id),
            })
        };
        let scenes = self.plan.stages().iter().flat_map(|stage| &stage.workspaces);
        let workspace = |scene: &Scene| {
            json!({
                "id": scene.number,
                "rect": far.get(&Part::Workspace(scene.number)),
                "chosen": choice.workspace == scene.number,
                "shown": self.plan.stages().iter().any(|s| self.plan.shown(s) == Some(scene.number)),
                "windows": scene.windows.iter().map(window).collect::<Vec<_>>(),
            })
        };
        json!({
            "panel": "overview",
            "moving": self.is_animated(),
            "add": self.plan.stages().iter().enumerate().map(|(n, _)| far.get(&Part::Add(n))).collect::<Vec<_>>(),
            "workspaces": scenes.map(workspace).collect::<Vec<_>>(),
        })
    }
}

impl Pace {
    fn count(&mut self, frame: Instant, is_over: bool) {
        let Some(start) = self.start else { return };
        self.frames += 1;
        self.longest = self.longest.max(frame.elapsed());
        if is_over {
            log::debug!(
                "{} frames in {:?}, at most {:?} for one",
                self.frames,
                start.elapsed(),
                self.longest
            );
            *self = Self::default();
        }
    }
}
