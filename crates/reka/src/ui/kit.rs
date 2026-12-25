//! Parts that several panels have in common: titles, sliders, buttons.

use reka_core::config::{Color, Rgba};
use reka_core::symbols::Symbol;
use reka_core::theme::Palette;
use reka_core::Config;

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::pane::{Matter, Pane};

/// Of the corners of the panels.
pub const RADIUS: f32 = 18.0;
/// Between a panel and what opened it, in logical pixels.
pub const DISTANCE: f64 = 7.0;

pub const WHITE: Color = Color { r: 255, g: 255, b: 255 };
pub const BLACK: Color = Color { r: 0, g: 0, b: 0 };
/// What is written on white, whatever the theme is.
const GRAY: Color = Color { r: 0x6e, g: 0x6e, b: 0x73 };

pub fn pane(theme: &Palette) -> Pane {
    Pane::new(Matter::Panel, RADIUS, theme)
}

/// Draws with the font and the colors of the configuration, in logical pixels.
#[derive(Clone, Copy)]
pub struct Kit<'a> {
    pub canvas: &'a Canvas,
    pub theme: &'a Palette,
    family: &'a str,
}

impl<'a> Kit<'a> {
    pub fn new(canvas: &'a Canvas, config: &'a Config) -> Self {
        Self { canvas, theme: &config.theme, family: &config.bar.font }
    }

    pub fn font(&self, size: f32, weight: Weight) -> Font<'a> {
        Font { family: self.family, size, weight }
    }

    pub fn measure(&self, text: &str, size: f32, weight: Weight) -> Option<Text> {
        self.canvas.text(text, self.font(size, weight))
    }

    /// The color of the texts, or the same a little fainter.
    pub fn ink(&self, part: f32) -> Rgba {
        self.theme.text.alpha((part * 255.0).round() as u8)
    }

    pub fn write(
        &self,
        text: &str,
        (size, weight): (f32, Weight),
        area: Area,
        align: Align,
        tint: impl Into<Rgba>,
    ) {
        self.canvas.print(text, self.font(size, weight), area, align, tint);
    }

    pub fn title(&self, text: &str, area: Area) {
        self.write(text, (13.0, Weight::Bold), area, Align::Left, self.theme.text);
    }

    /// Above a part of a panel.
    pub fn heading(&self, text: &str, area: Area) {
        self.write(text, (11.5, Weight::Bold), area, Align::Left, self.ink(0.55));
    }

    pub fn separator(&self, x: f32, y: f32, w: f32) {
        self.canvas.fill(Area::new(x, y - 0.5, w, 1.0), 0.0, self.ink(0.14));
    }

    /// Behind what goes together, on a panel.
    pub fn tile(&self, area: Area, radius: f32) {
        let tint = if self.theme.is_light() { WHITE.alpha(120) } else { WHITE.alpha(20) };
        self.canvas.pebble(area, radius, tint);
        self.canvas.edge(
            area,
            radius,
            0.7,
            WHITE.alpha(if self.theme.is_light() { 90 } else { 16 }),
        );
    }

    /// Behind what is under the mouse.
    pub fn hover(&self, area: Area, radius: f32) {
        self.canvas.pebble(area, radius, self.ink(0.09));
    }

    /// The thick line of a volume, that is full up to `part`, with its symbol inside.
    pub fn slider(&self, area: Area, part: f32, symbol: Option<Symbol>, is_on: bool) {
        let radius = area.h / 2.0;
        self.canvas.pebble(area, radius, self.ink(0.13));
        let knob = area.x + radius + (area.w - area.h) * part.clamp(0.0, 1.0);
        let full = Area { w: knob + radius - area.x, ..area };
        let white = if is_on { WHITE.alpha(255) } else { WHITE.alpha(110) };
        self.canvas.pebble(full.inset(0.5), radius - 0.5, white);
        let disc = Area::new(knob - radius, area.y, area.h, area.h).inset(0.5);
        self.canvas.soft_shadow(disc, disc.w / 2.0, 1.4, 0.28);
        self.canvas.pebble(disc, disc.w / 2.0, WHITE);
        if let Some(symbol) = symbol {
            let side = area.h * 0.66;
            let left = Area::new(area.x + area.h * 0.24, area.y, side, area.h);
            self.canvas.symbol(symbol, left.square(side), GRAY);
        }
    }

    /// The thin line of a position in time.
    pub fn line(&self, area: Area, part: f32, thickness: f32, has_knob: bool) {
        let y = area.y + (area.h - thickness) / 2.0;
        let line = Area { y, h: thickness, ..area };
        self.canvas.pebble(line, thickness / 2.0, self.ink(0.2));
        let done = line.w * part.clamp(0.0, 1.0);
        self.canvas.pebble(
            Area { w: done.max(thickness), ..line },
            thickness / 2.0,
            self.ink(0.85),
        );
        if has_knob {
            let side = thickness + 5.0;
            let x = (line.x + done - side / 2.0).clamp(line.x, line.right() - side);
            let knob = Area::new(x, area.y + (area.h - side) / 2.0, side, side);
            self.canvas.soft_shadow(knob, side / 2.0, 1.2, 0.3);
            self.canvas.pebble(knob, side / 2.0, WHITE);
        }
    }

    /// A symbol in a disc, which has the color of the accent when it is on.
    pub fn disc(&self, area: Area, symbol: Symbol, is_on: bool) {
        let (tint, ink) = if is_on {
            (self.theme.accent.alpha(255), WHITE.alpha(255))
        } else {
            (self.ink(0.13), self.ink(0.9))
        };
        self.canvas.pebble(area, area.h / 2.0, tint);
        self.canvas.symbol(symbol, area.square(area.h * 0.54), ink);
    }

    /// A button with a word. The main one has the color of the accent.
    pub fn button(&self, area: Area, label: &str, is_main: bool, is_hovered: bool) {
        let (tint, ink) = if is_main {
            (self.theme.accent.alpha(255), WHITE.alpha(255))
        } else {
            (self.ink(if is_hovered { 0.2 } else { 0.13 }), self.ink(1.0))
        };
        let radius = area.h / 2.0;
        self.canvas.pebble(area, radius, tint);
        if is_main && is_hovered {
            self.canvas.pebble(area, radius, WHITE.alpha(28));
        }
        self.write(label, (13.0, Weight::Medium), area, Align::Center, ink);
    }

    /// What can be on or off.
    pub fn switch(&self, area: Area, is_on: bool) {
        let radius = area.h / 2.0;
        let tint = if is_on { self.theme.accent.alpha(255) } else { self.ink(0.18) };
        self.canvas.pebble(area, radius, tint);
        let x = if is_on { area.right() - area.h } else { area.x };
        let knob = Area::new(x, area.y, area.h, area.h).inset(1.6);
        self.canvas.soft_shadow(knob, knob.h / 2.0, 1.2, 0.3);
        self.canvas.pebble(knob, knob.h / 2.0, WHITE);
    }
}
