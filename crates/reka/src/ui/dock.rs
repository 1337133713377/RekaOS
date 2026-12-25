//! The Dock: applications on a piece of glass at the bottom of the main screen, that grow under
//! the mouse.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::apps::{is_same, known_name, Running};
use reka_core::bar::{Command, Edge, Errand};
use reka_core::dock::{
    bounce, growth, magnify, pin, reorder, tile_at, tiles, Pin, Row, Tile, APPS, DOWNLOADS, EDGE,
    PADDING, TRASH,
};
use reka_core::image::Image;
use reka_core::launcher::Launch;
use reka_core::menus::{DOWNLOADS_FOLDER, TRASH_FOLDER};
use reka_core::motion::Slide;
use reka_core::path::Path;
use reka_core::raster::Ink;
use reka_core::wallpaper::Backing;
use reka_core::{Action, Config, Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::Result;

use super::canvas::{Align, Area, Canvas, Weight};
use super::kit::Kit;
use super::pane::{Matter, Pane};
use super::panel::{Kind, Panel};
use super::reservation::Reservation;
use super::{set_cursor, Cover, Input, Place, Shape};
use crate::{files, programs, window};

const RADIUS: f32 = 20.0;
/// Above the largest icon, for its name.
const LABEL_ROOM: f32 = 40.0;
/// Around the glass, for its shadow.
const MARGIN: f32 = 24.0;
/// Of the dot under the open applications.
const DOT: f32 = 4.0;
/// How long icons take to grow, and the Dock to hide.
const GROWTH: Duration = Duration::from_millis(180);
const HIDING: Duration = Duration::from_millis(260);
/// Before it hides once the mouse is gone.
const HIDING_DELAY: Duration = Duration::from_millis(450);
/// The mouse moves this far before an icon follows it, and this far from the Dock to take it
/// out, in logical pixels.
const GRIP: f32 = 7.0;
const OUT: f32 = 70.0;

/// Finds the icon of something, if it is known.
pub type Icons<'a> = &'a dyn Fn(&str) -> Option<Arc<Image>>;

pub struct Dock {
    pub panel: Panel,
    edge: Reservation,
    pins: Vec<Pin>,
    /// Where they are written, and whether they were chosen by someone.
    file: Option<PathBuf>,
    is_new: bool,
    scale: f64,
    config: Arc<Config>,
    tiles: Vec<Tile>,
    /// Of the window, on the screen.
    rect: Rect,
    /// Where the glass was drawn, and the tiles.
    glass: Area,
    row: Row,
    /// From the corner of the window, in logical pixels, while it is over the Dock.
    mouse: Option<(f32, f32)>,
    /// Last position, for the icons to shrink where they are.
    last: f32,
    grown: Slide,
    hidden: Slide,
    /// How many times it came over windows, that it must be seen through.
    calls: usize,
    /// A window covers the monitor: the Dock only comes when it is needed.
    is_covered: bool,
    /// Since when nothing keeps the Dock on the screen.
    unused: Option<Instant>,
    /// A menu of ours is open: nothing moves.
    pub is_busy: bool,
    /// Applications that are opening.
    opening: HashMap<Arc<str>, Instant>,
    pressed: Option<(usize, (f32, f32))>,
    /// The program that the mouse holds.
    held: Option<Arc<str>>,
    drawn: Option<Look>,
}

/// Everything the drawing depends on.
#[derive(Clone, PartialEq)]
struct Look {
    rect: Rect,
    tiles: Vec<(Option<Arc<str>>, bool)>,
    icons: Vec<Option<u64>>,
    names: Vec<String>,
    row: Row,
    hovered: Option<usize>,
    heights: Vec<f32>,
    hidden: f32,
    held: Option<(Arc<str>, (f32, f32))>,
    /// The picture that is behind.
    backing: usize,
    config: usize,
    can_hide: bool,
}

impl Dock {
    pub fn new() -> Result<Self> {
        let file = files::data_dir().ok().map(|dir| dir.join("dock.json"));
        let known = file.as_ref().and_then(|file| {
            let text = std::fs::read(file).ok()?;
            serde_json::from_slice(&text)
                .inspect_err(|e| log::warn!("the content of the Dock is lost: {e}"))
                .ok()
        });
        Ok(Self {
            panel: Panel::new(Kind::Bar)?,
            edge: Reservation::default(),
            is_new: known.is_none(),
            pins: known.unwrap_or_else(|| default_pins(&[])),
            file,
            scale: 1.0,
            config: Arc::default(),
            tiles: Vec::new(),
            rect: Rect::default(),
            glass: Area::default(),
            row: Row::default(),
            mouse: None,
            last: 0.0,
            grown: Slide::at(0.0, GROWTH),
            hidden: Slide::at(0.0, HIDING),
            calls: 0,
            is_covered: false,
            unused: None,
            is_busy: false,
            opening: HashMap::new(),
            pressed: None,
            held: None,
            drawn: None,
        })
    }

    // ----- What it has -----

    /// Whether what is pinned to the taskbar of Windows should come too.
    pub fn wants_pins(&self) -> bool {
        self.is_new
    }

    pub fn import(&mut self, taskbar: &[Pin]) {
        self.pins = default_pins(taskbar);
        self.is_new = false;
        self.save();
    }

    fn save(&mut self) {
        self.is_new = false;
        let Some(file) = &self.file else { return };
        let text = serde_json::to_vec_pretty(&self.pins).map_err(io::Error::from);
        if let Err(e) = text.and_then(|text| files::write_atomically(file, &text)) {
            log::warn!("could not save the content of the Dock: {e}");
        }
    }

    pub fn pin(&mut self, program: &str, keep: bool) {
        if pin(&mut self.pins, program, keep) {
            self.save();
        }
    }

    /// Every icon that it needs.
    pub fn needed(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.pins.iter().map(|pin| pin.target().to_owned()).collect();
        ids.extend([DOWNLOADS, TRASH, reka_core::dock::FULL_TRASH].map(str::to_owned));
        ids
    }

    /// How much of the bottom of its monitor it covers, in logical pixels.
    pub fn room(&self) -> f32 {
        if self.panel.is_visible() && !self.can_hide() {
            self.options().height() + EDGE + 4.0
        } else {
            0.0
        }
    }

    pub fn windows(&self) -> Option<WindowId> {
        self.edge.is_known().then(|| window::id(self.panel.hwnd))
    }

    /// Something is opening: its icon jumps until its window is there.
    pub fn announce(&mut self, target: &str) {
        let is_it = |tile: &&Tile| match tile {
            Tile::App { program, target: known, app: None, .. } => {
                is_same(known, target) || is_same(program, target)
            }
            _ => false,
        };
        if let Some(program) = self.tiles.iter().find(is_it).and_then(Tile::program) {
            self.opening.insert(program.clone(), Instant::now());
        }
    }

    // ----- Its place -----

    pub fn rearrange(&mut self) {
        self.edge.rearrange();
    }

    pub fn forget_place(&mut self) {
        self.edge.forget();
    }

    fn options(&self) -> &reka_core::dock::DockOptions {
        &self.config.dock
    }

    /// Takes its room at the bottom of the screen, and looks at what it has to show.
    pub fn update(
        &mut self,
        place: &Place,
        apps: &[Running],
        is_trash_full: bool,
        config: &Arc<Config>,
    ) {
        (self.scale, self.config) = (place.scale, config.clone());
        self.is_covered = place.cover == Cover::Ours;
        let options = &config.dock;
        let thickness = options.thickness(place.scale);
        let bottom = if thickness > 0 {
            self.edge.dock(self.panel.hwnd, place.bounds, thickness, Edge::Bottom);
            self.edge.rect().bottom()
        } else {
            self.edge.release();
            place.bounds.bottom()
        };
        self.tiles = tiles(&self.pins, apps, is_trash_full);
        // Those whose window is there do not have to jump anymore.
        let is_open = |program: &Arc<str>| apps.iter().any(|app| is_same(&app.program, program));
        let now = Instant::now();
        self.opening.retain(|program, since| {
            let seconds = now.duration_since(*since).as_secs_f32();
            // Until it is back on the ground.
            bounce(seconds).is_some_and(|height| !is_open(program) || height > 0.15)
        });

        let still = reka_core::dock::rest(&self.tiles, options);
        let width = still.width + 2.0 * growth(options) + 2.0 * MARGIN;
        let grown = f32::from(options.magnified_size - options.size);
        let height =
            options.height() + EDGE + grown.max(f32::from(options.size) * 0.7) + LABEL_ROOM;
        let pixels = |v: f32| (f64::from(v) * place.scale).ceil() as i32;
        let (w, h) = (pixels(width).min(place.bounds.w), pixels(height));
        let x = place.bounds.x + (place.bounds.w - w) / 2;
        self.rect = Rect::new(x, bottom - h, w, h);
    }

    /// The size of the window, in logical pixels.
    fn size(&self) -> (f32, f32) {
        let scale = self.scale as f32;
        (self.rect.w as f32 / scale, self.rect.h as f32 / scale)
    }

    // ----- Drawing -----

    pub fn is_animated(&self) -> bool {
        let now = Instant::now();
        self.panel.is_visible()
            && (self.grown.is_moving(now) || self.hidden.is_moving(now) || !self.opening.is_empty())
    }

    /// When to look at it again even if nothing happens.
    pub fn due(&self) -> Option<Instant> {
        let hiding = self.unused.map(|since| since + HIDING_DELAY);
        let is_watched = self.can_hide() && self.mouse.is_some() && self.held.is_none();
        let look = is_watched.then(|| Instant::now() + HIDING_DELAY);
        hiding.or(look).filter(|_| self.panel.is_visible())
    }

    pub fn draw(
        &mut self,
        canvas: &Canvas,
        icons: Icons,
        name: &dyn Fn(&str) -> String,
        backing: Option<(&Arc<Backing>, Rect, Rect)>,
    ) -> Result<()> {
        let now = Instant::now();
        self.hide_or_show(now);
        let (options, can_hide) = (self.options().clone(), self.can_hide());
        let part = self.grown.value(now);
        let row = magnify(&self.tiles, &options, self.last, part);
        let (width, height) = self.size();
        let hidden = self.hidden.value(now);
        let down = hidden * (options.height() + EDGE + 4.0);
        let glass = Area::new(
            width / 2.0 + row.start,
            height - EDGE - options.height() + down,
            row.width,
            options.height(),
        );
        let is_held = |tile: &Tile| self.held.is_some() && tile.program() == self.held.as_ref();
        let height_of = |tile: &Tile| {
            let since = tile.program().and_then(|program| self.opening.get(program));
            let seconds = since.map_or(0.0, |since| now.duration_since(*since).as_secs_f32());
            since.and_then(|_| bounce(seconds)).unwrap_or(0.0)
        };
        let target = |tile: &Tile| match tile {
            Tile::App { target, .. } => Some(target.clone()),
            Tile::Separator => None,
        };
        let names = self.tiles.iter().map(|tile| label(tile, name)).collect();
        // Tiles may have come or gone since the last drawing.
        let hovered = self.mouse.and_then(|(x, y)| self.tile_in(&row, glass, x, y));
        let hovered = hovered.filter(|_| !self.is_busy && self.held.is_none());
        let look = Look {
            rect: self.rect,
            tiles: self.tiles.iter().map(|tile| (target(tile), tile.is_open())).collect(),
            icons: self.tiles.iter().map(|t| Some(icons(&target(t)?)?.id())).collect(),
            names,
            row,
            hovered,
            heights: self.tiles.iter().map(height_of).collect(),
            hidden,
            held: self.held.clone().zip(self.mouse),
            backing: match backing {
                Some(_) if can_hide => self.calls,
                backing => backing.map_or(0, |(backing, ..)| Arc::as_ptr(backing) as usize),
            },
            config: Arc::as_ptr(&self.config) as usize,
            can_hide,
        };
        if self.drawn.as_ref() == Some(&look) {
            return Ok(());
        }

        let pane = Pane::new(Matter::Dock, RADIUS, &self.config.theme);
        if let Some((backing, bounds, all)) = backing {
            let is_new = self.drawn.as_ref().is_none_or(|drawn| {
                (drawn.backing, drawn.rect, drawn.config) != (look.backing, look.rect, look.config)
            });
            if is_new && can_hide && self.calls > 0 {
                self.panel.behind.look(self.rect, &pane, self.scale);
            } else if is_new {
                // Not all of the pixels are needed to blur them.
                const DOWN: i32 = 2;
                let area = self.rect.inset(-(pane.blur(self.scale) * 1.5) as i32);
                let picture = backing.view(area, bounds, all, DOWN);
                self.panel.behind.show(area, &picture, pane.blur(self.scale));
            }
        }
        let scale = self.scale as f32;
        let config = self.config.clone();
        let on_screen = glass.to_pixels(scale).offset(self.rect.x, self.rect.y);
        let mut behind = std::mem::take(&mut self.panel.behind);
        let cut = behind.through(on_screen, &pane, self.scale);
        let tiles = &self.tiles;
        let result =
            self.panel.paint(canvas, self.rect, self.scale, Default::default(), |canvas| {
                let kit = Kit::new(canvas, &config);
                if hidden < 1.0 {
                    pane.draw(canvas, glass, cut, scale);
                }
                if can_hide {
                    // It must feel the mouse at the edge of the screen.
                    let edge =
                        Area::new(width * 0.2, height - 2.0 / scale, width * 0.6, 2.0 / scale);
                    canvas.fill(edge, 0.0, super::kit::BLACK.alpha(1));
                }
                let size = f32::from(options.size);
                let ground = glass.y + PADDING + size;
                for (i, (tile, place)) in tiles.iter().zip(&look.row.places).enumerate() {
                    let x = glass.x + place.x;
                    if *tile == Tile::Separator {
                        let line =
                            Area::new(x + place.w / 2.0 - 0.5, glass.y + 11.0, 1.0, glass.h - 22.0);
                        canvas.fill(line, 0.0, kit.ink(0.22));
                        continue;
                    }
                    if is_held(tile) {
                        continue;
                    }
                    let lift = look.heights[i] * size * 0.62;
                    let area = Area::new(x, ground - place.w - lift, place.w, place.w);
                    draw_icon(canvas, &kit, look.tiles[i].0.as_deref(), icons, area, 1.0);
                    if tile.is_open() {
                        let middle = x + place.w / 2.0;
                        let y = glass.bottom() - DOT - 2.0;
                        let dot = Area::new(middle - DOT / 2.0, y, DOT, DOT);
                        canvas.pebble(dot, DOT / 2.0, kit.ink(0.85));
                    }
                }
                if let Some(i) = look.hovered {
                    let place = look.row.places[i];
                    let top = ground - place.w;
                    draw_label(
                        canvas,
                        &kit,
                        &look.names[i],
                        glass.x + place.x + place.w / 2.0,
                        top,
                    );
                }
                if let Some((program, (x, y))) = &look.held {
                    let held = tiles.iter().position(|tile| tile.program() == Some(program));
                    let side = size * 1.12;
                    let area = Area::new(x - side / 2.0, y - side / 2.0, side, side);
                    let target = held.and_then(|i| look.tiles[i].0.clone());
                    draw_icon(canvas, &kit, target.as_deref(), icons, area, 0.92);
                    if *y < glass.y - OUT + 20.0 {
                        draw_label(canvas, &kit, "Supprimer", *x, area.y);
                    }
                }
                Ok(())
            });
        self.panel.behind = behind;
        result?;
        (self.glass, self.row) = (glass, look.row.clone());
        self.drawn = Some(look);
        Ok(())
    }

    fn can_hide(&self) -> bool {
        self.options().autohide || self.is_covered
    }

    /// Goes away when nobody needs it, if the user likes it that way.
    fn hide_or_show(&mut self, now: Instant) {
        // The system does not always tell when the mouse leaves.
        if self.can_hide() && self.held.is_none() && !self.rect.contains(window::cursor()) {
            self.forget_mouse(now);
        }
        let is_needed =
            !self.can_hide() || self.mouse.is_some() || self.is_busy || !self.opening.is_empty();
        if is_needed {
            self.unused = None;
            // It is out of sight, or nearly.
            if self.can_hide() && self.hidden.value(now) > 0.9 {
                self.calls += 1;
            }
            self.hidden.go(0.0, now);
        } else if self.hidden.end() == 0.0 {
            let since = *self.unused.get_or_insert(now);
            if now.duration_since(since) >= HIDING_DELAY {
                self.unused = None;
                self.hidden.go(1.0, now);
            }
        }
    }

    // ----- Mouse -----

    /// The tile at a point of the window.
    fn tile(&self, x: f32, y: f32) -> Option<usize> {
        self.tile_in(&self.row, self.glass, x, y)
    }

    fn tile_in(&self, row: &Row, glass: Area, x: f32, y: f32) -> Option<usize> {
        let index = tile_at(&self.tiles, row, x - self.size().0 / 2.0)?;
        // Not above its icon.
        let top = glass.y + PADDING + f32::from(self.options().size);
        (y >= top - row.places.get(index)?.w).then_some(index)
    }

    /// Where a tile is on the screen, from the top of its icon to the bottom of the glass.
    fn area(&self, index: usize) -> Rect {
        let place = self.row.places[index];
        let is_thin = self.tiles.get(index) == Some(&Tile::Separator);
        let size = if is_thin { 0.0 } else { place.w };
        let y = self.glass.y + PADDING + f32::from(self.options().size) - size;
        let area = Area::new(self.glass.x + place.x, y, place.w, self.glass.bottom() - y);
        area.to_pixels(self.scale as f32).offset(self.rect.x, self.rect.y)
    }

    /// Returns what to do, and where the menu goes if there is one to open.
    pub(super) fn handle(&mut self, input: Input) -> Reaction {
        let logical = |p: Point| {
            let scale = self.scale as f32;
            (p.x as f32 / scale, p.y as f32 / scale)
        };
        let now = Instant::now();
        match input {
            Input::Hover(at) => {
                set_cursor(self.panel.hwnd, Shape::Arrow);
                self.follow(logical(at), now);
            }
            Input::Leave if self.held.is_none() => self.forget_mouse(now),
            Input::Press(at) => {
                let at = logical(at);
                self.pressed = self.tile(at.0, at.1).map(|tile| (tile, at));
            }
            Input::Drag(at) => {
                let at = logical(at);
                self.drag(at, now);
            }
            Input::Click(at) => {
                let at = logical(at);
                let pressed = self.pressed.take().map(|(tile, _)| tile);
                if let Some(program) = self.held.take() {
                    self.drop(&program, at);
                    self.save();
                    self.grown.go(if self.mouse.is_some() { 1.0 } else { 0.0 }, now);
                    return Reaction::None;
                }
                if let Some(tile) = self.tile(at.0, at.1).filter(|tile| pressed == Some(*tile)) {
                    return self.click(tile);
                }
            }
            Input::MiddleClick(at) => {
                let at = logical(at);
                let program = self.tile(at.0, at.1).and_then(|tile| self.tiles[tile].program());
                if let Some(program) = program.cloned().filter(|_| self.is_program(at)) {
                    return Reaction::Run(Command::Program(program, Errand::Open));
                }
            }
            Input::RightClick(at) => {
                let at = logical(at);
                if let Some(tile) = self.tile(at.0, at.1) {
                    return Reaction::Menu(self.tiles[tile].clone(), self.area(tile));
                }
            }
            _ => {}
        }
        Reaction::None
    }

    fn forget_mouse(&mut self, now: Instant) {
        self.mouse = None;
        self.grown.go(0.0, now);
    }

    fn is_program(&self, at: (f32, f32)) -> bool {
        self.tile(at.0, at.1).is_some_and(|tile| self.tiles[tile].is_program())
    }

    fn follow(&mut self, at: (f32, f32), now: Instant) {
        self.mouse = Some(at);
        if !self.is_busy {
            self.last = at.0 - self.size().0 / 2.0;
            // Only from the glass: the name of an icon is not a part of it.
            let is_near = at.1 >= self.glass.y || self.tile(at.0, at.1).is_some();
            self.grown.go(if is_near { 1.0 } else { 0.0 }, now);
        }
    }

    fn drag(&mut self, at: (f32, f32), now: Instant) {
        if let (None, Some((tile, from))) = (&self.held, self.pressed) {
            let is_far = (at.0 - from.0).hypot(at.1 - from.1) > GRIP;
            let tile = self.tiles.get(tile).filter(|tile| is_far && tile.is_program());
            if let Some(program) = tile.and_then(Tile::program) {
                self.held = Some(program.clone());
                self.grown.go(0.0, now);
            }
        }
        self.mouse = Some(at);
        let Some(program) = self.held.clone() else { return };
        // The others make room for it.
        let is_pinned = self.pins.iter().any(|pin| pin.is(&program) || pin.program == *program);
        if is_pinned && at.1 > self.glass.y - OUT {
            let x = at.0 - self.glass.x;
            let pinned = self.row.places.iter().take(self.pins.len());
            let to = pinned.filter(|place| place.x + place.w / 2.0 < x).count();
            let from = self.pins.iter().position(|pin| pin.is(&program)).unwrap_or(0);
            // Itself does not count.
            reorder(&mut self.pins, &program, if to > from { to - 1 } else { to });
        }
    }

    /// Lets go of a program.
    fn drop(&mut self, program: &str, at: (f32, f32)) {
        if at.1 < self.glass.y - OUT {
            pin(&mut self.pins, program, false);
        } else if at.1 > self.glass.y - 10.0 {
            // Next to the others that stay there.
            let x = at.0 - self.glass.x;
            let end = self.row.places.get(self.pins.len()).map_or(0.0, |place| place.x);
            if x < end {
                pin(&mut self.pins, program, true);
            }
        }
    }

    fn click(&mut self, index: usize) -> Reaction {
        let Tile::App { program, target, app, .. } = &self.tiles[index] else {
            return Reaction::None;
        };
        let open = |id: &str| Reaction::Run(Command::Launch(Launch::program(id)));
        match &**program {
            APPS => Reaction::Run(Command::Run(Action::ShowLaunchpad)),
            DOWNLOADS => open(DOWNLOADS_FOLDER),
            id if id.starts_with(TRASH) => open(TRASH_FOLDER),
            _ if app.is_some() => {
                Reaction::Run(Command::Program(program.clone(), Errand::Activate))
            }
            _ => open(&target.clone()),
        }
    }

    pub fn describe(&self, name: &dyn Fn(&str) -> String) -> Value {
        let tile = |(index, tile): (usize, &Tile)| match tile {
            Tile::Separator => json!({ "separator": true }),
            Tile::App { program, is_pinned, app, .. } => json!({
                "name": label(tile, name),
                "program": program.to_string(),
                "pinned": is_pinned,
                "windows": app.as_ref().map_or(0, |app| app.windows.len()),
                "opening": self.opening.contains_key(program),
                "rect": (index < self.row.places.len()).then(|| self.area(index)),
            }),
        };
        json!({
            "visible": self.panel.is_visible(),
            "hidden": self.hidden.end() > 0.0,
            "rect": self.glass.to_pixels(self.scale as f32).offset(self.rect.x, self.rect.y),
            "tiles": self.tiles.iter().enumerate().map(tile).collect::<Vec<_>>(),
        })
    }
}

/// What some input leads to.
#[derive(Clone, Debug, PartialEq)]
pub enum Reaction {
    None,
    Run(Command),
    Menu(Tile, Rect),
}

/// What is written above a tile.
pub fn label(tile: &Tile, name: &dyn Fn(&str) -> String) -> String {
    match tile {
        Tile::Separator => String::new(),
        Tile::App { program, name: own, .. } => match own {
            Some(own) => known_name(program).map_or_else(|| own.clone(), str::to_owned),
            None => name(program),
        },
    }
}

fn draw_icon(
    canvas: &Canvas,
    kit: &Kit,
    target: Option<&str>,
    icons: Icons,
    area: Area,
    opacity: f32,
) {
    match target.and_then(icons) {
        Some(icon) => canvas.moving_image(&icon, area, opacity),
        // Until it is known.
        None => {
            let plate = area.inset(area.w * 0.08);
            canvas.pebble(plate, plate.w * 0.23, kit.ink(0.14));
        }
    }
}

/// A name in a bubble, above a point.
fn draw_label(canvas: &Canvas, kit: &Kit, text: &str, x: f32, bottom: f32) {
    const HEIGHT: f32 = 25.0;
    const ARROW: f32 = 6.0;
    let Some(text) = kit.measure(text, 13.0, Weight::Medium) else { return };
    let w = text.width + 22.0;
    let y = bottom - HEIGHT - ARROW - 2.0;
    let bubble = Area::new(x - w / 2.0, y, w, HEIGHT);
    let tint = kit.theme.surface.alpha(226);
    canvas.soft_shadow(bubble.offset(0.0, 1.5), 8.0, 5.0, 0.24);
    canvas.pebble(bubble, 8.0, tint);
    let tip = bubble.bottom();
    let arrow = [(x - 7.0, tip), (x + 7.0, tip), (x, tip + ARROW)];
    canvas.fill_path(&Path::polygon(&arrow), &Ink::plain(tint));
    canvas.write(&text, bubble, Align::Center, kit.ink(1.0));
}

/// The Finder and the Launchpad, what the taskbar has, then the settings.
fn default_pins(taskbar: &[Pin]) -> Vec<Pin> {
    const SETTINGS: &str = "shell:AppsFolder\\windows.immersivecontrolpanel_cw5n1h2txyewy!\
                            microsoft.windows.immersivecontrolpanel";
    let mut pins = vec![Pin::new(programs::explorer()), Pin::new(APPS)];
    let others = taskbar.iter().cloned().chain([Pin::new(SETTINGS)]);
    for pin in others {
        if !pins.iter().any(|known| is_same(&known.program, &pin.program)) {
            pins.push(pin);
        }
    }
    pins
}
