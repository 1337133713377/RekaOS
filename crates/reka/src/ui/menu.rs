//! Menus of glass, next to what was clicked, that open other menus.

use std::sync::Arc;

use reka_core::bar::Command;
use reka_core::config::Color;
use reka_core::menu::{find, step, Choice, Item};
use reka_core::symbols::Symbol;
use reka_core::theme::Palette;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::pane::{Matter, Pane};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

/// Around the rows.
const PADDING: f32 = 5.0;
const ROW: f32 = 24.0;
const SEPARATOR: f32 = 11.0;
/// Before and after the content of a row.
const INSET: f32 = 9.0;
/// Room for the check marks, then for the symbols, if there are any.
const MARKS: f32 = 17.0;
const SYMBOLS: f32 = 25.0;
/// Between the label and what is on its right, at least.
const GAP: f32 = 30.0;
const NARROWEST: f32 = 170.0;
pub const RADIUS: f32 = 11.0;
/// How far a menu goes over the one that it comes from.
const OVERLAP: f32 = 4.0;
/// From the title to the menu.
const DISTANCE: f64 = 4.0;

/// Where a menu opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum From {
    /// Under a title, or above it at the bottom of the screen: their left sides are aligned.
    Title(Rect),
    /// In the middle of what is below it, or above.
    Middle(Rect),
}

pub struct Menu {
    /// Which one it is, for `rekactl get panel`.
    name: &'static str,
    config: Arc<Config>,
    spot: Spot,
    /// Each one comes from the selected row of the previous one.
    levels: Vec<Level>,
    /// The menu of the selected row must open, with a row selected if this comes from the
    /// keyboard.
    opening: Option<Opening>,
    /// Last position of the mouse, on the screen.
    mouse: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Mouse,
    Keyboard,
}

struct Level {
    panel: Panel,
    items: Vec<Item>,
    /// On the screen, without the shadow.
    rect: Rect,
    /// Where each item is on the screen.
    rows: Vec<Rect>,
    selected: Option<usize>,
    stale: bool,
}

impl Menu {
    pub fn open(
        name: &'static str,
        canvas: &Canvas,
        spot: Spot,
        from: From,
        items: Vec<Item>,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let size = Layout::new(canvas, &items, config).size(spot.scale);
        let gap = (DISTANCE * spot.scale).round() as i32;
        let rect = match from {
            From::Title(title) => spot.work.dropdown(title, size, gap),
            From::Middle(anchor) => spot.work.popup(anchor, size, gap),
        };
        let level = Level::open(canvas, spot, Kind::Focusable, rect, items, config)?;
        let (config, levels) = (config.clone(), vec![level]);
        Ok(Self { name, config, spot, levels, opening: None, mouse: Point::default() })
    }

    /// Opens the menu of the selected row of the last one.
    fn open_child(&mut self, canvas: &Canvas, how: Opening) -> Result<()> {
        let Some(last) = self.levels.last() else { return Ok(()) };
        let Some(row) = last.selected else { return Ok(()) };
        let children = last.items[row].choice().map(|choice| choice.children.clone());
        let Some(children) = children.filter(|children| !children.is_empty()) else {
            return Ok(());
        };
        let Spot { work, scale } = self.spot;
        let size = Layout::new(canvas, &children, &self.config).size(scale);
        let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
        let (overlap, padding) = (pixels(OVERLAP), pixels(PADDING));
        let y = last.rows[row].y - padding;
        let mut x = last.rect.right() - overlap;
        if x + size.w > work.right() {
            x = last.rect.x - size.w + overlap;
        }
        let rect = Rect::new(x, y, size.w, size.h).fit_into(&work);
        let mut level = Level::open(canvas, self.spot, Kind::Bar, rect, children, &self.config)?;
        if how == Opening::Keyboard {
            level.select(step(&level.items, None, true));
            level.draw(canvas, scale, &self.config)?;
        }
        level.panel.set_visible(true);
        self.levels.push(level);
        Ok(())
    }

    /// The menu and the row at a point of the screen.
    fn at(&self, p: Point) -> Option<(usize, Option<usize>)> {
        // The last ones are in front of the others.
        let depth = self.levels.iter().rposition(|level| level.rect.contains(p))?;
        let level = &self.levels[depth];
        let row = level.rows.iter().position(|row| row.contains(p));
        Some((depth, row.filter(|row| level.items[*row].is_enabled())))
    }

    /// Selects a row, and closes the menus that come from another one.
    fn select(&mut self, depth: usize, row: Option<usize>) {
        let level = &mut self.levels[depth];
        if level.selected != row {
            level.select(row);
            self.levels.truncate(depth + 1);
        }
    }

    fn hover(&mut self, p: Point) {
        let before = std::mem::replace(&mut self.mouse, p);
        let Some((depth, row)) = self.at(p) else { return };
        if let Some(child) = self.levels.get(depth + 1) {
            // On its way to the other menu, the mouse goes over some rows.
            let is_right = child.rect.x > self.levels[depth].rect.x;
            let is_leaving = if is_right { p.x > before.x } else { p.x < before.x };
            if is_leaving {
                return;
            }
        }
        self.select(depth, row);
        if depth + 1 == self.levels.len() {
            self.opening = Some(Opening::Mouse);
        }
    }

    fn activate(&self, depth: usize, row: Option<usize>) -> Reaction {
        let level = &self.levels[depth];
        match row.and_then(|row| level.items[row].choice()?.command.clone()) {
            Some(command) => Reaction { close: true, run: Some(command) },
            None => Reaction::default(),
        }
    }

    fn press(&mut self, vk: u8) -> Reaction {
        let depth = self.levels.len() - 1;
        let last = &mut self.levels[depth];
        let has_children =
            last.selected.and_then(|row| last.items[row].choice()).is_some_and(has_children);
        match key(vk) {
            VK_ESCAPE => return Reaction::CLOSE,
            VK_RETURN | VK_SPACE | VK_RIGHT if has_children => {
                self.opening = Some(Opening::Keyboard);
            }
            VK_RETURN | VK_SPACE => return self.activate(depth, self.levels[depth].selected),
            VK_DOWN | VK_UP => {
                let row = step(&last.items, last.selected, key(vk) == VK_DOWN);
                last.select(row);
            }
            VK_HOME | VK_END => {
                let row = step(&last.items, None, key(vk) == VK_HOME);
                last.select(row);
            }
            VK_LEFT if depth > 0 => drop(self.levels.pop()),
            VK_LEFT | VK_RIGHT => {
                let next = Command::NextMenu(key(vk) == VK_RIGHT);
                return Reaction { close: false, run: Some(next) };
            }
            _ => {}
        }
        Reaction::default()
    }
}

fn has_children(choice: &Choice) -> bool {
    !choice.children.is_empty()
}

impl Level {
    fn open(
        canvas: &Canvas,
        spot: Spot,
        kind: Kind,
        rect: Rect,
        items: Vec<Item>,
        config: &Config,
    ) -> Result<Self> {
        let layout = Layout::new(canvas, &items, config);
        let row = |area: Area| area.to_pixels(spot.scale as f32).offset(rect.x, rect.y);
        let mut level = Self {
            panel: Panel::new(kind)?,
            rows: layout.areas().map(row).collect(),
            items,
            rect,
            selected: None,
            stale: true,
        };
        level.draw(canvas, spot.scale, config)?;
        Ok(level)
    }

    fn select(&mut self, row: Option<usize>) {
        self.stale |= row != self.selected;
        self.selected = row;
    }

    fn draw(&mut self, canvas: &Canvas, scale: f64, config: &Config) -> Result<()> {
        if std::mem::take(&mut self.stale) {
            let layout = Layout::new(canvas, &self.items, config);
            let pane = Pane::new(Matter::Menu, RADIUS, &config.theme);
            let (items, selected) = (&self.items, self.selected);
            self.panel.paint_glass(canvas, self.rect, scale, &pane, |canvas| {
                layout.draw(canvas, items, selected, &config.theme);
                Ok(())
            })?;
        }
        Ok(())
    }

    fn describe(&self) -> Value {
        let rows = self.items.iter().zip(&self.rows).enumerate();
        let rows = rows.filter_map(|(row, (item, rect))| {
            let choice = item.choice()?;
            Some(json!({
                "label": choice.label,
                "keys": choice.keys,
                "checked": choice.checked,
                "enabled": item.is_enabled(),
                "has_menu": has_children(choice),
                "selected": self.selected == Some(row),
                "rect": rect,
            }))
        });
        json!({ "rect": self.rect, "rows": rows.collect::<Vec<_>>() })
    }
}

impl View for Menu {
    fn panel(&self) -> &Panel {
        &self.levels[0].panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.levels[0].panel
    }

    /// Points are on the screen, for all the menus to be seen together.
    fn offset(&self, window: HWND) -> Option<Point> {
        let level = self.levels.iter().find(|level| level.panel.hwnd == window)?;
        let origin = level.panel.origin();
        Some(Point { x: level.rect.x + origin.x, y: level.rect.y + origin.y })
    }

    fn is_outside(&self, at: Point) -> bool {
        self.at(at).is_none()
    }

    fn fades(&self) -> bool {
        false
    }

    fn leave(&mut self) -> std::time::Duration {
        self.levels.truncate(1);
        self.panel().set_opacity(0);
        super::CLOSE_DELAY
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        if let Some(how) = self.opening.take() {
            self.open_child(canvas, how)?;
        }
        let (scale, config) = (self.spot.scale, self.config.clone());
        self.levels.iter_mut().try_for_each(|level| level.draw(canvas, scale, &config))
    }

    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Hover(at) | Input::Drag(at) => self.hover(at),
            Input::Leave => {
                // The mouse may be over another menu, and the row stays selected as long as its
                // own menu is open.
                let last = self.levels.len() - 1;
                if self.at(crate::window::cursor()).is_none() {
                    self.levels[last].select(None);
                }
            }
            Input::Click(at) | Input::RightClick(at) => {
                if let Some((depth, row)) = self.at(at) {
                    return self.activate(depth, row);
                }
            }
            Input::Key(vk, _) => return self.press(vk),
            Input::Unit(unit) => {
                if let (Some(letter), Some(last)) =
                    (char::from_u32(unit.into()), self.levels.last_mut())
                {
                    let row = find(&last.items, last.selected, letter).or(last.selected);
                    last.select(row);
                }
            }
            _ => {}
        }
        Reaction::default()
    }

    fn describe(&self) -> Value {
        let mut value = self.levels[0].describe();
        value["panel"] = self.name.into();
        value["menus"] = self.levels[1..].iter().map(Level::describe).collect();
        value
    }
}

// ----- Drawing -----

struct Line {
    label: Option<Text>,
    keys: Option<Text>,
}

/// Every text measured.
pub struct Layout {
    lines: Vec<Line>,
    heights: Vec<f32>,
    /// Where the labels start.
    start: f32,
    has_marks: bool,
    width: f32,
}

impl Layout {
    pub fn new(canvas: &Canvas, items: &[Item], config: &Config) -> Self {
        let (family, size) = (config.bar.font.as_str(), config.bar.font_size);
        let font = Font { family, size, weight: Weight::Normal };
        let line = |item: &Item| Line {
            label: item.choice().and_then(|choice| canvas.text(&choice.label, font)),
            keys: item.choice().and_then(|choice| canvas.text(choice.keys.as_deref()?, font)),
        };
        let lines: Vec<Line> = items.iter().map(line).collect();
        let any = |f: fn(&Choice) -> bool| items.iter().filter_map(Item::choice).any(f);
        let has_marks = any(|choice| choice.checked.is_some());
        let has_symbols = any(|choice| choice.symbol.is_some());
        let start =
            INSET + if has_marks { MARKS } else { 0.0 } + if has_symbols { SYMBOLS } else { 0.0 };
        let has_right = any(|choice| choice.keys.is_some() || has_children(choice));
        let width = |line: &Line| {
            let text = |text: &Option<Text>| text.as_ref().map_or(0.0, |text| text.width);
            start + text(&line.label) + if has_right { GAP } else { 0.0 } + text(&line.keys) + INSET
        };
        let widest = lines.iter().map(width).fold(0.0, f32::max) + 2.0 * PADDING;
        let height = |item: &Item| if item.choice().is_some() { ROW } else { SEPARATOR };
        let heights = items.iter().map(height).collect();
        Self { lines, heights, start, has_marks, width: widest.max(NARROWEST).ceil() }
    }

    /// In pixels.
    pub fn size(&self, scale: f64) -> Size {
        let height = self.heights.iter().sum::<f32>() + 2.0 * PADDING;
        let pixels = |v: f32| (f64::from(v) * scale).ceil() as i32;
        Size { w: pixels(self.width), h: pixels(height) }
    }

    fn areas(&self) -> impl Iterator<Item = Area> + '_ {
        let mut y = PADDING;
        self.heights.iter().map(move |h| {
            let area = Area::new(PADDING, y, self.width - 2.0 * PADDING, *h);
            y += h;
            area
        })
    }

    pub fn draw(&self, canvas: &Canvas, items: &[Item], selected: Option<usize>, theme: &Palette) {
        const WHITE: Color = Color { r: 255, g: 255, b: 255 };
        for (row, ((item, line), area)) in
            items.iter().zip(&self.lines).zip(self.areas()).enumerate()
        {
            let Some(choice) = item.choice() else {
                let y = area.y + (area.h - 1.0) / 2.0;
                let line = Area::new(area.x + INSET, y, area.w - 2.0 * INSET, 1.0);
                canvas.fill(line, 0.0, theme.text.alpha(36));
                continue;
            };
            let (mut text, mut discreet) = (theme.text.alpha(255), theme.text.alpha(130));
            if selected == Some(row) {
                canvas.pebble(area, RADIUS - PADDING, theme.accent);
                (text, discreet) = (WHITE.alpha(255), WHITE.alpha(200));
            } else if !item.is_enabled() {
                (text, discreet) = (theme.text.alpha(80), theme.text.alpha(60));
            }
            let square = |x: f32, side: f32| {
                Area::new(area.x + x, area.y + (area.h - side) / 2.0, side, side)
            };
            if choice.checked == Some(true) {
                canvas.symbol(Symbol::Check, square(INSET - 3.0, 13.0), text);
            }
            if let Some(symbol) = choice.symbol {
                let x = INSET + if self.has_marks { MARKS } else { 0.0 };
                canvas.symbol(symbol, square(x, 15.0), text);
            }
            let inner = Area { x: area.x + self.start, w: area.w - self.start - INSET, ..area };
            if let Some(label) = &line.label {
                canvas.write(label, inner, Align::Left, text);
            }
            if has_children(choice) {
                canvas.symbol(Symbol::Right, square(area.w - INSET - 9.0, 10.0), discreet);
            } else if let Some(keys) = &line.keys {
                canvas.write(keys, inner, Align::Right, discreet);
            }
        }
    }
}
