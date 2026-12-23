//! A menu, next to what was clicked.

use std::sync::Arc;

use reka_core::bar::Command;
use reka_core::theme::readable;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_RETURN, VK_SPACE, VK_UP,
};

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const PADDING: f32 = 6.0;
const ROW_HEIGHT: f32 = 32.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
/// Room for the icon, before the label.
const ICON_WIDTH: f32 = 34.0;
/// Between the label and the shortcut, at least.
const GAP: f32 = 28.0;
const END: f32 = 12.0;
const RADIUS: f32 = 10.0;
/// Between the menu and what it belongs to.
const DISTANCE: f64 = 6.0;

const CHECK: &str = "\u{e73e}";

pub enum Item {
    Separator,
    Choice(Choice),
}

pub struct Choice {
    /// From the icon font of Windows. Options show a check mark instead.
    pub icon: &'static str,
    pub label: String,
    /// The shortcut that does the same.
    pub keys: Option<String>,
    /// Whether the option is on.
    pub checked: Option<bool>,
    pub command: Command,
}

impl Item {
    fn choice(&self) -> Option<&Choice> {
        match self {
            Self::Choice(choice) => Some(choice),
            Self::Separator => None,
        }
    }

    fn height(&self) -> f32 {
        if self.choice().is_some() {
            ROW_HEIGHT
        } else {
            SEPARATOR_HEIGHT
        }
    }
}

pub struct Menu {
    /// Which one it is, for `rekactl get panel`.
    name: &'static str,
    panel: Panel,
    config: Arc<Config>,
    scale: f64,
    rect: Rect,
    items: Vec<Item>,
    /// Where each item is, in pixels from the corner of the window.
    rows: Vec<Rect>,
    selected: Option<usize>,
    stale: bool,
}

impl Menu {
    /// `anchor` is what was clicked.
    pub fn open(
        name: &'static str,
        canvas: &Canvas,
        spot: Spot,
        anchor: Rect,
        items: Vec<Item>,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let layout = Layout::new(canvas, &items, config);
        let size = layout.size(spot.scale);
        let distance = (DISTANCE * spot.scale).round() as i32;
        let mut menu = Self {
            name,
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            scale: spot.scale,
            rect: spot.work.popup(anchor, size, distance),
            rows: layout.areas().map(|area| area.to_pixels(spot.scale as f32)).collect(),
            items,
            selected: None,
            stale: true,
        };
        menu.draw(canvas)?;
        Ok(menu)
    }

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        if std::mem::take(&mut self.stale) {
            let layout = Layout::new(canvas, &self.items, &self.config);
            let background = Default::default();
            self.panel.paint(canvas, self.rect, self.scale, background, |canvas| {
                layout.draw(canvas, &self.items, self.selected, &self.config);
                Ok(())
            })?;
        }
        Ok(())
    }

    fn at(&self, p: Point) -> Option<usize> {
        let row = self.rows.iter().position(|row| row.contains(p))?;
        self.items[row].choice().map(|_| row)
    }

    fn select(&mut self, row: Option<usize>) {
        self.stale |= row != self.selected;
        self.selected = row;
    }

    /// The next choice in one direction, starting over at the end.
    fn step(&mut self, forward: bool) {
        let count = self.items.len();
        let start = match (self.selected, forward) {
            (Some(row), _) => row,
            (None, true) => count - 1,
            (None, false) => 0,
        };
        let next = |by: usize| (start + if forward { by } else { count - by }) % count;
        let row = (1..=count).map(next).find(|row| self.items[*row].choice().is_some());
        self.select(row);
    }

    fn activate(&self, row: Option<usize>) -> Reaction {
        match row.and_then(|row| self.items[row].choice()) {
            Some(choice) => Reaction { close: true, run: Some(choice.command.clone()) },
            None => Reaction::default(),
        }
    }
}

impl View for Menu {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        self.draw(canvas)
    }

    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Hover(at) => self.select(self.at(at)),
            Input::Leave => self.select(None),
            Input::Click(at) | Input::RightClick(at) => return self.activate(self.at(at)),
            Input::Key(vk, _) => match key(vk) {
                VK_ESCAPE => return Reaction::CLOSE,
                VK_RETURN | VK_SPACE => return self.activate(self.selected),
                VK_DOWN => self.step(true),
                VK_UP => self.step(false),
                VK_HOME => {
                    self.selected = None;
                    self.step(true);
                }
                VK_END => {
                    self.selected = None;
                    self.step(false);
                }
                _ => {}
            },
            _ => {}
        }
        Reaction::default()
    }

    fn is_clickable(&self, at: Point) -> bool {
        self.at(at).is_some()
    }

    fn describe(&self) -> Value {
        let choices = self.items.iter().zip(&self.rows).enumerate();
        let rows = choices.filter_map(|(row, (item, area))| {
            let choice = item.choice()?;
            Some(json!({
                "label": choice.label,
                "keys": choice.keys,
                "checked": choice.checked,
                "selected": self.selected == Some(row),
                "rect": Rect { x: self.rect.x + area.x, y: self.rect.y + area.y, ..*area },
            }))
        });
        json!({ "panel": self.name, "rect": self.rect, "rows": rows.collect::<Vec<_>>() })
    }
}

// ----- Drawing -----

struct Line {
    icon: Option<Text>,
    label: Option<Text>,
    keys: Option<Text>,
}

/// Every text measured.
pub struct Layout {
    lines: Vec<Line>,
    heights: Vec<f32>,
    width: f32,
}

impl Layout {
    pub fn new(canvas: &Canvas, items: &[Item], config: &Config) -> Self {
        let (family, size) = (config.bar.font.as_str(), config.bar.font_size);
        let line = |item: &Item| {
            let Some(choice) = item.choice() else {
                return Line { icon: None, label: None, keys: None };
            };
            let icon = match choice.checked {
                Some(true) => CHECK,
                Some(false) => "",
                None => choice.icon,
            };
            let keys = choice.keys.as_deref().unwrap_or_default();
            let small = Font { family, size: size * 0.9, weight: Weight::Normal };
            Line {
                icon: canvas.icon(icon, size * 1.1),
                label: canvas.text(&choice.label, Font { family, size, weight: Weight::Normal }),
                keys: canvas.text(keys, small),
            }
        };
        let lines: Vec<Line> = items.iter().map(line).collect();
        let width = |line: &Line| {
            let text = |t: &Option<Text>| t.as_ref().map_or(0.0, |t| t.width);
            ICON_WIDTH + text(&line.label) + GAP + text(&line.keys) + END
        };
        Self {
            width: lines.iter().map(width).fold(0.0, f32::max) + 2.0 * PADDING,
            heights: items.iter().map(Item::height).collect(),
            lines,
        }
    }

    fn height(&self) -> f32 {
        self.heights.iter().sum::<f32>() + 2.0 * PADDING
    }

    /// In pixels.
    pub fn size(&self, scale: f64) -> Size {
        let pixels = |v: f32| (f64::from(v) * scale).ceil() as i32;
        Size { w: pixels(self.width), h: pixels(self.height()) }
    }

    fn areas(&self) -> impl Iterator<Item = Area> + '_ {
        let mut y = PADDING;
        self.heights.iter().map(move |h| {
            let area = Area::new(PADDING, y, self.width - 2.0 * PADDING, *h);
            y += h;
            area
        })
    }

    pub fn draw(&self, canvas: &Canvas, items: &[Item], selected: Option<usize>, config: &Config) {
        let theme = &config.theme;
        let whole = Area::new(0.0, 0.0, self.width, self.height());
        canvas.fill(whole, RADIUS, theme.surface.alpha(0xfc));
        canvas.outline(whole, RADIUS, 1.0, theme.overlay);
        for (row, ((item, line), area)) in
            items.iter().zip(&self.lines).zip(self.areas()).enumerate()
        {
            if item.choice().is_none() {
                let y = area.y + area.h / 2.0 - 0.5;
                canvas.fill(Area { y, h: 1.0, ..area.inset(6.0) }, 0.0, theme.overlay);
                continue;
            }
            let (mut text, mut discreet) = (theme.text, theme.muted);
            if selected == Some(row) {
                canvas.fill(area, RADIUS - 4.0, theme.accent);
                text = readable(theme.accent, theme.surface, theme.text);
                discreet = text;
            }
            if let Some(icon) = &line.icon {
                canvas.write(icon, Area { w: ICON_WIDTH, ..area }, Align::Center, text);
            }
            let inner = Area { x: area.x + ICON_WIDTH, w: area.w - ICON_WIDTH - END, ..area };
            if let Some(label) = &line.label {
                canvas.write(label, inner, Align::Left, text);
            }
            if let Some(keys) = &line.keys {
                canvas.write(keys, inner, Align::Right, discreet);
            }
        }
    }
}
