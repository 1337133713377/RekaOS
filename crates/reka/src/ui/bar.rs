//! The status bar of one monitor.

use std::mem::size_of;
use std::sync::Arc;

use reka_core::bar::{
    arrange, BarOptions, Cell, Command, Edge, Group, Highlight, Icon, Module, Tone, Wish,
};
use reka_core::config::Color;
use reka_core::theme::readable;
use reka_core::{Config, Point, Rect};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::panel::Panel;
use super::{set_cursor, Place, WM_APPBAR};

/// Around and between the boxes of the modules.
const MARGIN: f32 = 8.0;
const GAP: f32 = 6.0;
/// Inside a box, before the first cell and after the last one.
const BOX_PADDING: f32 = 4.0;
const CELL_PADDING: f32 = 7.0;
const ICON_GAP: f32 = 6.0;
const RADIUS: f32 = 10.0;
/// Between a highlighted cell and the edge of its box.
const INSET: f32 = 4.0;
/// Longest and shortest text of the modules that can be cut.
const LONGEST_TEXT: f32 = 380.0;
const SHORTEST_TEXT: f32 = 60.0;

/// Where a cell was drawn, in pixels from the corner of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub group: usize,
    pub cell: usize,
    pub rect: Rect,
}

/// The groups of the three sections, flattened, and where each section ends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Content {
    pub groups: Vec<Group>,
    pub left_end: usize,
    pub center_end: usize,
}

/// Every module of the options that has something to show.
pub fn collect(options: &BarOptions, show: impl Fn(Module) -> Option<Group>) -> Content {
    let section = |modules: &[Module]| modules.iter().filter_map(|m| show(*m)).collect::<Vec<_>>();
    let mut groups = section(&options.left);
    let left_end = groups.len();
    groups.extend(section(&options.center));
    let center_end = groups.len();
    groups.extend(section(&options.right));
    Content { groups, left_end, center_end }
}

// ----- Drawing -----

/// A cell with its text measured.
struct Measured {
    icon: Option<Text>,
    text: Option<Text>,
    width: f32,
}

/// Draws the content of a bar of the given size, in logical pixels, and returns where
/// each cell is.
pub fn draw(
    canvas: &Canvas,
    (width, height): (f32, f32),
    scale: f32,
    content: &Content,
    hovered: Option<(usize, usize)>,
    options: &BarOptions,
) -> Result<Vec<Hit>> {
    let measure = |g: &Group| g.cells.iter().map(|c| measure(canvas, c, options)).collect();
    let measured = content.groups.iter().map(measure).collect::<Result<Vec<Vec<Measured>>>>()?;
    let wishes: Vec<Wish> = content.groups.iter().zip(&measured).map(wish).collect();
    let (left, rest) = wishes.split_at(content.left_end);
    let (center, right) = rest.split_at(content.center_end - content.left_end);
    let spans = arrange((width - 2.0 * MARGIN).max(0.0), GAP, [left, center, right]);

    // Floating boxes keep away from the edge of the screen, and rely on the gaps of the
    // layout on the other side. On a visible bar, they are centered.
    let margin = MARGIN.min(height / 5.0);
    let (top, box_height) = match (options.colors.background.alpha, options.position) {
        (0, Edge::Top) => (margin, height - margin),
        (0, Edge::Bottom) => (0.0, height - margin),
        _ => (margin / 2.0, height - margin),
    };

    let snap = |v: f32| (v * scale).round() / scale;
    let mut hits = Vec::new();
    for (index, span) in spans.into_iter().flatten().enumerate() {
        let Some(span) = span else { continue };
        let area = Area::new(snap(MARGIN + span.x), snap(top), snap(span.w), snap(box_height));
        let hovered = hovered.filter(|(group, _)| *group == index).map(|(_, cell)| cell);
        let cells =
            draw_group(canvas, &content.groups[index], &measured[index], area, hovered, options);
        hits.extend(cells.into_iter().enumerate().map(|(cell, area)| Hit {
            group: index,
            cell,
            rect: area.to_pixels(scale),
        }));
    }
    Ok(hits)
}

fn measure(canvas: &Canvas, cell: &Cell, options: &BarOptions) -> Result<Measured> {
    let size = options.font_size;
    let icon = cell.icon.and_then(|(icon, _)| canvas.icon(glyph(icon), size * 1.1));
    let whole: String = cell.text.iter().map(|(text, _)| text.as_str()).collect();
    let text = canvas.text(&whole, Font { family: &options.font, size, weight: Weight::Bold });
    if let Some(layout) = &text {
        let mut start = 0;
        for (text, tone) in &cell.text {
            let length = text.encode_utf16().count() as u32;
            canvas.tint(layout, start, length, tone_color(*tone, cell.highlight, options))?;
            start += length;
        }
    }
    let width = |part: &Option<Text>| part.as_ref().map_or(0.0, |t| t.width);
    let gap = if icon.is_some() && text.is_some() { ICON_GAP } else { 0.0 };
    let width = 2.0 * CELL_PADDING + width(&icon) + gap + width(&text);
    Ok(Measured { icon, text, width })
}

fn wish((group, cells): (&Group, &Vec<Measured>)) -> Wish {
    let mut ideal = 2.0 * BOX_PADDING + cells.iter().map(|c| c.width).sum::<f32>();
    let text = cells.last().and_then(|c| c.text.as_ref()).map_or(0.0, |t| t.width);
    if !group.elastic {
        return Wish { ideal, least: ideal };
    }
    let fixed = ideal - text;
    ideal = fixed + text.min(LONGEST_TEXT);
    Wish { ideal, least: fixed + text.min(SHORTEST_TEXT) }
}

fn draw_group(
    canvas: &Canvas,
    group: &Group,
    cells: &[Measured],
    area: Area,
    hovered: Option<usize>,
    options: &BarOptions,
) -> Vec<Area> {
    let colors = &options.colors;
    canvas.fill(area, RADIUS, colors.module_background);

    // Whatever is missing or left goes to the last cell.
    let mut x = area.x + BOX_PADDING;
    let end = area.right() - BOX_PADDING;
    let mut areas = Vec::with_capacity(cells.len());
    for (index, (cell, measured)) in group.cells.iter().zip(cells).enumerate() {
        let last = index + 1 == cells.len();
        let w = if last { (end - x).max(0.0) } else { measured.width.min((end - x).max(0.0)) };
        let inner = Area::new(x + 1.0, area.y + INSET, w - 2.0, area.h - 2.0 * INSET);
        match cell.highlight {
            Highlight::Strong => canvas.fill(inner, RADIUS - INSET, colors.accent),
            Highlight::Soft => canvas.fill(inner, RADIUS - INSET, colors.muted.alpha(80)),
            Highlight::None if hovered == Some(index) && cell.click.is_some() => {
                canvas.fill(inner, RADIUS - INSET, colors.foreground.alpha(32));
            }
            Highlight::None => {}
        }

        let content = measured.width - 2.0 * CELL_PADDING;
        let mut at = x + CELL_PADDING.max((w - content) / 2.0);
        if let (Some(icon), Some((_, tone))) = (&measured.icon, cell.icon) {
            let tint = tone_color(tone, cell.highlight, options);
            canvas.write(icon, Area { x: at, w: icon.width, ..area }, Align::Left, tint);
            at += icon.width + ICON_GAP;
        }
        if let Some(text) = &measured.text {
            let room = (x + w - CELL_PADDING - at).max(0.0);
            canvas.write(text, Area { x: at, w: room, ..area }, Align::Left, colors.foreground);
        }
        areas.push(Area { x, w, ..area });
        x += w;
    }
    areas
}

fn tone_color(tone: Tone, highlight: Highlight, options: &BarOptions) -> Color {
    let colors = &options.colors;
    match (tone, highlight) {
        (_, Highlight::Strong) => {
            readable(colors.accent, colors.module_background.color, colors.foreground)
        }
        (Tone::Normal, _) => colors.foreground,
        (Tone::Muted, _) => colors.muted,
        (Tone::Warning, _) => colors.warning,
    }
}

/// Characters shared by Segoe Fluent Icons and Segoe MDL2 Assets.
fn glyph(icon: Icon) -> &'static str {
    const VOLUMES: [&str; 4] = ["\u{e992}", "\u{e993}", "\u{e994}", "\u{e995}"];
    const WIFI: [&str; 4] = ["\u{e872}", "\u{e873}", "\u{e874}", "\u{e701}"];
    const BATTERIES: [&str; 11] = [
        "\u{e850}", "\u{e851}", "\u{e852}", "\u{e853}", "\u{e854}", "\u{e855}", "\u{e856}",
        "\u{e857}", "\u{e858}", "\u{e859}", "\u{e83f}",
    ];
    const CHARGING: [&str; 11] = [
        "\u{e85a}", "\u{e85b}", "\u{e85c}", "\u{e85d}", "\u{e85e}", "\u{e85f}", "\u{e860}",
        "\u{e861}", "\u{e862}", "\u{e83e}", "\u{ea93}",
    ];
    let level = |list: &'static [&'static str], n: u8| list[usize::from(n).min(list.len() - 1)];
    match icon {
        Icon::Previous => "\u{e892}",
        Icon::Play => "\u{e768}",
        Icon::Pause => "\u{e769}",
        Icon::Next => "\u{e893}",
        Icon::Volume(n) => level(&VOLUMES, n),
        Icon::Mute => "\u{e74f}",
        Icon::Wifi(n) => level(&WIFI, n),
        Icon::Ethernet => "\u{e839}",
        Icon::Cellular => "\u{ec3b}",
        Icon::Offline => "\u{f384}",
        Icon::Battery(n) => level(&BATTERIES, n),
        Icon::Charging(n) => level(&CHARGING, n),
    }
}

// ----- The window -----

pub struct Bar {
    pub monitor: String,
    pub panel: Panel,
    /// Explorer keeps room for us.
    registered: bool,
    /// Monitor and size that the current position was computed for.
    docked: Option<(Rect, i32, Edge)>,
    rect: Rect,
    scale: f64,
    content: Content,
    hits: Vec<Hit>,
    hovered: Option<(usize, usize)>,
    /// Turns of the wheel, not yet acted upon.
    wheel: i32,
    drawn: Option<Look>,
}

/// Everything the image depends on, besides the content.
struct Look {
    rect: Rect,
    scale: f64,
    hovered: Option<(usize, usize)>,
    config: Arc<Config>,
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        (self.rect, self.scale, self.hovered) == (other.rect, other.scale, other.hovered)
            && Arc::ptr_eq(&self.config, &other.config)
    }
}

impl Bar {
    pub fn new(monitor: String) -> Result<Self> {
        Ok(Self {
            monitor,
            panel: Panel::new(false)?,
            registered: false,
            docked: None,
            rect: Rect::default(),
            scale: 1.0,
            content: Content::default(),
            hits: Vec::new(),
            hovered: None,
            wheel: 0,
            drawn: None,
        })
    }

    fn message(&self, message: u32, edge: u32, rect: Rect) -> (usize, Rect) {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.panel.hwnd,
            uCallbackMessage: WM_APPBAR,
            uEdge: edge,
            rc: RECT { left: rect.x, top: rect.y, right: rect.right(), bottom: rect.bottom() },
            lParam: LPARAM(0),
        };
        // SAFETY: `data` is writable and its size is set.
        let result = unsafe { SHAppBarMessage(message, &mut data) };
        let rc = data.rc;
        (result, Rect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
    }

    /// Takes a place along the edge of the monitor, that maximized windows and other
    /// bars leave free.
    pub fn dock(&mut self, place: &Place, options: &BarOptions) {
        let (bounds, edge) = (place.bounds, options.position);
        let thickness = options.thickness(place.scale);
        self.scale = place.scale;
        if self.docked == Some((bounds, thickness, edge)) {
            return;
        }
        self.docked = Some((bounds, thickness, edge));

        let strip = |within: Rect| match edge {
            Edge::Top => Rect { h: thickness, ..within },
            Edge::Bottom => Rect { y: within.bottom() - thickness, h: thickness, ..within },
        };
        let side = match edge {
            Edge::Top => ABE_TOP,
            Edge::Bottom => ABE_BOTTOM,
        };
        if !self.registered {
            self.registered = self.message(ABM_NEW, side, Rect::default()).0 != 0;
        }
        let mut rect = strip(bounds);
        if self.registered {
            // The taskbar may already be on this side.
            let allowed = strip(self.message(ABM_QUERYPOS, side, rect).1);
            if bounds.contains_rect(&allowed) && allowed.w > 0 {
                rect = allowed;
            }
            // Tells every other bar, this one not included: do it for a reason.
            if rect != self.rect {
                self.message(ABM_SETPOS, side, rect);
            }
        }
        self.rect = rect;
    }

    /// Other bars moved: this one may have to.
    pub fn rearrange(&mut self) {
        self.docked = None;
    }

    /// Nothing is reserved anymore when Explorer restarts: ask again, even for the same
    /// place.
    pub fn forget_place(&mut self) {
        (self.registered, self.docked, self.rect) = (false, None, Rect::default());
    }

    pub fn draw(&mut self, canvas: &Canvas, content: Content, config: &Arc<Config>) -> Result<()> {
        if content != self.content {
            // What was under the mouse may have moved.
            self.content = content;
            self.drawn = None;
        }
        let look = Look {
            rect: self.rect,
            scale: self.scale,
            hovered: self.hovered,
            config: config.clone(),
        };
        if self.drawn.as_ref() == Some(&look) || self.rect.w <= 0 || self.rect.h <= 0 {
            return Ok(());
        }
        let scale = self.scale as f32;
        let size = (self.rect.w as f32 / scale, self.rect.h as f32 / scale);
        let (content, hovered) = (&self.content, self.hovered);
        let options = &config.bar;
        let background = options.colors.background;
        self.hits = self.panel.paint(canvas, self.rect, self.scale, background, |canvas| {
            draw(canvas, size, scale, content, hovered, options)
        })?;
        self.drawn = Some(look);
        Ok(())
    }

    // ----- Mouse -----

    fn at(&self, p: Point) -> Option<Hit> {
        self.hits.iter().find(|hit| hit.rect.contains(p)).copied()
    }

    /// The part of the screen that a point of the bar belongs to.
    pub fn area(&self, p: Point) -> Rect {
        let hit = self.at(p).map_or(Rect::new(p.x, p.y, 1, 1), |hit| hit.rect);
        Rect { x: self.rect.x + hit.x, y: self.rect.y, h: self.rect.h, ..hit }
    }

    pub fn hover(&mut self, at: Option<Point>) {
        let hit = at.and_then(|p| self.at(p)).map(|hit| (hit.group, hit.cell));
        let clickable = hit.is_some_and(|(group, cell)| {
            let cell = self.content.groups.get(group).and_then(|g| g.cells.get(cell));
            cell.is_some_and(|c| c.click.is_some())
        });
        self.hovered = hit.filter(|_| clickable);
        if at.is_some() {
            set_cursor(self.panel.hwnd, clickable);
        }
    }

    pub fn click(&self, at: Point) -> Option<Command> {
        let hit = self.at(at)?;
        self.content.groups.get(hit.group)?.cells.get(hit.cell)?.click.clone()
    }

    pub fn right_click(&self, at: Point) -> Option<Command> {
        self.content.groups.get(self.at(at)?.group)?.right_click.clone()
    }

    pub fn turn_wheel(&mut self, delta: i32, at: Point) -> Option<Command> {
        // Touchpads send many small steps.
        self.wheel += delta;
        let steps = self.wheel / WHEEL_DELTA as i32;
        self.wheel %= WHEEL_DELTA as i32;
        let group = self.content.groups.get(self.at(at)?.group)?;
        match steps {
            0 => None,
            1.. => group.wheel_up.clone(),
            _ => group.wheel_down.clone(),
        }
    }

    pub fn describe(&self) -> Value {
        let cell = |hit: &Hit| {
            let group = self.content.groups.get(hit.group)?;
            let cell = group.cells.get(hit.cell)?;
            let text: String = cell.text.iter().map(|(text, _)| text.as_str()).collect();
            let r = hit.rect;
            Some(json!({
                "module": group.module,
                "text": text,
                "icon": cell.icon.map(|(icon, _)| format!("{icon:?}")),
                "rect": Rect::new(self.rect.x + r.x, self.rect.y + r.y, r.w, r.h),
            }))
        };
        json!({
            "monitor": self.monitor,
            "visible": self.panel.is_visible(),
            "rect": self.rect,
            "cells": self.hits.iter().filter_map(cell).collect::<Vec<_>>(),
        })
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        if self.registered {
            self.message(ABM_REMOVE, 0, Rect::default());
        }
    }
}
