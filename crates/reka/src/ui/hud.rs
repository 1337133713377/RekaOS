//! What appears for a moment when the keys of the keyboard change the volume.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::Volume;
use reka_core::motion::Slide;
use reka_core::{Config, Rect};
use serde_json::{json, Value};
use windows::core::Result;

use super::canvas::{Area, Canvas, Weight};
use super::controls::speaker;
use super::kit::Kit;
use super::pane::{Matter, Pane};
use super::panel::{Kind, Panel};
use super::Spot;

const WIDTH: f32 = 292.0;
const HEIGHT: f32 = 62.0;
const RADIUS: f32 = 22.0;
/// From the corner of the screen.
const MARGIN: f64 = 10.0;
/// How long it stays, and takes to go away.
const STAY: Duration = Duration::from_millis(1400);
const FADING: Duration = Duration::from_millis(350);

pub struct Hud {
    panel: Panel,
    rect: Rect,
    volume: Volume,
    until: Instant,
    opacity: Slide,
    drawn: Option<(Rect, Volume)>,
}

impl Hud {
    pub fn new() -> Result<Self> {
        Ok(Self {
            panel: Panel::new(Kind::Hint)?,
            rect: Rect::default(),
            volume: Volume { percent: 0, muted: false },
            until: Instant::now(),
            opacity: Slide::at(0.0, FADING),
            drawn: None,
        })
    }

    /// Shows this volume for a while, in the corner of a screen.
    pub fn show(
        &mut self,
        canvas: &Canvas,
        spot: Spot,
        volume: Volume,
        config: &Arc<Config>,
    ) -> Result<()> {
        let pixels = |v: f64| (v * spot.scale).round() as i32;
        let (w, h) = (pixels(WIDTH.into()), pixels(HEIGHT.into()));
        let x = spot.work.right() - w - pixels(MARGIN);
        self.rect = Rect::new(x, spot.work.y + pixels(MARGIN), w, h);
        (self.volume, self.until) = (volume, Instant::now() + STAY);
        self.opacity.jump(1.0);
        self.panel.set_opacity(u8::MAX);
        if self.drawn != Some((self.rect, volume)) || !self.panel.is_visible() {
            let pane = Pane::new(Matter::Panel, RADIUS, &config.theme);
            self.panel.paint_glass(canvas, self.rect, spot.scale, &pane, |canvas| {
                paint(canvas, volume, config);
                Ok(())
            })?;
            self.drawn = Some((self.rect, volume));
        }
        self.panel.set_visible(true);
        Ok(())
    }

    /// Goes away little by little.
    pub fn refresh(&mut self) {
        if !self.panel.is_visible() {
            return;
        }
        let now = Instant::now();
        if now >= self.until {
            self.opacity.go(0.0, now);
            let opacity = self.opacity.value(now);
            self.panel.set_opacity((opacity * 255.0) as u8);
            if !self.opacity.is_moving(now) {
                self.panel.set_visible(false);
                self.drawn = None;
            }
        }
    }

    /// When to refresh it.
    pub fn due(&self) -> Option<Instant> {
        const FRAME: Duration = Duration::from_millis(16);
        let next = self.until.max(Instant::now() + FRAME);
        self.panel.is_visible().then_some(next)
    }

    /// Like the panels, but it does not have the keyboard.
    pub fn describe(&self) -> Option<Value> {
        self.panel.is_visible().then(|| {
            json!({
                "panel": "volume",
                "rect": self.rect,
                "percent": self.volume.percent,
                "muted": self.volume.muted,
            })
        })
    }
}

fn paint(canvas: &Canvas, volume: Volume, config: &Config) {
    let kit = Kit::new(canvas, config);
    let title = Area::new(18.0, 9.0, WIDTH - 36.0, 18.0);
    kit.title("Son", title);
    let text = if volume.muted { "Muet".to_owned() } else { format!("{} %", volume.percent) };
    let font = (12.0, Weight::Medium);
    kit.write(&text, font, title, super::canvas::Align::Right, kit.ink(0.6));
    let line = Area::new(16.0, HEIGHT - 32.0, WIDTH - 32.0, 20.0);
    let level = f32::from(volume.percent) / 100.0;
    kit.slider(line, level, Some(speaker(volume)), !volume.muted);
}
