//! The overview: every workspace at once, with live pictures of the windows.
//!
//! Each monitor has its own window, over everything but its bar. The system draws the
//! pictures, so what remains to draw is what goes around them.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::{one_line, Command};
use reka_core::image::Image;
use reka_core::keys::Mods;
use reka_core::overview::{
    Actor, Choice, Motion, Overview as Plan, Part, Places, Scene, Stage, TITLE,
};
use reka_core::{Action, Config, Direction, Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::catalog::{Catalog, Message};
use super::launcher::icon_side;
use super::panel::{Kind, Panel};
use super::thumbnail::Thumbnail;
use super::{key, Input, Live, Reaction, View};
use crate::window;

/// The window manager moves the real windows below, at the same time: until it is done.
const HOLD: Duration = Duration::from_millis(80);
/// Of the borders, from far away and at least, in logical pixels.
const RING: f64 = 3.0;
/// Of the icons, next to the titles.
const ICON: f32 = 18.0;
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

struct Screen {
    panel: Panel,
    area: Rect,
    scale: f64,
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
        config: &Arc<Config>,
    ) -> Result<Self> {
        let now = Instant::now();
        let has_choice = |stage: &Stage| has_workspace(stage, choice.workspace);
        let main = stages.iter().position(has_choice).unwrap_or(0);
        let screen = |stage: &Stage| {
            let panel = Panel::new(Kind::Opaque)?;
            let (area, scale) = (stage.area, stage.scale);
            Ok(Screen { panel, area, scale, pictures: Vec::new(), drawn: None })
        };
        let screens = stages.iter().map(screen).collect::<Result<Vec<Screen>>>()?;
        let scale = stages.iter().map(|stage| stage.scale).fold(1.0, f64::max);
        let _ = messages.send(Message::Open(icon_side(scale)));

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
        let windows = self.plan.stages().iter().flat_map(|stage| &stage.workspaces);
        for id in windows.flat_map(|scene| &scene.windows).map(|w| w.id) {
            // The program does not change.
            let exe = known.get(&id).map(|name| name.exe.clone());
            let exe = exe.unwrap_or_else(|| window::program(id));
            self.names.insert(id, Name { title: window::title(id), exe });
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
        let far = self.plan.far();
        for (index, stage) in self.plan.stages().iter().enumerate() {
            let Some(screen) = self.screens.get_mut(index) else { continue };
            screen.choose_pictures(stage, held);
            let painter = Painter {
                config: &self.config,
                catalog: &self.catalog,
                names: &self.names,
                stage,
                places: &places,
                pictures: &screen.pictures,
                choice: self.plan.choice(),
                target,
                distance: distance(stage, &places, &far),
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
            screen.place_pictures(&places, held);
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
fn distance(stage: &Stage, places: &Places, far: &Places) -> f64 {
    let Some(scene) = stage.workspaces.first() else { return 1.0 };
    let width = |places: &Places| places.get(&Part::Workspace(scene.number)).map(|r| r.w);
    let (Some(now), Some(end)) = (width(places), width(far)) else { return 1.0 };
    let whole = f64::from((stage.area.w - end).max(1));
    (f64::from(stage.area.w - now) / whole).clamp(0.0, 1.0)
}

impl Screen {
    /// Pictures have the depth of their creation: when something changes, those that are in
    /// front of it are created again.
    fn choose_pictures(&mut self, stage: &Stage, held: Option<WindowId>) {
        let cards = stage.workspaces.iter().map(|scene| Part::Workspace(scene.number));
        let windows = stage.workspaces.iter().flat_map(|scene| &scene.windows);
        let windows = windows.map(|w| w.id).filter(|id| Some(*id) != held);
        // It can come from another monitor.
        let parts: Vec<Part> =
            cards.chain(windows.map(Part::Window)).chain(held.map(Part::Window)).collect();
        let known = self.pictures.iter().map(|picture| picture.part);
        let same = parts.iter().zip(known).take_while(|(a, b)| **a == *b).count();
        self.pictures.truncate(same);
        for part in &parts[same..] {
            let thumbnail = match part {
                Part::Workspace(_) => Thumbnail::of_desktop(self.panel.hwnd, self.area),
                Part::Window(id) => Thumbnail::of_window(self.panel.hwnd, *id),
            };
            if let Err(e) = &thumbnail {
                log::debug!("no picture of {part:?}: {e}");
            }
            self.pictures.push(Picture { part: *part, thumbnail: thumbnail.ok() });
        }
    }

    fn place_pictures(&mut self, places: &Places, held: Option<WindowId>) {
        for picture in &mut self.pictures {
            let (Some(rect), Some(thumbnail)) =
                (places.get(&picture.part), picture.thumbnail.as_mut())
            else {
                continue;
            };
            let is_held = held.is_some_and(|id| picture.part == Part::Window(id));
            let opacity = if is_held { HELD_OPACITY } else { u8::MAX };
            let rect = Rect { x: rect.x - self.area.x, y: rect.y - self.area.y, ..*rect };
            if let Err(e) = thumbnail.show(rect, opacity) {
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
    stage: &'a Stage,
    places: &'a Places,
    pictures: &'a [Picture],
    choice: Choice,
    target: Option<u8>,
    /// See [`distance`].
    distance: f64,
}

impl Painter<'_> {
    fn look(&self) -> Look {
        let windows = || self.stage.workspaces.iter().flat_map(|scene| &scene.windows);
        let names: Vec<_> = windows().map(|w| self.names.get(&w.id).cloned()).collect();
        let icons = windows().map(|w| self.icon(w.id).map(|icon| icon.id()));
        Look {
            places: self
                .pictures
                .iter()
                .filter_map(|p| self.places.get(&p.part).copied())
                .collect(),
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

    fn font(&self, size: f32, weight: Weight) -> Font<'_> {
        let bar = &self.config.bar;
        Font { family: &bar.font, size: bar.font_size * size, weight }
    }

    fn paint(&self, canvas: &Canvas) -> Result<()> {
        for scene in &self.stage.workspaces {
            let Some(card) = self.places.get(&Part::Workspace(scene.number)) else { continue };
            self.paint_card(canvas, scene, self.area(*card));
        }
        for scene in &self.stage.workspaces {
            for actor in &scene.windows {
                if let Some(rect) = self.places.get(&Part::Window(actor.id)) {
                    self.paint_window(canvas, actor, self.area(*rect))?;
                }
            }
        }
        Ok(())
    }

    fn paint_card(&self, canvas: &Canvas, scene: &Scene, card: Area) {
        let theme = &self.config.theme;
        let far = self.distance as f32;
        canvas.fill(card, 0.0, theme.surface);
        let is_chosen = scene.number == self.choice.workspace;
        let is_target = self
            .target
            .map_or(is_chosen && self.choice.window.is_none(), |target| target == scene.number);
        let (width, tint) = if is_target { (3.0, theme.accent) } else { (1.0, theme.overlay) };
        let width = width * far;
        if width > 0.0 {
            canvas.outline(card.inset(-width), 0.0, width, tint);
        }

        // The number, then what the workspace is about.
        let alpha = (far * 255.0) as u8;
        let line = Area::new(card.x, card.y - TITLE as f32, card.w, TITLE as f32 - 4.0);
        let side = 22.0;
        let name = one_line(&self.config.workspace_name(scene.number));
        let name = canvas.text(&name, self.font(1.0, Weight::Bold));
        let wide = name.as_ref().map_or(0.0, |name| name.width + 14.0);
        // Names can be long, and there is more to say.
        let badge_width = wide.min(line.w / 3.0).max(side);
        let badge = Area::new(line.x, line.y + (line.h - side) / 2.0, badge_width, side);
        let (back, front) =
            if is_chosen { (theme.accent, theme.base) } else { (theme.overlay, theme.text) };
        canvas.fill(badge, 6.0, back.alpha(alpha));
        if let Some(name) = name {
            canvas.write(&name, badge, Align::Center, front.alpha(alpha));
        }

        let mut rest = Area { x: badge.right() + 10.0, w: line.w - badge.w - 10.0, ..line };
        let count = match scene.windows.len() {
            0 | 1 => String::new(),
            count => format!("{count} fenêtres"),
        };
        if let Some(count) = canvas.text(&count, self.font(0.92, Weight::Normal)) {
            canvas.write(&count, rest, Align::Right, theme.muted.alpha(alpha));
            rest.w -= count.width + 12.0;
        }
        let chosen = self.choice.window.filter(|_| is_chosen);
        let shown = chosen.or_else(|| scene.windows.iter().max_by_key(|w| w.recency).map(|w| w.id));
        let name = shown.and_then(|id| self.names.get(&id));
        if let Some(icon) = shown.and_then(|id| self.icon(id)).filter(|_| alpha > 100) {
            canvas.image(&icon, Area::new(rest.x, rest.y + (rest.h - ICON) / 2.0, ICON, ICON), 0.0);
            rest = Area { x: rest.x + ICON + 8.0, w: rest.w - ICON - 8.0, ..rest };
        }
        let title = name.map_or("Workspace vide", |name| name.title.as_str());
        if let Some(title) = canvas.text(title, self.font(1.0, Weight::Normal)) {
            let tint = if is_chosen { theme.text } else { theme.muted };
            canvas.write(&title, rest, Align::Left, tint.alpha(alpha));
        }
    }

    fn paint_window(&self, canvas: &Canvas, actor: &Actor, area: Area) -> Result<()> {
        let theme = &self.config.theme;
        let border = &self.config.border;
        let is_chosen = self.choice.window == Some(actor.id);
        let zoom = f64::from(area.w) * self.stage.scale / f64::from(actor.rect.w.max(1));
        let real = f64::from(border.drawn_width()) * if border.enabled { zoom } else { 0.0 };
        let least = if is_chosen { RING } else { 1.0 };
        let width = real.max(least * self.distance) as f32;
        let corner = border.radius.unwrap_or_else(window::corner_radius);
        let radius = (f64::from(corner) * zoom) as f32;
        let paint = if is_chosen { border.colors.active } else { border.colors.inactive };
        if width > 0.1 {
            let around = if radius > 0.0 { radius + width } else { 0.0 };
            canvas.outline_gradient(area.inset(-width), around, width, paint, border.angle)?;
        }

        let is_live = |p: &Picture| p.part == Part::Window(actor.id) && p.thumbnail.is_some();
        if self.pictures.iter().any(is_live) {
            return Ok(());
        }
        canvas.fill(area, radius, theme.surface);
        let Some(name) = self.names.get(&actor.id) else { return Ok(()) };
        let side = 40f32.min(area.w * 0.5).min(area.h * 0.5);
        let square = Area::new(area.x + (area.w - side) / 2.0, area.y + area.h * 0.3, side, side);
        match self.icon(actor.id) {
            Some(icon) => canvas.image(&icon, square, 0.0),
            None => canvas.fill(square, side / 5.0, theme.overlay),
        }
        if let Some(title) = canvas.text(&name.title, self.font(0.92, Weight::Normal)) {
            let line = Area::new(area.x + 8.0, square.bottom() + 6.0, area.w - 16.0, 22.0);
            if line.bottom() <= area.bottom() {
                canvas.write(&title, line, Align::Center, theme.muted);
            }
        }
        Ok(())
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
        for screen in &mut self.screens {
            screen.panel.set_cloaked(true);
            screen.panel.set_visible(true);
            screen.panel.present();
            screen.place_pictures(&places, None);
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

    fn is_clickable(&self, at: Point) -> bool {
        self.plan.at(at).is_some()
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
                "windows": scene.windows.iter().map(window).collect::<Vec<_>>(),
            })
        };
        json!({
            "panel": "overview",
            "moving": self.is_animated(),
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
