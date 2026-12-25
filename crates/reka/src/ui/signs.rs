//! Small drawings that show how much of something there is.

use reka_core::config::{Color, Rgba};
use reka_core::path::Path;
use reka_core::raster::Ink;
use reka_core::symbols::Symbol;

use super::canvas::{Area, Canvas};

/// Size of a battery, for texts of 13 pixels.
pub const BATTERY: (f32, f32) = (26.0, 12.5);

/// A battery that is this full, from 0 to 1.
pub fn battery(canvas: &Canvas, area: Area, level: f32, plugged: bool, ink: Color, fill: Color) {
    let zoom = area.h / BATTERY.1;
    let body = Area { w: area.w - 2.6 * zoom, ..area };
    canvas.edge(body, 3.8 * zoom, zoom, ink.alpha(110));
    let pole = Area::new(body.right() + zoom, area.y + area.h * 0.33, 1.5 * zoom, area.h * 0.34);
    canvas.pebble(pole, 0.75 * zoom, ink.alpha(125));
    let inside = body.inset(2.0 * zoom);
    let full = Area { w: (inside.w * level.clamp(0.0, 1.0)).max(2.0 * zoom), ..inside };
    // The bolt must be visible in front of it.
    let alpha = if plugged { 105 } else { 255 };
    canvas.pebble(full, 1.9 * zoom, fill.alpha(alpha));
    if plugged {
        canvas.symbol(Symbol::Bolt, body.square(area.h * 0.92), ink);
    }
}

/// Waves that say how good the signal is, from 0 to 2.
pub fn wifi(canvas: &Canvas, area: Area, bars: u8, ink: impl Into<Rgba>) {
    let ink = ink.into();
    let area = area.square(area.w.min(area.h));
    let zoom = area.w / 16.0;
    let center = (area.x + 8.0 * zoom, area.y + 13.6 * zoom);
    let (from, to) = (-133.0, -47.0);
    let arc = |radius: f32, from, to| Path::arc(center, radius * zoom, from, to);
    let point = Path::polygon(&[center, center]);
    let waves = [
        arc(3.7, from, to).joined(point),
        arc(7.4, from, to).joined(arc(5.1, to, from)),
        arc(11.1, from, to).joined(arc(8.8, to, from)),
    ];
    for (n, wave) in waves.iter().enumerate() {
        let is_on = usize::from(bars) >= n;
        let alpha = if is_on { ink.alpha } else { (u16::from(ink.alpha) * 3 / 10) as u8 };
        canvas.fill_path(wave, &Ink::plain(ink.color.alpha(alpha)));
    }
}
