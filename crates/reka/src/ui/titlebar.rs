//! The title bar of a window: three round buttons and a name.

use reka_core::bar::one_line;
use reka_core::config::Color;
use reka_core::frame::{ink, tint, Light, LIGHTS_END};
use reka_core::path::Path;
use reka_core::raster::Ink;
use reka_core::{Config, Point, Rect, Size};

use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::Shape;

/// Lengths are in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Title {
    pub text: String,
    pub height: i32,
    /// Of the corners of the window.
    pub radius: i32,
    pub scale: f64,
    /// Whether it is above the application, instead of over its own title bar.
    pub is_outside: bool,
    pub is_active: bool,
    pub can_minimize: bool,
    pub can_zoom: bool,
    /// From its top edge.
    pub can_resize: bool,
    /// Those that the application draws itself, in its corner: they must not be seen.
    pub buttons: Option<Size>,
}

/// The colors of an application, for a bar that goes on with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tints {
    pub bar: Option<Color>,
    /// Around its own buttons.
    pub patch: Option<Color>,
}

impl Title {
    pub fn has(&self, light: Light) -> bool {
        match light {
            Light::Close => true,
            Light::Minimize => self.can_minimize,
            Light::Zoom => self.can_zoom,
        }
    }

    /// What the mouse looks like at a point of the bar of a window of this width: the top edge
    /// can be pulled, if the size can change.
    pub fn cursor(&self, at: Point, width: i32) -> Shape {
        let near = |v: f64| (v * self.scale).round() as i32;
        if !self.can_resize || at.y >= near(4.0) {
            Shape::Arrow
        } else if at.x < near(12.0) {
            Shape::Falling
        } else if at.x >= width - near(12.0) {
            Shape::Rising
        } else {
            Shape::Vertical
        }
    }

    /// How far it goes below the bar itself, over the application.
    fn below(&self) -> i32 {
        if self.is_outside {
            self.radius.max(self.buttons.map_or(0, |size| size.h)).max(self.edge())
        } else {
            0
        }
    }

    /// The system draws a line at the top of the application, in another color.
    fn edge(&self) -> i32 {
        self.scale.round().max(1.0) as i32
    }

    /// Where our window goes, on the one that it dresses.
    pub fn rect(&self, frame: Rect) -> Rect {
        Rect { h: self.height + self.below(), ..frame }
    }
}

/// Draws the bar of a window of this width, in pixels.
pub fn draw(
    canvas: &Canvas,
    width: i32,
    title: &Title,
    (tints, hovered, pressed): (Tints, bool, Option<Light>),
    config: &Config,
) {
    let scale = title.scale as f32;
    let logical = |v: i32| v as f32 / scale;
    let (w, h, radius) = (logical(width), logical(title.height), logical(title.radius));
    let theme = &config.theme;
    let back = tints.bar.unwrap_or_else(|| tint(theme, title.is_active));
    let front = ink(back);
    let whole = Area::new(0.0, 0.0, w, h);
    canvas.clipped(whole, || {
        let shape = Path::rounded(0.0, 0.0, w, h + 2.0 * radius + 1.0, radius);
        canvas.fill_path(&shape, &Ink::plain(back));
        // The light comes from above.
        let shine = if theme.is_light() { 150 } else { 34 };
        let tall = Area { h: h + 2.0 * radius + 1.0, ..whole };
        canvas.clipped(Area { h: radius.max(1.0), ..whole }, || {
            canvas.outline(tall, radius, 1.0 / scale.max(1.0), super::kit::WHITE.alpha(shine));
        });
    });
    if title.is_outside {
        canvas.fill(Area::new(0.0, h - 0.5, w, logical(title.edge()) + 0.5), 0.0, back);
        // The application has round corners too, that are below our bar.
        if radius > 0.0 {
            let away = radius * (1.0 - 0.552_285);
            let corner = |x: f32, side: f32| {
                let at = |dx: f32, dy: f32| (x + dx * side, h + dy);
                Path::curved(
                    at(0.0, -0.5),
                    at(radius, -0.5),
                    [at(away, 0.0), at(0.0, away)],
                    at(0.0, radius),
                )
            };
            canvas.fill_path(&corner(0.0, 1.0), &Ink::plain(back));
            canvas.fill_path(&corner(w, -1.0), &Ink::plain(back));
        }
        if let Some(size) = title.buttons {
            let area = Area::new(w - logical(size.w), h, logical(size.w), logical(size.h));
            canvas.fill(area, 0.0, tints.patch.or(tints.bar).unwrap_or(back));
        }
    } else {
        canvas.fill(Area::new(0.0, h - 1.0 / scale, w, 1.0 / scale), 0.0, front.alpha(28));
    }

    for light in Light::ALL {
        let (x, y, side) = light.place(h);
        let area = Area::new(x, y, side, side);
        let [color, edge, mark] = light.colors();
        if !title.has(light) || !title.is_active && !hovered {
            canvas.fill(area, side / 2.0, front.alpha(44));
            continue;
        }
        canvas.fill(area, side / 2.0, edge);
        canvas.fill(area.inset(0.6), side / 2.0 - 0.6, color);
        if pressed == Some(light) {
            canvas.fill(area, side / 2.0, Color::default().alpha(60));
        }
        if hovered {
            draw_mark(canvas, light, area, mark);
        }
    }

    // In the middle of the window, away from the buttons on both sides.
    let room = LIGHTS_END + 10.0;
    let inner = Area { x: room, w: (w - 2.0 * room).max(0.0), ..whole };
    let font = Font { family: &config.bar.font, size: 13.0, weight: Weight::Bold };
    let alpha = if title.is_active { 215 } else { 105 };
    canvas.print(&one_line(&title.text), font, inner, Align::Center, front.alpha(alpha));
}

/// What a button does, seen when the mouse is near.
fn draw_mark(canvas: &Canvas, light: Light, area: Area, tint: Color) {
    let (cx, cy) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
    let ink = Ink::plain(tint.alpha(200));
    let bar = |from: (f32, f32), to: (f32, f32)| {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dx.hypot(dy).max(0.01);
        // Half of its thickness, on each side.
        let (nx, ny) = (-dy / length * 0.6, dx / length * 0.6);
        let at = |p: (f32, f32), side: f32| (cx + p.0 + nx * side, cy + p.1 + ny * side);
        let corners = [at(from, 1.0), at(to, 1.0), at(to, -1.0), at(from, -1.0)];
        canvas.fill_path(&Path::polygon(&corners), &ink);
    };
    match light {
        Light::Close => {
            bar((-2.7, -2.7), (2.7, 2.7));
            bar((-2.7, 2.7), (2.7, -2.7));
        }
        Light::Minimize => bar((-3.4, 0.0), (3.4, 0.0)),
        Light::Zoom => {
            // Two triangles that go away from each other.
            let first = [(cx - 2.9, cy - 2.9), (cx + 1.5, cy - 2.9), (cx - 2.9, cy + 1.5)];
            let second = [(cx + 2.9, cy + 2.9), (cx - 1.5, cy + 2.9), (cx + 2.9, cy - 1.5)];
            canvas.fill_path(&Path::polygon(&first), &ink);
            canvas.fill_path(&Path::polygon(&second), &ink);
        }
    }
}
