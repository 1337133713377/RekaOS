//! The status bar of one monitor.

use std::mem::size_of;
use std::sync::Arc;

use reka_core::bar::{
    arrange, BarOptions, Cell, Command, Edge, Group, Highlight, Icon, Module, Tone, Wish,
};
use reka_core::config::Color;
use reka_core::image::Image;
use reka_core::spectrum::{Levels, BARS};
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
use super::panel::{Kind, Panel};
use super::{set_cursor, Place, WM_APPBAR};

/// Around and between the boxes of the modules.
const MARGIN: f32 = 8.0;
const GAP: f32 = 6.0;
/// Inside a box, before the first cell and after the last one.
const BOX_PADDING: f32 = 4.0;
const CELL_PADDING: f32 = 7.0;
/// The same for the cells that only have a picture.
const PICTURE_PADDING: f32 = 5.0;
/// Of the pictures of what is not there.
const FADED: f32 = 0.4;
const ICON_GAP: f32 = 6.0;
const RADIUS: f32 = 10.0;
/// Between a highlighted cell and the edge of its box.
const INSET: f32 = 4.0;
/// Longest and shortest text of the modules that can be cut.
const LONGEST_TEXT: f32 = 380.0;
const SHORTEST_TEXT: f32 = 60.0;
/// How wide each level of the music is, with the space before the next one.
const LEVEL: f32 = 3.0;
const LEVEL_STEP: f32 = 5.0;
const LEVELS_WIDTH: f32 = BARS as f32 * LEVEL_STEP - (LEVEL_STEP - LEVEL);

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
    /// The side of the picture that goes there, whether it is known or not. Cells would move
    /// under the mouse when it comes otherwise.
    side: Option<f32>,
    text: Option<Text>,
    padding: f32,
    width: f32,
}

/// Finds the picture of an icon, if it is known.
pub type Pictures<'a> = &'a dyn Fn(&Icon) -> Option<Arc<Image>>;

/// What the mouse does to the drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouse {
    /// Group and cell under it, if clicking there does something.
    pub hovered: Option<(usize, usize)>,
    /// The module under it keeps this width, for its buttons to stay in place.
    pub pinned: Option<(Module, f32)>,
}

/// Draws the content of a bar of the given size, in logical pixels, and returns where
/// each cell is.
pub fn draw(
    canvas: &Canvas,
    (width, height): (f32, f32),
    scale: f32,
    content: &Content,
    pictures: Pictures,
    mouse: Mouse,
    options: &BarOptions,
) -> Result<Vec<Hit>> {
    let measure = |g: &Group| g.cells.iter().map(|c| measure(canvas, c, height, options)).collect();
    let measured = content.groups.iter().map(measure).collect::<Result<Vec<Vec<Measured>>>>()?;
    let mut wishes: Vec<Wish> = content.groups.iter().zip(&measured).map(wish).collect();
    if let Some((module, width)) = mouse.pinned {
        if let Some(index) = content.groups.iter().position(|g| g.module == module) {
            wishes[index].ideal = width.max(wishes[index].least);
        }
    }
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
        let hovered = mouse.hovered.filter(|(group, _)| *group == index).map(|(_, cell)| cell);
        let group = &content.groups[index];
        let cells = draw_group(canvas, group, &measured[index], area, pictures, hovered, options);
        hits.extend(cells.into_iter().enumerate().map(|(cell, area)| Hit {
            group: index,
            cell,
            rect: area.to_pixels(scale),
        }));
    }
    Ok(hits)
}

/// The side of a picture, in a bar of this height.
fn picture_side(icon: &Icon, height: f32) -> Option<f32> {
    match icon {
        Icon::Cover(_) | Icon::Song => Some(height * 0.58),
        Icon::Program(_) => Some((height * 0.47).round()),
        _ => None,
    }
}

fn measure(canvas: &Canvas, cell: &Cell, height: f32, options: &BarOptions) -> Result<Measured> {
    let size = options.font_size;
    let side = cell.icon.as_ref().and_then(|(icon, _)| picture_side(icon, height));
    let icon = cell.icon.as_ref().and_then(|(icon, _)| canvas.icon(glyph(icon), size * 1.1));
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
    let picture = match cell.icon {
        Some((Icon::Levels, _)) => LEVELS_WIDTH,
        _ => side.unwrap_or_else(|| width(&icon)),
    };
    let gap = if picture > 0.0 && text.is_some() { ICON_GAP } else { 0.0 };
    let only_picture = side.is_some() && text.is_none();
    let padding = if only_picture { PICTURE_PADDING } else { CELL_PADDING };
    let width = 2.0 * padding + picture + gap + width(&text);
    Ok(Measured { icon, side, text, padding, width })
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
    pictures: Pictures,
    hovered: Option<usize>,
    options: &BarOptions,
) -> Vec<Area> {
    let colors = &options.colors;
    canvas.fill(area, RADIUS, colors.module_background);
    if let Some(progress) = group.progress {
        // Along the edge, between the round corners.
        const THICKNESS: f32 = 2.0;
        let y = area.bottom() - THICKNESS;
        let line = Area { y, h: THICKNESS, ..area.inset(RADIUS) };
        canvas.fill(line, THICKNESS / 2.0, colors.muted.alpha(70));
        let w = line.w * f32::from(progress) / 1000.0;
        canvas.fill(Area { w, ..line }, THICKNESS / 2.0, colors.accent);
    }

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
            // Not the levels of the music: they are drawn again without the rest.
            Highlight::None
                if hovered == Some(index) && !matches!(cell.icon, Some((Icon::Levels, _))) =>
            {
                if cell.click.is_some() {
                    canvas.fill(inner, RADIUS - INSET, colors.foreground.alpha(32));
                }
            }
            Highlight::None => {}
        }

        let content = measured.width - 2.0 * measured.padding;
        let mut at = x + measured.padding.max((w - content) / 2.0);
        if let (Some(side), Some((icon, tone))) = (measured.side, &cell.icon) {
            let middle = area.y + area.h / 2.0;
            let place = Area::new(at, middle - side / 2.0, side, side);
            match pictures(icon) {
                Some(picture) => {
                    // Icons have their own shape.
                    let radius = if matches!(icon, Icon::Cover(_)) { 4.0 } else { 0.0 };
                    let opacity = if *tone == Tone::Muted { FADED } else { 1.0 };
                    canvas.faded_image(&picture, place, radius, opacity);
                }
                None => {
                    canvas.fill(place, 4.0, colors.muted.alpha(60));
                    if let Some(icon) = &measured.icon {
                        canvas.write(icon, place, Align::Center, colors.muted);
                    }
                }
            }
            at += side + ICON_GAP;
        } else if let (Some(icon), Some((_, tone))) = (&measured.icon, &cell.icon) {
            let tint = tone_color(*tone, cell.highlight, options);
            canvas.write(icon, Area { x: at, w: icon.width, ..area }, Align::Left, tint);
            at += icon.width + ICON_GAP;
        }
        if let Some(text) = &measured.text {
            let room = (x + w - measured.padding - at).max(0.0);
            canvas.write(text, Area { x: at, w: room, ..area }, Align::Left, colors.foreground);
        }
        areas.push(Area { x, w, ..area });
        x += w;
    }
    areas
}

/// The cell where the levels of the music go.
pub fn levels_cell(content: &Content, hits: &[Hit]) -> Option<Rect> {
    let icon = |hit: &&Hit| content.groups.get(hit.group)?.cells.get(hit.cell)?.icon.as_ref();
    let hit = hits.iter().find(|hit| matches!(icon(hit), Some((Icon::Levels, _))))?;
    Some(hit.rect)
}

/// The part of it that changes.
fn levels_room(cell: Rect, scale: f32) -> Rect {
    let w = (LEVELS_WIDTH * scale).ceil() as i32;
    let h = cell.h / 2;
    Rect::new(cell.x + (cell.w - w) / 2, cell.y + (cell.h - h) / 2, w, h)
}

/// Draws the levels of the music in their cell, which is in pixels.
pub fn draw_levels(canvas: &Canvas, cell: Rect, scale: f32, levels: Levels, options: &BarOptions) {
    let room = Area::from_pixels(levels_room(cell, scale), scale);
    for (n, level) in levels.into_iter().enumerate() {
        // Dots remain in silence.
        let h = (room.h * f32::from(level) / 100.0).clamp(LEVEL.min(room.h), room.h);
        let (x, y) = (room.x + n as f32 * LEVEL_STEP, room.y + (room.h - h) / 2.0);
        canvas.fill(Area::new(x, y, LEVEL, h), LEVEL / 2.0, options.colors.accent);
    }
}

/// The part of the bar where the levels are, and how to draw it alone.
pub fn levels_part(
    cell: Rect,
    scale: f32,
    levels: Levels,
    options: &BarOptions,
) -> (Rect, impl Fn(&Canvas) -> Result<()> + '_) {
    let part = levels_room(cell, scale);
    let cell = Rect { x: cell.x - part.x, y: cell.y - part.y, ..cell };
    let paint = move |canvas: &Canvas| {
        canvas.fill(Area::from_pixels(cell, scale), 0.0, options.colors.module_background);
        draw_levels(canvas, cell, scale, levels, options);
        Ok(())
    };
    (part, paint)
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
pub fn glyph(icon: &Icon) -> &'static str {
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
        // Drawn from the picture itself.
        Icon::Cover(_) => "",
        // So are these ones, by `draw_levels`.
        Icon::Levels => "",
        // Until its own icon is known.
        Icon::Program(_) => "\u{ecaa}",
        Icon::Song => "\u{e8d6}",
        Icon::Previous => "\u{e892}",
        Icon::Play => "\u{e768}",
        Icon::Pause => "\u{e769}",
        Icon::Next => "\u{e893}",
        Icon::Layers => "\u{e81e}",
        Icon::Volume(n) => level(&VOLUMES, *n),
        Icon::Mute => "\u{e74f}",
        Icon::Wifi(n) => level(&WIFI, *n),
        Icon::Ethernet => "\u{e839}",
        Icon::Cellular => "\u{ec3b}",
        Icon::Offline => "\u{f384}",
        Icon::Down => "\u{e74b}",
        Icon::Up => "\u{e74a}",
        Icon::Disk => "\u{eda2}",
        Icon::Battery(n) => level(&BATTERIES, *n),
        Icon::Charging(n) => level(&CHARGING, *n),
        Icon::Awake => "\u{ec32}",
        Icon::Power => "\u{e7e8}",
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
    mouse: Mouse,
    /// Turns of the wheel, not yet acted upon.
    wheel: i32,
    drawn: Option<Look>,
    /// Those that are drawn.
    levels: Levels,
}

/// Everything the image depends on, besides the content.
struct Look {
    rect: Rect,
    scale: f64,
    mouse: Mouse,
    /// The one of each cell, if it is known.
    pictures: Vec<Option<u64>>,
    config: Arc<Config>,
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        (self.rect, self.scale, self.mouse) == (other.rect, other.scale, other.mouse)
            && self.pictures == other.pictures
            && Arc::ptr_eq(&self.config, &other.config)
    }
}

impl Bar {
    pub fn new(monitor: String) -> Result<Self> {
        Ok(Self {
            monitor,
            panel: Panel::new(Kind::Bar)?,
            registered: false,
            docked: None,
            rect: Rect::default(),
            scale: 1.0,
            content: Content::default(),
            hits: Vec::new(),
            mouse: Mouse::default(),
            wheel: 0,
            drawn: None,
            levels: Levels::default(),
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

    pub fn draw(
        &mut self,
        canvas: &Canvas,
        content: Content,
        pictures: Pictures,
        levels: Levels,
        config: &Arc<Config>,
    ) -> Result<()> {
        if content != self.content {
            // What was under the mouse may have moved.
            self.content = content;
            self.drawn = None;
        }
        let cells = self.content.groups.iter().flat_map(|group| &group.cells);
        let picture = |cell: &Cell| Some(pictures(&cell.icon.as_ref()?.0)?.id());
        let look = Look {
            rect: self.rect,
            scale: self.scale,
            mouse: self.mouse,
            pictures: cells.map(picture).collect(),
            config: config.clone(),
        };
        if self.rect.w <= 0 || self.rect.h <= 0 {
            return Ok(());
        }
        if self.drawn.as_ref() == Some(&look) {
            return self.draw_levels(canvas, levels);
        }
        let scale = self.scale as f32;
        let size = (self.rect.w as f32 / scale, self.rect.h as f32 / scale);
        let (content, mouse) = (&self.content, self.mouse);
        let options = &config.bar;
        let background = options.colors.background;
        self.hits = self.panel.paint(canvas, self.rect, self.scale, background, |canvas| {
            let hits = draw(canvas, size, scale, content, pictures, mouse, options)?;
            if let Some(cell) = levels_cell(content, &hits) {
                draw_levels(canvas, cell, scale, levels, options);
            }
            Ok(hits)
        })?;
        self.drawn = Some(look);
        self.levels = levels;
        Ok(())
    }

    /// Without the rest: this happens many times per second.
    pub fn draw_levels(&mut self, canvas: &Canvas, levels: Levels) -> Result<()> {
        let cell = levels_cell(&self.content, &self.hits);
        let (Some(look), Some(cell)) = (&self.drawn, cell) else { return Ok(()) };
        if self.levels == levels || !self.panel.is_visible() {
            return Ok(());
        }
        let scale = self.scale as f32;
        let options = &look.config.bar;
        let (part, paint) = levels_part(cell, scale, levels, options);
        self.panel.paint_part(canvas, part, self.scale, options.colors.background, paint)?;
        self.levels = levels;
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

    /// From the first cell of a group to the last one, and the whole height of the bar.
    fn group(&self, index: usize) -> Option<Rect> {
        let mut cells = self.hits.iter().filter(|hit| hit.group == index).map(|hit| hit.rect);
        let first = cells.next()?;
        let end = cells.next_back().unwrap_or(first).right();
        Some(Rect::new(self.rect.x + first.x, self.rect.y, end - first.x, self.rect.h))
    }

    /// Where a module is on the screen, if it is displayed.
    pub fn module(&self, module: Module) -> Option<Rect> {
        let index = self.content.groups.iter().position(|group| group.module == module)?;
        self.group(index).filter(|_| self.panel.is_visible())
    }

    /// Whether something moves by itself.
    pub fn is_moving(&self) -> bool {
        self.panel.is_visible() && self.content.groups.iter().any(|g| g.progress.is_some())
    }

    pub fn hover(&mut self, at: Option<Point>) {
        let hit = at.and_then(|p| self.at(p)).map(|hit| (hit.group, hit.cell));
        let clickable = hit.is_some_and(|(group, cell)| {
            let cell = self.content.groups.get(group).and_then(|g| g.cells.get(cell));
            cell.is_some_and(|c| c.click.is_some())
        });
        self.mouse.hovered = hit.filter(|_| clickable);
        // Texts may change, but not where to click for the next song.
        let under = hit.and_then(|(index, _)| Some((index, self.content.groups.get(index)?)));
        self.mouse.pinned = under
            .filter(|(_, group)| group.elastic && group.cells.len() > 1)
            .and_then(|(index, group)| match self.mouse.pinned {
                Some((module, width)) if module == group.module => Some((module, width)),
                _ => {
                    let width = self.group(index)?.w as f32 / self.scale as f32;
                    Some((group.module, width + 2.0 * BOX_PADDING))
                }
            });
        if at.is_some() {
            set_cursor(self.panel.hwnd, clickable);
        }
    }

    pub fn click(&self, at: Point) -> Option<Command> {
        let hit = self.at(at)?;
        self.content.groups.get(hit.group)?.cells.get(hit.cell)?.click.clone()
    }

    pub fn middle_click(&self, at: Point) -> Option<Command> {
        let hit = self.at(at)?;
        self.content.groups.get(hit.group)?.cells.get(hit.cell)?.middle_click.clone()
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
        let pictures = self.drawn.as_ref().map_or(&[][..], |look| &look.pictures);
        let cell = |hit: &Hit| {
            let group = self.content.groups.get(hit.group)?;
            let cell = group.cells.get(hit.cell)?;
            let before = &self.content.groups[..hit.group];
            let index = before.iter().map(|group| group.cells.len()).sum::<usize>() + hit.cell;
            let text: String = cell.text.iter().map(|(text, _)| text.as_str()).collect();
            let r = hit.rect;
            Some(json!({
                "module": group.module,
                "text": text,
                "icon": cell.icon.as_ref().map(|(icon, _)| format!("{icon:?}")),
                "picture": pictures.get(index).is_some_and(Option::is_some),
                "levels": matches!(cell.icon, Some((Icon::Levels, _))).then_some(self.levels),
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

#[cfg(test)]
mod tests {
    use reka_core::bar::{content, Song, Status};
    use reka_core::Size;

    use super::super::canvas::Surface;
    use super::*;

    #[test]
    fn levels_can_be_drawn_alone() {
        let options = BarOptions::default();
        let song = Song { title: "T".into(), playing: true, ..Song::default() };
        let status = Status { is_heard: true, ..Status::default() };
        let show = |m| content(m, &options, &Default::default(), &status, Some(&song), 0);
        let content = collect(&options, show);
        let canvas = Canvas::new().unwrap();
        let loud: Levels = std::array::from_fn(|n| 100 - 9 * n as u8);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let size = Size { w: 1000, h: options.thickness(scale) };
            let logical = (size.w as f32 / scale as f32, size.h as f32 / scale as f32);
            let paint = |levels: Levels| {
                let surface = Surface::new(size).unwrap();
                let background = options.colors.background;
                let hits = canvas.draw(&surface, scale, background, |canvas| {
                    let (mouse, scale) = (Mouse::default(), scale as f32);
                    let hits = draw(canvas, logical, scale, &content, &|_| None, mouse, &options)?;
                    let cell = levels_cell(&content, &hits).unwrap();
                    draw_levels(canvas, cell, scale, levels, &options);
                    Ok(hits)
                });
                (surface, levels_cell(&content, &hits.unwrap()).unwrap())
            };
            let ((quiet, cell), (expected, _)) = (paint(Levels::default()), paint(loud));
            assert!(quiet.pixels() != expected.pixels());
            let (part, paint) = levels_part(cell, scale as f32, loud, &options);
            canvas.draw_part(&quiet, part, scale, options.colors.background, paint).unwrap();
            assert!(quiet.pixels() == expected.pixels(), "at {scale}");
        }
    }

    #[test]
    fn covers_are_displayed() {
        const RED: [u8; 4] = [0, 0, 255, 255];
        let side = 50;
        let cover = Arc::new(Image::new(Size { w: side, h: side }, RED.repeat(2500)).unwrap());
        let options = BarOptions::default();
        let canvas = Canvas::new().unwrap();
        let reds = |cover: Option<&Arc<Image>>| {
            let id = cover.map(|cover| cover.id());
            let song = Song { title: "T".into(), cover: id, ..Song::default() };
            let (options, screen, status) = Default::default();
            let show = |m| content(m, &options, &screen, &status, Some(&song), 0);
            let content = collect(&options, show);
            let (w, h) = (1000, options.thickness(1.0));
            let surface = Surface::new(Size { w, h }).unwrap();
            let size = (w as f32, h as f32);
            let paint = |canvas: &Canvas| {
                let pictures = |_: &Icon| cover.cloned();
                draw(canvas, size, 1.0, &content, &pictures, Mouse::default(), &options)
            };
            canvas.draw(&surface, 1.0, options.colors.background, paint).unwrap();
            surface.pixels().chunks_exact(4).filter(|pixel| **pixel == RED).count()
        };
        assert_eq!(reds(None), 0);
        // Most of its square: the corners are round.
        let square = picture_side(&Icon::Song, options.height.into()).unwrap().powi(2);
        assert!(reds(Some(&cover)) as f32 > 0.8 * square, "{}", reds(Some(&cover)));
    }
}
