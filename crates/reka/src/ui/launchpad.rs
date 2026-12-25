//! The Launchpad: every application in large over the whole screen, on pages that slide.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::Command;
use reka_core::field::{Edit, Field};
use reka_core::image::Image;
use reka_core::keys::Mods;
use reka_core::launcher::{Entry, Launch, Target};
use reka_core::launchpad::{settle, Cell, Grid, NAME};
use reka_core::motion::Slide;
use reka_core::symbols::Symbol;
use reka_core::{Config, Direction, Point, Rect};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::canvas::{Align, Area, Canvas, Text, Weight};
use super::catalog::{Catalog, Message};
use super::kit::{Kit, BLACK, WHITE};
use super::launcher::{character_of, edit_of, fit};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, View};
use crate::launch;

/// How long it takes to come or to go away, and a page to slide.
const OPENING: Duration = Duration::from_millis(280);
const LEAVING: Duration = Duration::from_millis(180);
const SLIDING: Duration = Duration::from_millis(420);
/// How much larger everything is at first.
const ZOOM: f32 = 0.14;
/// The mouse must move this much to take a page, in logical pixels.
const GRIP: f32 = 8.0;
/// Between two pages that the wheel turns.
const TURNING: Duration = Duration::from_millis(260);
const TEXT: f32 = 13.5;

pub struct Launchpad {
    panel: Panel,
    content: Content,
    drawn: Option<Look>,
}

struct Content {
    config: Arc<Config>,
    catalog: Arc<Catalog>,
    messages: Sender<Message>,
    screen: Rect,
    scale: f64,
    /// Out of focus.
    wallpaper: Option<Arc<Image>>,
    /// As of the last search.
    programs: Arc<Vec<Entry>>,
    /// Those that correspond to what was typed.
    found: Vec<usize>,
    names: HashMap<usize, Option<Text>>,
    grid: Grid,
    field: Field,
    /// First half of a character that needs two.
    half: Option<u16>,
    /// Which one is there, between two of them while they move.
    page: Slide,
    /// With the keyboard.
    selected: Option<usize>,
    pressed: Option<Press>,
    /// From 0, invisible, to 1.
    presence: Slide,
    turns: i32,
    turned: Option<Instant>,
}

/// A button of the mouse is held.
struct Press {
    from: Point,
    page: usize,
    icon: Option<usize>,
    is_drag: bool,
    /// The last positions of the pages, for their speed.
    trail: Vec<(Instant, f32)>,
}

/// Everything that the drawing depends on.
#[derive(PartialEq)]
struct Look {
    presence: f32,
    page: f32,
    selected: Option<usize>,
    pressed: Option<usize>,
    text: String,
    caret: usize,
    found: Vec<usize>,
    icons: Vec<Option<u64>>,
}

impl Launchpad {
    /// `dock` is the height of what stays in front of it, in logical pixels.
    pub fn open(
        canvas: &Canvas,
        (screen, scale): (Rect, f64),
        dock: f32,
        wallpaper: Option<Arc<Image>>,
        catalog: &Arc<Catalog>,
        messages: &Sender<Message>,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let _ = messages.send(Message::Open(super::catalog::side(scale)));
        let logical = |v: i32| (f64::from(v) / scale) as f32;
        let size = (logical(screen.w), logical(screen.h));
        let mut presence = Slide::at(0.0, OPENING);
        presence.go(1.0, Instant::now());
        let mut content = Content {
            config: config.clone(),
            catalog: catalog.clone(),
            messages: messages.clone(),
            screen,
            scale,
            wallpaper,
            programs: Arc::default(),
            found: Vec::new(),
            names: HashMap::new(),
            grid: Grid::new(size, dock, 0),
            field: Field::default(),
            half: None,
            page: Slide::at(0.0, SLIDING),
            selected: None,
            pressed: None,
            presence,
            turns: 0,
            turned: None,
        };
        content.search();
        let mut launchpad = Self { panel: Panel::new(Kind::Focusable)?, content, drawn: None };
        launchpad.panel.set_opacity(0);
        launchpad.draw(canvas, Instant::now())?;
        // Preparing all this may have taken some time.
        launchpad.content.presence.jump(0.0);
        launchpad.content.presence.go(1.0, Instant::now());
        Ok(launchpad)
    }

    fn draw(&mut self, canvas: &Canvas, now: Instant) -> Result<()> {
        let Self { panel, content, drawn } = self;
        let look = content.look(now);
        if drawn.as_ref() == Some(&look) {
            return Ok(());
        }
        content.prepare_names(canvas, now);
        panel.set_opacity((look.presence * 255.0) as u8);
        let background = content.config.theme.base.into();
        panel.paint(canvas, content.screen, content.scale, background, |canvas| {
            content.paint(canvas, &look, now);
            Ok(())
        })?;
        *drawn = Some(look);
        Ok(())
    }
}

impl Content {
    // ----- Content -----

    /// Everything in alphabetical order, or what goes with the text.
    fn search(&mut self) {
        self.programs = self.catalog.programs();
        self.names.clear();
        let text = self.field.text();
        self.found = if text.trim().is_empty() {
            let mut all: Vec<usize> = (0..self.programs.len()).collect();
            all.sort_by_key(|index| reka_core::launcher::folded(&self.programs[*index].name));
            all
        } else {
            let found = self.catalog.search(text, &self.programs);
            found.into_iter().map(|found| found.index).collect()
        };
        self.grid.count = self.found.len();
        self.want_icons();
    }

    fn id(&self, place: usize) -> Option<&str> {
        match &self.programs.get(*self.found.get(place)?)?.target {
            Target::Program(id) => Some(id),
            _ => None,
        }
    }

    /// Those of the page that is there first.
    fn want_icons(&self) {
        let start = self.page.end() as usize * self.grid.per_page();
        let ids = (start..self.found.len()).chain(0..start.min(self.found.len()));
        let ids = ids.filter_map(|place| self.id(place).map(str::to_owned)).collect();
        let _ = self.messages.send(Message::Want(ids));
    }

    /// Places that can be seen now.
    fn visible(&self, now: Instant) -> std::ops::Range<usize> {
        let page = self.page.value(now).max(0.0);
        let (first, last) = (page.floor() as usize, page.ceil() as usize);
        let per_page = self.grid.per_page();
        let end = ((last + 1) * per_page).min(self.found.len());
        (first * per_page).min(end)..end
    }

    // ----- Pages -----

    fn go_to(&mut self, page: usize) {
        let page = page.min(self.grid.pages() - 1);
        self.page.go(page as f32, Instant::now());
        self.want_icons();
    }

    fn turn(&mut self, forward: bool) {
        let page = self.page.end() as usize;
        self.selected = None;
        self.go_to(if forward { page + 1 } else { page.saturating_sub(1) });
    }

    fn turn_wheel(&mut self, delta: i32) {
        const NOTCH: i32 = 120;
        let is_too_early = self.turned.is_some_and(|when| when.elapsed() < TURNING);
        self.turns -= delta;
        if is_too_early {
            // One gesture turns one page.
            self.turns = 0;
        } else if self.turns.abs() >= NOTCH {
            self.turn(self.turns > 0);
            (self.turns, self.turned) = (0, Some(Instant::now()));
        }
    }

    // ----- Input -----

    /// In logical pixels.
    fn logical(&self, at: Point) -> (f32, f32) {
        ((f64::from(at.x) / self.scale) as f32, (f64::from(at.y) / self.scale) as f32)
    }

    fn icon_at(&self, at: Point) -> Option<usize> {
        let (x, y) = self.logical(at);
        self.grid.at(x, y, self.page.value(Instant::now()))
    }

    fn press(&mut self, at: Point) {
        let now = Instant::now();
        let position = self.page.value(now);
        self.pressed = Some(Press {
            from: at,
            page: self.page.end() as usize,
            icon: self.icon_at(at),
            is_drag: false,
            trail: vec![(now, position)],
        });
    }

    fn drag(&mut self, at: Point) {
        let (width, scale) = (self.grid.width, self.scale);
        let last = (self.grid.pages() - 1) as f32;
        let Some(press) = &mut self.pressed else { return };
        let moved = (f64::from(at.x - press.from.x) / scale) as f32;
        if moved.abs() > GRIP && last > 0.0 {
            press.is_drag = true;
        }
        if press.is_drag {
            let position = press.page as f32 - moved / width;
            // Harder to pull where there is nothing.
            let within = position.clamp(0.0, last);
            let position = within + (position - within) * 0.3;
            let now = Instant::now();
            press.trail.retain(|(when, _)| now.duration_since(*when) < Duration::from_millis(120));
            press.trail.push((now, position));
            self.page.jump(position);
        }
    }

    fn release(&mut self, at: Point) -> Reaction {
        let Some(press) = self.pressed.take() else { return Reaction::default() };
        if press.is_drag {
            let now = Instant::now();
            let position = self.page.value(now);
            let (when, first) = press.trail.first().copied().unwrap_or((now, position));
            let elapsed = now.duration_since(when).as_secs_f32();
            let speed = if elapsed > 0.0 { (position - first) / elapsed } else { 0.0 };
            self.go_to(settle(press.page, position, speed, self.grid.pages()));
            return Reaction::default();
        }
        let (x, y) = self.logical(at);
        if let Some(icon) = press.icon.filter(|icon| self.icon_at(at) == Some(*icon)) {
            return self.launch(icon);
        }
        let dots = 0..self.grid.pages();
        let is_near = |page: &usize| {
            let Cell { x, y, w, h } = self.grid.dot(*page);
            Cell { x: x - 6.0, y: y - 6.0, w: w + 12.0, h: h + 12.0 }
        };
        if let Some(page) = dots.clone().find(|page| is_near(page).contains(x, y)) {
            self.selected = None;
            self.go_to(page);
            return Reaction::default();
        }
        if self.grid.field().contains(x, y) {
            return Reaction::default();
        }
        Reaction::CLOSE
    }

    fn launch(&self, place: usize) -> Reaction {
        let Some(id) = self.id(place) else { return Reaction::default() };
        let _ = self.messages.send(Message::Used(id.to_owned()));
        Reaction { close: true, run: Some(Command::Launch(Launch::program(id))) }
    }

    fn step(&mut self, direction: Direction) {
        let first = self.page.end() as usize * self.grid.per_page();
        let next = self.selected.map_or(first, |from| self.grid.step(from, direction));
        self.selected = (!self.found.is_empty()).then_some(next);
        self.go_to(self.grid.page_of(next));
    }

    fn typed(&mut self) {
        self.search();
        self.page.jump(0.0);
        let has_text = !self.field.text().trim().is_empty();
        self.selected = (has_text && !self.found.is_empty()).then_some(0);
    }

    fn press_key(&mut self, vk: u8, mods: Mods) -> Reaction {
        // Together, they type characters.
        let ctrl = mods.ctrl && !mods.alt;
        match key(vk) {
            VK_ESCAPE if self.field.text().is_empty() => return Reaction::CLOSE,
            VK_ESCAPE => {
                self.field.edit(Edit::Clear);
                self.typed();
            }
            VK_RETURN => return self.selected.map_or(Reaction::default(), |i| self.launch(i)),
            VK_LEFT => self.step(Direction::Left),
            VK_RIGHT => self.step(Direction::Right),
            VK_UP => self.step(Direction::Up),
            VK_DOWN => self.step(Direction::Down),
            VK_TAB => self.step(if mods.shift { Direction::Left } else { Direction::Right }),
            VK_NEXT => self.turn(true),
            VK_PRIOR => self.turn(false),
            VK_V if ctrl => {
                if let Some(text) = launch::paste() {
                    self.field.insert(&text);
                    self.typed();
                }
            }
            _ => {
                if edit_of(vk, ctrl).is_some_and(|edit| self.field.edit(edit)) {
                    self.typed();
                }
            }
        }
        Reaction::default()
    }

    // ----- Drawing -----

    fn look(&self, now: Instant) -> Look {
        let pressed = self.pressed.as_ref().filter(|press| !press.is_drag);
        let icon = |place| Some(self.catalog.icon(self.id(place)?)?.id());
        Look {
            presence: self.presence.value(now),
            page: self.page.value(now),
            selected: self.selected,
            pressed: pressed.and_then(|press| press.icon),
            text: self.field.text().to_owned(),
            caret: self.field.before().len(),
            found: self.found.clone(),
            icons: self.visible(now).map(icon).collect(),
        }
    }

    /// Once for each of them: this takes longer than writing them.
    fn prepare_names(&mut self, canvas: &Canvas, now: Instant) {
        let kit = Kit::new(canvas, &self.config);
        for place in self.visible(now) {
            let Some(index) = self.found.get(place).copied() else { continue };
            let name = &self.programs[index].name;
            let prepare = || kit.measure(name, TEXT, Weight::Medium);
            self.names.entry(index).or_insert_with(prepare);
        }
    }

    fn paint(&self, canvas: &Canvas, look: &Look, now: Instant) {
        let kit = Kit::new(canvas, &self.config);
        let grid = &self.grid;
        let whole = Area::new(0.0, 0.0, grid.width, grid.height);
        if let Some(wallpaper) = &self.wallpaper {
            canvas.image(wallpaper, whole, 0.0);
        }
        self.paint_field(&kit, look);
        // From larger to the right size, around the middle of the screen.
        let zoom = 1.0 + ZOOM * (1.0 - look.presence);
        let zoomed = |cell: Cell| {
            let (cx, cy) = (grid.width / 2.0, grid.height / 2.0);
            let (x, y) = (cx + (cell.x - cx) * zoom, cy + (cell.y - cy) * zoom);
            Area::new(x, y, cell.w * zoom, cell.h * zoom)
        };
        let is_still = !self.page.is_moving(now) && look.presence >= 1.0 && self.pressed.is_none();
        for place in self.visible(now) {
            let cell = grid.cell(place, look.page);
            if cell.x + cell.w < 0.0 || cell.x > grid.width {
                continue;
            }
            let area = zoomed(grid.icon(cell));
            if look.selected == Some(place) {
                canvas.pebble(area.inset(-9.0), area.w * 0.25, WHITE.alpha(46));
            }
            let icon = self.id(place).and_then(|id| self.catalog.icon(id));
            match icon {
                Some(icon) if is_still => canvas.image(&icon, area, 0.0),
                Some(icon) => canvas.moving_image(&icon, area, 1.0),
                None => canvas.pebble(area.inset(area.w * 0.07), area.w * 0.2, WHITE.alpha(40)),
            }
            if look.pressed == Some(place) {
                canvas.pebble(area.inset(area.w * 0.07), area.w * 0.2, BLACK.alpha(90));
            }
            let index = self.found.get(place);
            if let Some(name) = index.and_then(|index| self.names.get(index)?.as_ref()) {
                let area = zoomed(grid.name(cell));
                canvas.write(name, area.offset(0.0, 1.0), Align::Center, BLACK.alpha(110));
                canvas.write(name, area, Align::Center, WHITE);
            }
        }
        if self.found.is_empty() {
            let text = if self.programs.is_empty() { "Chargement…" } else { "Aucun résultat" };
            let area = Area { y: grid.height * 0.4, h: 40.0, ..whole };
            kit.write(text, (20.0, Weight::Medium), area, Align::Center, WHITE.alpha(170));
        }
        if grid.pages() > 1 {
            let current = self.page.end() as usize;
            for page in 0..grid.pages() {
                let Cell { x, y, w, h } = grid.dot(page);
                let tint = WHITE.alpha(if page == current { 235 } else { 90 });
                canvas.pebble(Area::new(x, y, w, h), w / 2.0, tint);
            }
        }
    }

    fn paint_field(&self, kit: &Kit, look: &Look) {
        let canvas = kit.canvas;
        let Cell { x, y, w, h } = self.grid.field();
        let area = Area::new(x, y, w, h);
        canvas.pebble(area, h / 2.0, WHITE.alpha(38));
        canvas.edge(area, h / 2.0, 0.8, WHITE.alpha(60));
        let symbol = |x: f32, alpha: u8| {
            canvas.symbol(
                Symbol::Search,
                Area::new(x, y, 14.0, h).square(14.0),
                WHITE.alpha(alpha),
            );
        };
        if look.text.is_empty() {
            const HINT: &str = "Rechercher";
            let Some(hint) = kit.measure(HINT, 13.0, Weight::Normal) else { return };
            let left = x + (w - hint.width - 20.0) / 2.0;
            symbol(left, 150);
            let hint_area = Area { x: left + 20.0, w: hint.width + 1.0, ..area };
            return canvas.write(&hint, hint_area, Align::Left, WHITE.alpha(150));
        }
        symbol(x + 10.0, 200);
        let inner = Area { x: x + 30.0, w: w - 42.0, ..area };
        let font = kit.font(13.5, Weight::Normal);
        let (shown, caret) = fit(canvas, &self.field, font, inner.w - 2.0);
        canvas.print(shown, font, inner, Align::Left, WHITE);
        let line = Area::new(inner.x + caret, y + (h - NAME) / 2.0, 1.5, NAME);
        canvas.fill(line, 0.7, WHITE);
    }
}

impl View for Launchpad {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    /// In its own way.
    fn fades(&self) -> bool {
        false
    }

    fn leaves_dock(&self) -> bool {
        true
    }

    fn leave(&mut self) -> Duration {
        let now = Instant::now();
        let mut presence = Slide::at(self.content.presence.value(now), LEAVING);
        presence.go(0.0, now);
        self.content.presence = presence;
        LEAVING + Duration::from_millis(60)
    }

    /// While it goes away.
    fn outlives_focus(&self) -> bool {
        true
    }

    fn is_animated(&self) -> bool {
        let now = Instant::now();
        self.content.presence.is_moving(now) || self.content.page.is_moving(now)
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        if !Arc::ptr_eq(&self.content.programs, &self.content.catalog.programs()) {
            self.content.search();
        }
        self.draw(canvas, Instant::now())
    }

    fn handle(&mut self, input: Input) -> Reaction {
        self.content.handle(input)
    }

    fn describe(&self) -> Value {
        self.content.describe()
    }
}

impl Content {
    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Press(at) => self.press(at),
            Input::Drag(at) => self.drag(at),
            Input::Click(at) => return self.release(at),
            Input::Wheel(delta, _) => self.turn_wheel(delta),
            Input::Key(vk, mods) => return self.press_key(vk, mods),
            Input::Unit(unit) => {
                if let Some(c) = character_of(&mut self.half, unit) {
                    self.field.insert(c.encode_utf8(&mut [0; 4]));
                    self.typed();
                }
            }
            _ => {}
        }
        Reaction::default()
    }

    fn describe(&self) -> Value {
        let page = self.page.end();
        let start = page as usize * self.grid.per_page();
        let icon = |place: usize| {
            let Cell { x, y, w, h } = self.grid.icon(self.grid.cell(place, page));
            let rect = Area::new(x, y, w, h).to_pixels(self.scale as f32);
            json!({
                "name": self.programs[self.found[place]].name,
                "icon": self.id(place).is_some_and(|id| self.catalog.icon(id).is_some()),
                "selected": self.selected == Some(place),
                "rect": rect.offset(self.screen.x, self.screen.y),
            })
        };
        let places = start..(start + self.grid.per_page()).min(self.found.len());
        json!({
            "panel": "launchpad",
            "rect": self.screen,
            "text": self.field.text(),
            "page": page as usize,
            "pages": self.grid.pages(),
            "icons": places.map(icon).collect::<Vec<_>>(),
        })
    }
}
