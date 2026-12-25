//! The status bar of one monitor.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::{
    arrange, BarColors, BarOptions, Cell, Command, Edge, Group, Highlight, Icon, Module, Tone, Wish,
};
use reka_core::config::{Color, Rgba};
use reka_core::frame::HEIGHT;
use reka_core::image::Image;
use reka_core::menus::MenuKind;
use reka_core::spectrum::{Levels, BARS};
use reka_core::symbols::Symbol;
use reka_core::theme::readable;
use reka_core::{Config, Point, Rect};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::panel::{Kind, Panel};
use super::reservation::Reservation;
use super::{set_cursor, signs, Cover, Place, Shape};
use crate::{send, window, Event};

/// Around the modules, and between their boxes if they have some.
const MARGIN: f32 = 8.0;
const GAP: f32 = 6.0;
/// Inside a box, before the first cell and after the last one.
const BOX_PADDING: f32 = 4.0;
const CELL_PADDING: f32 = 9.0;
/// The same for the cells that only have a picture.
const PICTURE_PADDING: f32 = 5.0;
/// Of the pictures of what is not there.
const FADED: f32 = 0.4;
const ICON_GAP: f32 = 6.0;
const RADIUS: f32 = 10.0;
/// Between a highlighted cell and the edge of its box.
const INSET: f32 = 4.0;
/// Longest and shortest text of the modules that can be cut.
const LONGEST_TEXT: f32 = 300.0;
const SHORTEST_TEXT: f32 = 60.0;
/// How wide each level of the music is, with the space before the next one.
const LEVEL: f32 = 2.5;
const LEVEL_STEP: f32 = 4.5;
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
    /// The size of the picture or of the symbol that goes there, whether it is known or not.
    /// Cells would move under the mouse when it comes otherwise.
    picture: (f32, f32),
    text: Option<Text>,
    padding: f32,
    width: f32,
}

/// Finds the picture of an icon, if it is known.
pub type Pictures<'a> = &'a dyn Fn(&Icon) -> Option<Arc<Image>>;

/// What the mouse does to the drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouse {
    /// Group and cell of what is open.
    pub open: Option<(usize, usize)>,
    /// The module under it keeps this width, for its buttons to stay in place.
    pub pinned: Option<(Module, f32)>,
}

/// How a bar looks, besides its content.
#[derive(Clone, Copy)]
pub struct Style<'a> {
    pub options: &'a BarOptions,
    /// They depend on what is behind.
    pub colors: BarColors,
    /// Of the monitor.
    pub scale: f32,
}

impl Style<'_> {
    /// Whether each module is in its own box.
    fn has_boxes(&self) -> bool {
        self.colors.module_background.alpha > 0
    }

    fn tone(&self, tone: Tone, highlight: Highlight) -> Color {
        let colors = &self.colors;
        match (tone, highlight) {
            (_, Highlight::Strong) => {
                let (dark, light) = (Color { r: 0, g: 0, b: 0 }, Color { r: 255, g: 255, b: 255 });
                readable(colors.accent, light, dark)
            }
            (Tone::Normal, _) => colors.foreground,
            (Tone::Muted, _) => colors.muted,
            (Tone::Warning, _) => colors.warning,
        }
    }
}

/// Draws the content of a bar of the given size, in logical pixels, and returns where
/// each cell is.
pub fn draw(
    canvas: &Canvas,
    (width, height): (f32, f32),
    content: &Content,
    pictures: Pictures,
    mouse: Mouse,
    style: Style,
) -> Result<Vec<Hit>> {
    let measure = |g: &Group| g.cells.iter().map(|c| measure(canvas, c, height, style)).collect();
    let measured = content.groups.iter().map(measure).collect::<Result<Vec<Vec<Measured>>>>()?;
    let wish = |(group, cells): (&Group, &Vec<Measured>)| wish(group, cells, style);
    let mut wishes: Vec<Wish> = content.groups.iter().zip(&measured).map(wish).collect();
    if let Some((module, width)) = mouse.pinned {
        if let Some(index) = content.groups.iter().position(|g| g.module == module) {
            wishes[index].ideal = width.max(wishes[index].least);
        }
    }
    let (left, rest) = wishes.split_at(content.left_end);
    let (center, right) = rest.split_at(content.center_end - content.left_end);
    let gap = if style.has_boxes() { GAP } else { 0.0 };
    let spans = arrange((width - 2.0 * MARGIN).max(0.0), gap, [left, center, right]);

    // Floating boxes keep away from the edge of the screen, and rely on the gaps of the
    // layout on the other side. On a visible bar, they are centered.
    let margin = if style.has_boxes() { MARGIN.min(height / 5.0) } else { 0.0 };
    let (top, box_height) = match (style.colors.background.alpha, style.options.position) {
        (0, Edge::Top) => (margin, height - margin),
        (0, Edge::Bottom) => (0.0, height - margin),
        _ => (margin / 2.0, height - margin),
    };

    let snap = |v: f32| (v * style.scale).round() / style.scale;
    let mut hits = Vec::new();
    for (index, span) in spans.into_iter().flatten().enumerate() {
        let Some(span) = span else { continue };
        let area = Area::new(snap(MARGIN + span.x), snap(top), snap(span.w), snap(box_height));
        let open = mouse.open.filter(|(group, _)| *group == index).map(|(_, cell)| cell);
        let group = &content.groups[index];
        let cells = draw_group(canvas, group, &measured[index], area, pictures, open, style);
        hits.extend(cells.into_iter().enumerate().map(|(cell, area)| Hit {
            group: index,
            cell,
            rect: area.to_pixels(style.scale),
        }));
    }
    Ok(hits)
}

/// What is drawn for an icon.
enum Sign {
    Symbol(Symbol),
    /// From 0 to 1, and whether it is plugged.
    Battery(f32, bool),
    /// From 0 to 2.
    Wifi(u8),
    Levels,
    /// Of a program or a song, that may not be known yet.
    Picture,
}

fn sign(icon: &Icon) -> Sign {
    Sign::Symbol(match icon {
        Icon::Cover(_) | Icon::Program(_) => return Sign::Picture,
        Icon::Levels => return Sign::Levels,
        Icon::Wifi(bars) => return Sign::Wifi(bars.saturating_sub(1)),
        Icon::Battery(level) => return Sign::Battery(f32::from(*level) / 10.0, false),
        Icon::Charging(level) => return Sign::Battery(f32::from(*level) / 10.0, true),
        Icon::Song => Symbol::Music,
        Icon::Previous => Symbol::Rewind,
        Icon::Play => Symbol::Play,
        Icon::Pause => Symbol::Pause,
        Icon::Next => Symbol::Forward,
        Icon::Layers => Symbol::Layers,
        Icon::Volume(0) => Symbol::SpeakerOff,
        Icon::Volume(1) => Symbol::SpeakerLow,
        Icon::Volume(_) => Symbol::SpeakerHigh,
        Icon::Mute => Symbol::SpeakerMute,
        Icon::Ethernet => Symbol::Ethernet,
        Icon::Cellular => Symbol::Cellular,
        Icon::Offline => Symbol::WifiOff,
        Icon::Down => Symbol::ArrowDown,
        Icon::Up => Symbol::ArrowUp,
        Icon::Disk => Symbol::Drive,
        Icon::Logo => Symbol::Reka,
        Icon::Search => Symbol::Search,
        Icon::Controls => Symbol::Controls,
        Icon::Awake => Symbol::Cup,
        Icon::Power => Symbol::Power,
    })
}

/// The size of a picture or a symbol, in a bar of this height.
fn picture_size(icon: &Icon, height: f32, size: f32) -> (f32, f32) {
    let square = |side: f32| (side, side);
    match (icon, sign(icon)) {
        (Icon::Program(_), _) => square((height * 0.5).round().max(size)),
        (_, Sign::Picture) => square((height * 0.64).round()),
        (_, Sign::Battery(..)) => (signs::BATTERY.0 * size / 13.0, signs::BATTERY.1 * size / 13.0),
        (_, Sign::Levels) => (LEVELS_WIDTH, height * 0.5),
        (Icon::Logo, _) => square((size * 1.25).round()),
        _ => square((size * 1.18).round()),
    }
}

fn measure(canvas: &Canvas, cell: &Cell, height: f32, style: Style) -> Result<Measured> {
    let size = style.options.font_size;
    let picture = cell.icon.as_ref().map(|(icon, _)| picture_size(icon, height, size));
    let picture = picture.unwrap_or_default();
    let whole: String = cell.text.iter().map(|(text, _)| text.as_str()).collect();
    let weight = if cell.is_strong { Weight::Heavy } else { Weight::Medium };
    let text = canvas.text(&whole, Font { family: &style.options.font, size, weight });
    if let Some(layout) = &text {
        let mut start = 0;
        for (text, tone) in &cell.text {
            let length = text.encode_utf16().count() as u32;
            canvas.tint(layout, start, length, style.tone(*tone, cell.highlight))?;
            start += length;
        }
    }
    let text_width = text.as_ref().map_or(0.0, |text| text.width);
    let gap = if picture.0 > 0.0 && text.is_some() { ICON_GAP } else { 0.0 };
    let is_program = matches!(cell.icon, Some((Icon::Program(_), _)));
    let padding = if is_program { PICTURE_PADDING } else { CELL_PADDING };
    let width = 2.0 * padding + picture.0 + gap + text_width;
    Ok(Measured { picture, text, padding, width })
}

fn wish(group: &Group, cells: &[Measured], style: Style) -> Wish {
    let around = if style.has_boxes() { 2.0 * BOX_PADDING } else { 0.0 };
    let mut ideal = around + cells.iter().map(|c| c.width).sum::<f32>();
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
    open: Option<usize>,
    style: Style,
) -> Vec<Area> {
    let colors = &style.colors;
    let has_box = style.has_boxes();
    if has_box {
        canvas.pebble(area, RADIUS, colors.module_background);
    }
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
    let padding = if has_box { BOX_PADDING } else { 0.0 };
    let mut x = area.x + padding;
    let end = area.right() - padding;
    let mut areas = Vec::with_capacity(cells.len());
    for (index, (cell, measured)) in group.cells.iter().zip(cells).enumerate() {
        let last = index + 1 == cells.len();
        let w = if last { (end - x).max(0.0) } else { measured.width.min((end - x).max(0.0)) };
        let inset = if has_box { INSET } else { 2.0 };
        let inner = Area::new(x + 1.0, area.y + inset, w - 2.0, area.h - 2.0 * inset);
        let radius = if has_box { RADIUS - INSET } else { inner.h / 2.0 };
        match cell.highlight {
            Highlight::Strong => canvas.pebble(inner, radius, colors.accent),
            Highlight::Soft => canvas.pebble(inner, radius, colors.muted.alpha(80)),
            Highlight::None if open == Some(index) => {
                canvas.pebble(inner, radius, colors.foreground.alpha(52));
            }
            Highlight::None => {}
        }

        let content = measured.width - 2.0 * measured.padding;
        let mut at = x + measured.padding.max((w - content) / 2.0);
        let picture = |at: f32| {
            let (width, height) = measured.picture;
            Area::new(at, area.y + (area.h - height) / 2.0, width, height)
        };
        let gap = if measured.picture.0 > 0.0 { ICON_GAP } else { 0.0 };
        if !cell.text_first {
            draw_icon(canvas, cell, picture(at), pictures, style);
            at += measured.picture.0 + gap;
        }
        if let Some(text) = &measured.text {
            let after = if cell.text_first { measured.picture.0 + gap } else { 0.0 };
            let room = (x + w - measured.padding - at - after).max(0.0);
            canvas.write(text, Area { x: at, w: room, ..area }, Align::Left, colors.foreground);
            at += text.width.min(room) + gap;
        }
        if cell.text_first {
            draw_icon(canvas, cell, picture(at), pictures, style);
        }
        areas.push(Area { x, w, ..area });
        x += w;
    }
    areas
}

fn draw_icon(canvas: &Canvas, cell: &Cell, place: Area, pictures: Pictures, style: Style) {
    let Some((icon, tone)) = &cell.icon else { return };
    let tint = style.tone(*tone, cell.highlight);
    if let Some(picture) = pictures(icon) {
        // Icons have their own shape.
        let radius = if matches!(icon, Icon::Cover(_)) { place.w * 0.22 } else { 0.0 };
        let opacity = if *tone == Tone::Muted { FADED } else { 1.0 };
        return canvas.faded_image(&picture, place, radius, opacity);
    }
    match sign(icon) {
        Sign::Symbol(symbol) => canvas.symbol(symbol, place, tint),
        Sign::Battery(level, plugged) => {
            let fill = if *tone == Tone::Warning { tint } else { style.colors.foreground };
            signs::battery(canvas, place, level, plugged, style.colors.foreground, fill);
        }
        Sign::Wifi(bars) => signs::wifi(canvas, place, bars, tint),
        // Drawn apart, by `draw_levels`.
        Sign::Levels => {}
        Sign::Picture => canvas.pebble(place, place.w * 0.22, tint.alpha(60)),
    }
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
pub fn draw_levels(canvas: &Canvas, cell: Rect, levels: Levels, style: Style) {
    let room = Area::from_pixels(levels_room(cell, style.scale), style.scale);
    for (n, level) in levels.into_iter().enumerate() {
        // Dots remain in silence.
        let h = (room.h * f32::from(level) / 100.0).clamp(LEVEL.min(room.h), room.h);
        let (x, y) = (room.x + n as f32 * LEVEL_STEP, room.y + (room.h - h) / 2.0);
        canvas.fill(Area::new(x, y, LEVEL, h), LEVEL / 2.0, style.colors.accent);
    }
}

/// The part of the bar where the levels are, and how to draw it alone.
pub fn levels_part(
    cell: Rect,
    levels: Levels,
    style: Style<'_>,
) -> (Rect, impl Fn(&Canvas) -> Result<()> + '_) {
    let part = levels_room(cell, style.scale);
    let cell = Rect { x: cell.x - part.x, y: cell.y - part.y, ..cell };
    let paint = move |canvas: &Canvas| {
        let background = style.colors.module_background;
        canvas.fill(Area::from_pixels(cell, style.scale), 0.0, background);
        draw_levels(canvas, cell, levels, style);
        Ok(())
    };
    (part, paint)
}

// ----- The window -----

pub struct Bar {
    pub monitor: String,
    pub panel: Panel,
    /// Where it is.
    edge: Reservation,
    scale: f64,
    content: Content,
    hits: Vec<Hit>,
    mouse: Mouse,
    /// Turns of the wheel, not yet acted upon.
    wheel: i32,
    drawn: Option<Look>,
    /// Those that are drawn.
    levels: Levels,
    presence: Presence,
}

/// Whether the bar is there, when a window covers its monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    Usual,
    /// Only a thin line on the edge of the screen, that nobody sees and that feels the mouse.
    Waiting,
    /// Over the window, until the mouse has been away since then for some time.
    Called(Option<Instant>),
}

/// How long the bar stays without the mouse, and between two looks at it.
const PATIENCE: Duration = Duration::from_millis(350);
const LOOK: Duration = Duration::from_millis(80);

/// Everything the image depends on, besides the content.
struct Look {
    rect: Rect,
    scale: f64,
    mouse: Mouse,
    /// The one of each cell, if it is known.
    pictures: Vec<Option<u64>>,
    colors: BarColors,
    config: Arc<Config>,
}

impl Look {
    fn style(&self) -> Style<'_> {
        Style { options: &self.config.bar, colors: self.colors, scale: self.scale as f32 }
    }

    /// What is behind everything. It cannot be totally invisible, or it would not get the
    /// clicks.
    fn background(&self) -> Rgba {
        let Rgba { color, alpha } = self.colors.background;
        color.alpha(alpha.max(1))
    }
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        (self.rect, self.scale, self.mouse) == (other.rect, other.scale, other.mouse)
            && (&self.pictures, self.colors) == (&other.pictures, other.colors)
            && Arc::ptr_eq(&self.config, &other.config)
    }
}

impl Bar {
    pub fn new(monitor: String) -> Result<Self> {
        Ok(Self {
            monitor,
            panel: Panel::new(Kind::Bar)?,
            edge: Reservation::default(),
            scale: 1.0,
            content: Content::default(),
            hits: Vec::new(),
            mouse: Mouse::default(),
            wheel: 0,
            drawn: None,
            levels: Levels::default(),
            presence: Presence::Usual,
        })
    }

    /// Takes a place along the edge of the monitor, that maximized windows and other
    /// bars leave free.
    pub fn dock(&mut self, place: &Place, options: &BarOptions) {
        self.scale = place.scale;
        let thickness = options.thickness(place.scale);
        self.edge.dock(self.panel.hwnd, place.bounds, thickness, options.position);
    }

    /// Leaves its place to a window that covers the monitor, and comes back when the mouse
    /// reaches the edge of the screen. Returns whether it is over that window.
    pub fn come_or_go(&mut self, cover: Cover, is_open: bool) -> bool {
        let before = self.presence;
        self.presence = match (cover, before) {
            (Cover::Ours, Presence::Usual) => Presence::Waiting,
            (Cover::Ours, Presence::Called(away)) => {
                let now = Instant::now();
                // The title bar of the window is below, for as long.
                let room = self.edge.rect().h + (f64::from(HEIGHT) * self.scale) as i32;
                let around = Rect { h: room + (14.0 * self.scale) as i32, ..self.edge.rect() };
                let away = if is_open || around.contains(window::cursor()) {
                    None
                } else {
                    Some(away.unwrap_or(now))
                };
                if away.is_some_and(|since| now.duration_since(since) >= PATIENCE) {
                    Presence::Waiting
                } else {
                    Presence::Called(away)
                }
            }
            (Cover::Ours, waiting) => waiting,
            _ => Presence::Usual,
        };
        let is_called = |presence| matches!(presence, Presence::Called(_));
        self.announce(is_called(before));
        if std::mem::discriminant(&before) != std::mem::discriminant(&self.presence) {
            self.drawn = None;
        }
        is_called(self.presence)
    }

    /// The window manager shows the title bar of the window with this one.
    fn announce(&self, before: bool) {
        let is_called = matches!(self.presence, Presence::Called(_));
        if is_called != before {
            send(Event::Reveal { monitor: self.monitor.clone(), on: is_called });
        }
    }

    /// When to look at the mouse again even if nothing happens.
    pub fn due(&self) -> Option<Instant> {
        matches!(self.presence, Presence::Called(_)).then(|| Instant::now() + LOOK)
    }

    /// Other bars moved: this one may have to.
    pub fn rearrange(&mut self) {
        self.edge.rearrange();
    }

    /// Nothing is reserved anymore when Explorer restarts: ask again, even for the same
    /// place.
    pub fn forget_place(&mut self) {
        self.edge.forget();
    }

    /// Prepares another content. Returns whether it is another one.
    pub fn show(&mut self, content: Content) -> bool {
        let is_new = content != self.content;
        if is_new {
            self.content = content;
        }
        is_new
    }

    pub fn draw(
        &mut self,
        canvas: &Canvas,
        is_new: bool,
        pictures: Pictures,
        levels: Levels,
        (config, colors): (&Arc<Config>, BarColors),
    ) -> Result<()> {
        if is_new {
            self.drawn = None;
        }
        let cells = self.content.groups.iter().flat_map(|group| &group.cells);
        let picture = |cell: &Cell| Some(pictures(&cell.icon.as_ref()?.0)?.id());
        let look = Look {
            rect: self.edge.rect(),
            scale: self.scale,
            mouse: self.mouse,
            pictures: cells.map(picture).collect(),
            colors,
            config: config.clone(),
        };
        if self.edge.rect().w <= 0 || self.edge.rect().h <= 0 {
            return Ok(());
        }
        if self.presence == Presence::Waiting {
            return if self.drawn.is_some() { Ok(()) } else { self.draw_line(canvas, look) };
        }
        if self.drawn.as_ref() == Some(&look) {
            return self.draw_levels(canvas, levels);
        }
        let style = look.style();
        let size =
            (self.edge.rect().w as f32 / style.scale, self.edge.rect().h as f32 / style.scale);
        let (content, mouse) = (&self.content, self.mouse);
        let background = look.background();
        self.hits =
            self.panel.paint(canvas, self.edge.rect(), self.scale, background, |canvas| {
                let hits = draw(canvas, size, content, pictures, mouse, style)?;
                if let Some(cell) = levels_cell(content, &hits) {
                    draw_levels(canvas, cell, levels, style);
                }
                Ok(hits)
            })?;
        self.drawn = Some(look);
        self.levels = levels;
        Ok(())
    }

    /// Almost nothing, but enough to feel the mouse.
    fn draw_line(&mut self, canvas: &Canvas, look: Look) -> Result<()> {
        let rect = self.edge.rect();
        let h = (2.0 * self.scale).round() as i32;
        let is_low = look.config.bar.position == Edge::Bottom;
        let y = if is_low { rect.bottom() - h } else { rect.y };
        let nothing = Color { r: 0, g: 0, b: 0 }.alpha(1);
        self.panel.paint(canvas, Rect { y, h, ..rect }, self.scale, nothing, |_| Ok(()))?;
        self.hits.clear();
        self.drawn = Some(look);
        Ok(())
    }

    /// Without the rest: this happens many times per second.
    pub fn draw_levels(&mut self, canvas: &Canvas, levels: Levels) -> Result<()> {
        let cell = levels_cell(&self.content, &self.hits);
        let (Some(look), Some(cell)) = (&self.drawn, cell) else { return Ok(()) };
        if self.levels == levels || !self.panel.is_visible() {
            return Ok(());
        }
        let (part, paint) = levels_part(cell, levels, look.style());
        self.panel.paint_part(canvas, part, self.scale, look.background(), paint)?;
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
        Rect { x: self.edge.rect().x + hit.x, y: self.edge.rect().y, h: self.edge.rect().h, ..hit }
    }

    /// From the first cell of a group to the last one, and the whole height of the bar.
    fn group(&self, index: usize) -> Option<Rect> {
        let mut cells = self.hits.iter().filter(|hit| hit.group == index).map(|hit| hit.rect);
        let first = cells.next()?;
        let end = cells.next_back().unwrap_or(first).right();
        Some(Rect::new(
            self.edge.rect().x + first.x,
            self.edge.rect().y,
            end - first.x,
            self.edge.rect().h,
        ))
    }

    /// Where a module is on the screen, if it is displayed.
    pub fn module(&self, module: Module) -> Option<Rect> {
        let index = self.content.groups.iter().position(|group| group.module == module)?;
        self.group(index).filter(|_| self.panel.is_visible())
    }

    /// The cell that does something when it is clicked.
    fn cell_of(&self, command: &Command) -> Option<(usize, usize)> {
        let groups = self.content.groups.iter().enumerate();
        let mut cells = groups.flat_map(|(group, content)| {
            content.cells.iter().enumerate().map(move |(cell, content)| ((group, cell), content))
        });
        cells.find(|(_, cell)| cell.click.as_ref() == Some(command)).map(|(place, _)| place)
    }

    /// Where it is on the screen.
    pub fn place_of(&self, command: &Command) -> Option<Rect> {
        let (group, cell) = self.cell_of(command).filter(|_| self.panel.is_visible())?;
        let hit = self.hits.iter().find(|hit| (hit.group, hit.cell) == (group, cell))?;
        Some(Rect {
            x: self.edge.rect().x + hit.rect.x,
            y: self.edge.rect().y,
            h: self.edge.rect().h,
            ..hit.rect
        })
    }

    /// Shows which cell opened what is open.
    pub fn set_open(&mut self, command: Option<&Command>) {
        self.mouse.open = command.and_then(|command| self.cell_of(command));
    }

    pub fn rect(&self) -> Rect {
        self.edge.rect()
    }

    /// Whether something moves by itself.
    pub fn is_moving(&self) -> bool {
        self.panel.is_visible() && self.content.groups.iter().any(|g| g.progress.is_some())
    }

    pub fn hover(&mut self, at: Option<Point>) {
        if self.presence == Presence::Waiting && at.is_some() {
            (self.presence, self.drawn) = (Presence::Called(None), None);
            self.announce(false);
        }
        let hit = at.and_then(|p| self.at(p)).map(|hit| hit.group);
        // Texts may change, but not where to click for the next song.
        let under = hit.and_then(|index| Some((index, self.content.groups.get(index)?)));
        self.mouse.pinned = under
            .filter(|(_, group)| group.elastic && group.cells.len() > 1)
            .and_then(|(index, group)| match self.mouse.pinned {
                Some((module, width)) if module == group.module => Some((module, width)),
                _ => {
                    let has_boxes =
                        self.drawn.as_ref().is_some_and(|look| look.style().has_boxes());
                    let around = if has_boxes { 2.0 * BOX_PADDING } else { 0.0 };
                    let width = self.group(index)?.w as f32 / self.scale as f32;
                    Some((group.module, width + around))
                }
            });
        if at.is_some() {
            set_cursor(self.panel.hwnd, Shape::Arrow);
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
        let group = self.at(at).and_then(|hit| self.content.groups.get(hit.group));
        group.map_or(Some(Command::ShowMenu(MenuKind::Reka)), |group| group.right_click.clone())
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
                "rect": Rect::new(self.edge.rect().x + r.x, self.edge.rect().y + r.y, r.w, r.h),
            }))
        };
        json!({
            "monitor": self.monitor,
            "visible": self.panel.is_visible() && self.presence != Presence::Waiting,
            "rect": self.edge.rect(),
            "cells": self.hits.iter().filter_map(cell).collect::<Vec<_>>(),
        })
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
        let colors = options.colors;
        let song = Song { title: "T".into(), playing: true, ..Song::default() };
        let status = Status { is_heard: true, ..Status::default() };
        let show = |m| content(m, &options, &Default::default(), &status, Some(&song), 0);
        let content = collect(&options, show);
        let canvas = Canvas::new().unwrap();
        let loud: Levels = std::array::from_fn(|n| 100 - 9 * n as u8);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let size = Size { w: 1000, h: options.thickness(scale) };
            let logical = (size.w as f32 / scale as f32, size.h as f32 / scale as f32);
            let style = Style { options: &options, colors, scale: scale as f32 };
            let paint = |levels: Levels| {
                let surface = Surface::new(size).unwrap();
                let hits = canvas.draw(&surface, scale, colors.background, |canvas| {
                    let mouse = Mouse::default();
                    let hits = draw(canvas, logical, &content, &|_| None, mouse, style)?;
                    let cell = levels_cell(&content, &hits).unwrap();
                    draw_levels(canvas, cell, levels, style);
                    Ok(hits)
                });
                (surface, levels_cell(&content, &hits.unwrap()).unwrap())
            };
            let ((quiet, cell), (expected, _)) = (paint(Levels::default()), paint(loud));
            assert!(quiet.pixels() != expected.pixels());
            let (part, paint) = levels_part(cell, loud, style);
            canvas.draw_part(&quiet, part, scale, colors.background, paint).unwrap();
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
            let style = Style { options: &options, colors: options.colors, scale: 1.0 };
            let paint = |canvas: &Canvas| {
                let pictures =
                    |icon: &Icon| cover.filter(|_| matches!(icon, Icon::Cover(_))).cloned();
                draw(canvas, size, &content, &pictures, Mouse::default(), style)
            };
            canvas.draw(&surface, 1.0, options.colors.background, paint).unwrap();
            surface.pixels().chunks_exact(4).filter(|pixel| **pixel == RED).count()
        };
        assert_eq!(reds(None), 0);
        // Most of its square: the corners are round.
        let (side, _) = picture_size(&Icon::Cover(1), options.height.into(), options.font_size);
        assert!(reds(Some(&cover)) as f32 > 0.8 * side * side, "{}", reds(Some(&cover)));
    }
}
