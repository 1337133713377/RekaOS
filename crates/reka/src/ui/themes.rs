//! Where to choose a theme. Everything takes its colors at once, until one of them is kept.

use std::sync::Arc;

use reka_core::bar::Command;
use reka_core::config::{Color, Paint};
use reka_core::theme::{Palette, Theme};
use reka_core::tints::Tints;
use reka_core::{Action, Config, Direction, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;

use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};
use crate::{send, Event};

const PADDING: f32 = 20.0;
const TITLE_HEIGHT: f32 = 40.0;
/// Of the small desktop that shows each theme, and of its name under it.
const CARD_WIDTH: f32 = 148.0;
const CARD_HEIGHT: f32 = 86.0;
const NAME_HEIGHT: f32 = 28.0;
const GAP: f32 = 14.0;
const RADIUS: f32 = 14.0;
const MOST_COLUMNS: usize = 6;
const LEAST_COLUMNS: usize = 2;
/// Part of the screen that is never covered.
const MARGIN: f32 = 0.04;

/// Where the themes are, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub scale: f64,
    columns: usize,
}

impl Layout {
    pub fn new(spot: Spot) -> Self {
        let logical = |v: i32| (f64::from(v) / spot.scale) as f32 * (1.0 - MARGIN);
        let (w, h) = (logical(spot.work.w), logical(spot.work.h));
        let columns = ((w - 2.0 * PADDING + GAP) / (CARD_WIDTH + GAP)) as usize;
        let columns = columns.clamp(LEAST_COLUMNS, MOST_COLUMNS);
        let whole = Self { scale: spot.scale, columns };
        // Smaller, if this is not enough.
        let (needed_w, needed_h) = whole.extent();
        let part = (w / needed_w).min(h / needed_h).min(1.0);
        Self { scale: spot.scale * f64::from(part), ..whole }
    }

    fn extent(self) -> (f32, f32) {
        let rows = Theme::ALL.len().div_ceil(self.columns) as f32;
        let w = 2.0 * PADDING + self.columns as f32 * (CARD_WIDTH + GAP) - GAP;
        let h = 2.0 * PADDING + TITLE_HEIGHT + rows * (CARD_HEIGHT + NAME_HEIGHT + GAP) - GAP;
        (w, h)
    }

    pub fn size(self) -> Size {
        let (w, h) = self.extent();
        let pixels = |v: f32| (f64::from(v) * self.scale).round() as i32;
        Size { w: pixels(w), h: pixels(h) }
    }

    /// Of the desktop and of the name.
    fn card(self, index: usize) -> Area {
        let (column, row) = ((index % self.columns) as f32, (index / self.columns) as f32);
        Area::new(
            PADDING + column * (CARD_WIDTH + GAP),
            PADDING + TITLE_HEIGHT + row * (CARD_HEIGHT + NAME_HEIGHT + GAP),
            CARD_WIDTH,
            CARD_HEIGHT + NAME_HEIGHT,
        )
    }

    fn theme_at(self, at: Point) -> Option<Theme> {
        let cards = Theme::ALL.into_iter().enumerate();
        let contains = |i: usize| self.card(i).to_pixels(self.scale as f32).contains(at);
        cards.filter(|(i, _)| contains(*i)).map(|(_, theme)| theme).next()
    }
}

/// What changes in the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// In the configuration file.
    pub kept: Theme,
    pub chosen: Theme,
    pub hovered: Option<Theme>,
    /// Of the wallpaper, once they are known.
    pub tints: Option<Tints>,
}

pub struct Themes {
    panel: Panel,
    config: Arc<Config>,
    layout: Layout,
    rect: Rect,
    look: Look,
    drawn: Option<Look>,
    /// Turns of the wheel, not yet acted upon.
    wheel: i32,
}

impl Themes {
    pub(super) fn open(
        canvas: &Canvas,
        spot: Spot,
        live: &Live,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let layout = Layout::new(spot);
        let kept = config.theme_name;
        let mut themes = Self {
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            layout,
            rect: spot.work.centered(layout.size()),
            look: Look { kept, chosen: kept, hovered: None, tints: live.tints.copied() },
            drawn: None,
            wheel: 0,
        };
        themes.draw(canvas)?;
        Ok(themes)
    }

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        if self.drawn != Some(self.look) {
            let (layout, look, config) = (self.layout, self.look, &self.config);
            let background = Default::default();
            self.panel.paint(canvas, self.rect, layout.scale, background, |canvas| {
                draw(canvas, layout, &look, config)
            })?;
            self.drawn = Some(look);
        }
        Ok(())
    }

    fn choose(&mut self, theme: Theme) {
        if self.look.chosen != theme {
            self.look.chosen = theme;
            send(Event::TryTheme(Some(theme)));
        }
    }

    fn step(&mut self, by: isize) {
        self.choose(self.look.chosen.plus(by));
    }

    fn keep(&self) -> Reaction {
        let action = Action::SetTheme(self.look.chosen);
        Reaction { close: true, run: Some(Command::Run(action)) }
    }

    /// Goes to the next theme with this initial.
    fn seek(&mut self, unit: u16) {
        let Some(typed) = char::from_u32(unit.into()).filter(|c| c.is_alphabetic()) else { return };
        let starts = |theme: &Theme| {
            let name = theme.label().to_lowercase();
            name.starts_with(&typed.to_lowercase().to_string())
        };
        let mut all = (1..=Theme::ALL.len()).map(|by| self.look.chosen.plus(by as isize));
        if let Some(theme) = all.find(starts) {
            self.choose(theme);
        }
    }
}

impl Drop for Themes {
    /// Whatever the reason: nothing changes for a theme that was kept.
    fn drop(&mut self) {
        send(Event::TryTheme(None));
    }
}

impl View for Themes {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn refresh(&mut self, canvas: &Canvas, live: &Live) -> Result<()> {
        self.look.tints = live.tints.copied();
        self.draw(canvas)
    }

    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Hover(at) => self.look.hovered = self.layout.theme_at(at),
            Input::Leave => self.look.hovered = None,
            Input::Click(at) => match self.layout.theme_at(at) {
                Some(theme) if theme == self.look.chosen => return self.keep(),
                Some(theme) => self.choose(theme),
                None => {}
            },
            Input::Wheel(delta, _) => {
                // Touchpads send many small steps.
                self.wheel += delta;
                let steps = self.wheel / WHEEL_DELTA as i32;
                self.wheel %= WHEEL_DELTA as i32;
                self.step(-steps as isize);
            }
            Input::Key(vk, mods) => {
                let towards = |dir| self.look.chosen.towards(dir, self.layout.columns);
                match key(vk) {
                    VK_ESCAPE => return Reaction::CLOSE,
                    VK_RETURN | VK_SPACE => return self.keep(),
                    VK_LEFT => self.choose(towards(Direction::Left)),
                    VK_RIGHT => self.choose(towards(Direction::Right)),
                    VK_UP => self.choose(towards(Direction::Up)),
                    VK_DOWN => self.choose(towards(Direction::Down)),
                    VK_TAB => self.step(if mods.shift { -1 } else { 1 }),
                    VK_HOME => self.choose(Theme::ALL[0]),
                    VK_END => self.choose(Theme::ALL[0].plus(-1)),
                    _ => {}
                }
            }
            Input::Unit(unit) => self.seek(unit),
            _ => {}
        }
        Reaction::default()
    }

    fn is_clickable(&self, at: Point) -> bool {
        self.layout.theme_at(at).is_some()
    }

    fn describe(&self) -> Value {
        let themes = Theme::ALL.into_iter().enumerate().map(|(i, theme)| {
            let card = self.layout.card(i).to_pixels(self.layout.scale as f32);
            let rect = Rect { x: self.rect.x + card.x, y: self.rect.y + card.y, ..card };
            json!({ "name": theme.to_string(), "label": theme.label(), "rect": rect })
        });
        json!({
            "panel": "themes",
            "rect": self.rect,
            "kept": self.look.kept.to_string(),
            "chosen": self.look.chosen.to_string(),
            "knows_wallpaper": self.look.tints.is_some(),
            "themes": themes.collect::<Vec<_>>(),
        })
    }
}

/// Draws the whole panel, with the colors of the chosen theme.
pub fn draw(canvas: &Canvas, layout: Layout, look: &Look, config: &Config) -> Result<()> {
    let family = config.bar.font.as_str();
    let theme = look.chosen.colors(look.tints.as_ref());
    let (w, h) = layout.extent();
    let whole = Area::new(0.0, 0.0, w, h);
    canvas.fill(whole, RADIUS, theme.surface.alpha(0xfc));
    canvas.outline(whole, RADIUS, 1.0, theme.overlay);

    let line = Area::new(PADDING, PADDING - 4.0, w - 2.0 * PADDING, TITLE_HEIGHT - 12.0);
    let title = Font { family, size: 16.0, weight: Weight::Bold };
    if let Some(title) = canvas.text("Thèmes", title) {
        canvas.write(&title, line, Align::Left, theme.text);
    }
    let small = Font { family, size: 12.0, weight: Weight::Normal };
    if let Some(hint) = canvas.text("Entrée pour garder, Échap pour annuler", small) {
        canvas.write(&hint, line, Align::Right, theme.muted);
    }

    for (i, name) in Theme::ALL.into_iter().enumerate() {
        let card = layout.card(i);
        let desktop = Area { h: CARD_HEIGHT, ..card };
        draw_desktop(canvas, desktop, &name.colors(look.tints.as_ref()))?;
        let is_chosen = name == look.chosen;
        if is_chosen {
            canvas.outline(desktop.inset(-4.0), 11.0, 2.0, theme.accent);
        } else if look.hovered == Some(name) {
            canvas.outline(desktop.inset(-4.0), 11.0, 2.0, theme.overlay);
        }
        let weight = if is_chosen { Weight::Bold } else { Weight::Normal };
        let label = canvas.text(&name.label(), Font { family, size: 12.5, weight });
        let line = Area { y: desktop.bottom() + 5.0, h: NAME_HEIGHT - 5.0, ..card };
        let Some(label) = label else { continue };
        let tint = if is_chosen { theme.text } else { theme.muted };
        canvas.write(&label, line, Align::Center, tint);
        if name == look.kept {
            let left = line.x + (line.w - label.width.min(line.w)) / 2.0 - 11.0;
            let dot = Area::new(left, line.y + line.h / 2.0 - 2.5, 5.0, 5.0);
            canvas.fill(dot, 2.5, theme.accent);
        }
    }
    Ok(())
}

/// What everything looks like with a theme: a bar, a window with the focus, and another one.
fn draw_desktop(canvas: &Canvas, area: Area, theme: &Palette) -> Result<()> {
    canvas.fill(area, 8.0, theme.base);
    canvas.outline(area, 8.0, 1.0, theme.overlay.alpha(0x90));
    let at = |x: f32, y: f32, w: f32, h: f32| Area::new(area.x + x, area.y + y, w, h);
    for (x, w) in [(7.0, 30.0), (58.0, 32.0), (113.0, 28.0)] {
        canvas.fill(at(x, 6.0, w, 9.0), 4.5, theme.surface);
    }
    canvas.fill(at(9.0, 8.0, 11.0, 5.0), 2.5, theme.accent);
    canvas.fill(at(23.0, 9.0, 3.0, 3.0), 1.5, theme.muted);
    canvas.fill(at(29.0, 9.0, 3.0, 3.0), 1.5, theme.muted);
    canvas.fill(at(63.0, 9.0, 22.0, 3.0), 1.5, theme.text);
    canvas.fill(at(118.0, 9.0, 18.0, 3.0), 1.5, theme.muted);

    let window = |x: f32, w: f32| at(x, 21.0, w, CARD_HEIGHT - 28.0);
    let (left, right) = (window(7.0, 80.0), window(92.0, 49.0));
    for area in [left, right] {
        canvas.fill(area, 4.0, theme.surface);
    }
    let gradient = Paint { from: theme.accent.into(), to: theme.accent2.into() };
    canvas.outline_gradient(left, 4.0, 1.8, gradient, 45.0)?;
    canvas.outline(right, 4.0, 1.4, theme.overlay);
    let write = |y: f32, parts: &[(f32, f32, Color)]| {
        for (x, w, color) in parts {
            canvas.fill(at(*x, 21.0 + y, *w, 3.2), 1.6, *color);
        }
    };
    write(9.0, &[(14.0, 16.0, theme.accent), (33.0, 34.0, theme.text)]);
    write(17.0, &[(14.0, 48.0, theme.muted)]);
    write(25.0, &[(20.0, 20.0, theme.accent2), (43.0, 30.0, theme.text)]);
    write(33.0, &[(20.0, 34.0, theme.text)]);
    write(41.0, &[(14.0, 26.0, theme.muted), (43.0, 14.0, theme.warning)]);
    write(9.0, &[(98.0, 26.0, theme.text)]);
    write(17.0, &[(98.0, 36.0, theme.muted)]);
    write(25.0, &[(98.0, 18.0, theme.muted)]);
    Ok(())
}
