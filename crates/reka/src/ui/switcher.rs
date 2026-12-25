//! The applications that are open, in the middle of the screen, for as long as Alt is held.
//!
//! It never has the keyboard: the hook gives it the keys. Whatever happens to it, the window that
//! had the focus still has it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::apps::Running;
use reka_core::image::Image;
use reka_core::{Config, Point, Rect};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_H, VK_LEFT, VK_Q, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};

use super::canvas::{Align, Area, Canvas, Weight};
use super::kit::Kit;
use super::pane::{Matter, Pane};
use super::panel::{Kind, Panel};
use super::{key, set_cursor, Input, Shape, Spot};

/// Of the icons, at most, and around them.
const ICON: f32 = 96.0;
const AROUND: f32 = 9.0;
const PADDING: f32 = 18.0;
/// For the name, below.
const NAME: f32 = 26.0;
const RADIUS: f32 = 30.0;
/// Part of the width of the screen that it can take.
const WIDEST: f64 = 0.92;
/// Someone who only presses the keys once and quickly knows where to go.
const DELAY: Duration = Duration::from_millis(140);

/// What the keyboard says.
#[derive(Clone, Debug, PartialEq)]
pub enum Switch {
    /// To the next application, or to the previous one, among these.
    Step(bool, Vec<Running>),
    /// Something else was pressed meanwhile.
    Key(u8),
    /// The keys are released.
    Done,
}

/// What to do about an application.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing yet.
    Stay,
    Cancel,
    Go(Arc<str>),
    Hide(Arc<str>),
    Quit(Arc<str>),
}

pub struct Switcher {
    pub panel: Panel,
    config: Arc<Config>,
    spot: Spot,
    apps: Vec<Running>,
    selected: usize,
    opened: Instant,
    rect: Rect,
    /// Side of an icon, in logical pixels.
    icon: f32,
    drawn: Option<Look>,
}

#[derive(PartialEq)]
struct Look {
    rect: Rect,
    selected: usize,
    name: String,
    icons: Vec<Option<u64>>,
}

/// Finds the icon and the name of a program.
pub type Programs<'a> = (&'a dyn Fn(&str) -> Option<Arc<Image>>, &'a dyn Fn(&str) -> String);

impl Switcher {
    /// The applications come with the one that was used last first.
    pub fn new(
        spot: Spot,
        apps: Vec<Running>,
        forward: bool,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let mut switcher = Self {
            panel: Panel::new(Kind::Bar)?,
            config: config.clone(),
            spot,
            selected: 0,
            opened: Instant::now(),
            rect: Rect::default(),
            icon: ICON,
            apps,
            drawn: None,
        };
        // From the desktop, the first one is already somewhere else.
        let is_there =
            switcher.apps.first().is_some_and(|app| app.windows.iter().any(|w| w.focused));
        if is_there || !forward {
            switcher.step(forward);
        }
        switcher.arrange();
        Ok(switcher)
    }

    /// Makes room for all of them.
    fn arrange(&mut self) {
        let scale = self.spot.scale;
        let count = self.apps.len().max(1) as f32;
        let room = (f64::from(self.spot.work.w) * WIDEST / scale) as f32 - 2.0 * PADDING;
        self.icon = (room / count - 2.0 * AROUND).clamp(24.0, ICON).floor();
        let cell = self.icon + 2.0 * AROUND;
        let (w, h) = (count * cell + 2.0 * PADDING, cell + PADDING + NAME + 8.0);
        let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
        let (w, h) = (pixels(w), pixels(h));
        let work = self.spot.work;
        self.rect = Rect::new(work.x + (work.w - w) / 2, work.y + (work.h - h) / 2, w, h);
    }

    fn at(&self, p: Point) -> Option<usize> {
        // The shadow is a part of the window.
        let origin = self.panel.origin();
        let p = Point { x: p.x + origin.x, y: p.y + origin.y };
        let scale = self.spot.scale as f32;
        (0..self.apps.len()).find(|index| cell(self.icon, *index).to_pixels(scale).contains(p))
    }

    // ----- Input -----

    pub fn step(&mut self, forward: bool) {
        let count = self.apps.len().max(1);
        self.selected = (self.selected + if forward { 1 } else { count - 1 }) % count;
    }

    fn program(&self) -> Option<Arc<str>> {
        self.apps.get(self.selected).map(|app| app.program.clone())
    }

    /// Where the keys are released.
    pub fn finish(&self) -> Outcome {
        let is_there = |app: &Running| app.windows.iter().any(|window| window.focused);
        match self.apps.get(self.selected) {
            Some(app) if !is_there(app) => Outcome::Go(app.program.clone()),
            _ => Outcome::Cancel,
        }
    }

    pub fn press(&mut self, vk: u8) -> Outcome {
        match key(vk) {
            VK_ESCAPE => return Outcome::Cancel,
            VK_RETURN | VK_SPACE => return self.finish(),
            VK_RIGHT | VK_DOWN => self.step(true),
            VK_LEFT | VK_UP => self.step(false),
            VK_H => return self.program().map_or(Outcome::Stay, Outcome::Hide),
            VK_Q => {
                // It stays there with the others.
                let Some(program) = self.program() else { return Outcome::Cancel };
                self.apps.remove(self.selected);
                self.selected = self.selected.min(self.apps.len().saturating_sub(1));
                self.arrange();
                return Outcome::Quit(program);
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub(super) fn handle(&mut self, input: Input) -> Outcome {
        match input {
            Input::Hover(at) => {
                set_cursor(self.panel.hwnd, Shape::Arrow);
                if let Some(index) = self.at(at) {
                    self.selected = index;
                }
            }
            Input::Click(at) => {
                if let Some(index) = self.at(at) {
                    self.selected = index;
                    return self.finish();
                }
            }
            Input::Wheel(delta, _) if delta != 0 => self.step(delta < 0),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// Whether it is there for long enough to know that nobody holds the keys anymore.
    pub fn is_late(&self) -> bool {
        self.opened.elapsed() > 2 * DELAY
    }

    // ----- Drawing -----

    /// When it appears.
    pub fn due(&self) -> Option<Instant> {
        (!self.panel.is_visible()).then(|| self.opened + DELAY)
    }

    pub fn refresh(&mut self, canvas: &Canvas, (icon, name): Programs) -> Result<()> {
        if self.opened.elapsed() < DELAY {
            return Ok(());
        }
        let name = self.program().map(|program| name(&program)).unwrap_or_default();
        let icons: Vec<Option<Arc<Image>>> =
            self.apps.iter().map(|app| icon(&app.program)).collect();
        let look = Look {
            rect: self.rect,
            selected: self.selected,
            name,
            icons: icons.iter().map(|icon| Some(icon.as_ref()?.id())).collect(),
        };
        if self.drawn.as_ref() != Some(&look) {
            let pane = Pane::new(Matter::Panel, RADIUS, &self.config.theme);
            let width = (f64::from(self.rect.w) / self.spot.scale) as f32;
            let (rect, scale, side) = (self.rect, self.spot.scale, self.icon);
            self.panel.paint_glass(canvas, rect, scale, &pane, |canvas| {
                paint(&Kit::new(canvas, &self.config), (width, side), &look, &icons);
                Ok(())
            })?;
            self.drawn = Some(look);
        }
        self.panel.set_visible(true);
        Ok(())
    }

    /// For `rekactl get panel`, like the others.
    pub fn describe(&self, name: &dyn Fn(&str) -> String) -> Value {
        let app = |(index, app): (usize, &Running)| {
            let rect = cell(self.icon, index).to_pixels(self.spot.scale as f32);
            json!({
                "name": name(&app.program),
                "program": app.program.to_string(),
                "selected": index == self.selected,
                "rect": rect.offset(self.rect.x, self.rect.y),
            })
        };
        json!({
            "panel": "switcher",
            "visible": self.panel.is_visible(),
            "rect": self.rect,
            "apps": self.apps.iter().enumerate().map(app).collect::<Vec<_>>(),
        })
    }
}

/// The place of an application, in logical pixels.
fn cell(icon: f32, index: usize) -> Area {
    let side = icon + 2.0 * AROUND;
    Area::new(PADDING + index as f32 * side, PADDING, side, side)
}

/// `width` is the one of the glass, and `side` the one of an icon.
fn paint(kit: &Kit, (width, side): (f32, f32), look: &Look, icons: &[Option<Arc<Image>>]) {
    let canvas = kit.canvas;
    for (index, icon) in icons.iter().enumerate() {
        let cell = cell(side, index);
        if index == look.selected {
            canvas.pebble(cell, 20.0, kit.ink(0.15));
            canvas.edge(cell, 20.0, 1.0, kit.ink(0.12));
        }
        let area = cell.inset(AROUND);
        match icon {
            Some(icon) => canvas.image(icon, area, 0.0),
            None => canvas.pebble(area.inset(area.w * 0.07), area.w * 0.2, kit.ink(0.14)),
        }
    }
    // Under its icon, without going out of the glass.
    let Some(text) = kit.measure(&look.name, 14.0, Weight::Medium) else { return };
    let cell = cell(side, look.selected);
    let w = text.width.min(width - 24.0) + 1.0;
    let x = (cell.x + (cell.w - w) / 2.0).clamp(12.0, (width - 12.0 - w).max(12.0));
    canvas.write(&text, Area::new(x, cell.bottom() + 2.0, w, NAME), Align::Center, kit.ink(1.0));
}
