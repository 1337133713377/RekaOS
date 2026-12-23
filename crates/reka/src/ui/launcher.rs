//! The launcher: a line of text, and what corresponds to it.

use std::ops::Range;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use reka_core::action::{catalog as every_action, Power};
use reka_core::bar::Command;
use reka_core::field::{Edit, Field};
use reka_core::keys::Mods;
use reka_core::launcher::{guesses, Entry, Launch, Target};
use reka_core::sheet::shortcut;
use reka_core::theme::Theme;
use reka_core::{Action, Config, Point, Rect, Size, WindowId};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::catalog::{Catalog, Message};
use super::panel::{Kind, Panel};
use super::sheet::character;
use super::{key, Input, Live, Reaction, Spot, View};
use crate::{launch, window};

const WIDTH: f32 = 640.0;
const FIELD_HEIGHT: f32 = 58.0;
const ROW_HEIGHT: f32 = 46.0;
/// Visible at the same time.
const ROWS: usize = 8;
const PADDING: f32 = 8.0;
const FOOTER: f32 = 32.0;
const HEIGHT: f32 = FIELD_HEIGHT + ROW_HEIGHT * ROWS as f32 + 2.0 * PADDING + FOOTER;
/// Room for the icon, on the left of the names.
const ICON_WIDTH: f32 = 56.0;
/// Of the icons of the programs, in logical pixels.
pub const ICON: f32 = 32.0;
const RADIUS: f32 = 14.0;
const CARET: f32 = 2.0;
/// Free room around the window, at least.
const MARGIN: f64 = 16.0;
/// Results that can be scrolled to.
const MOST: usize = 60;

const SEARCH: &str = "\u{e721}";
const ACTION: &str = "\u{e765}";
const COMMAND: &str = "\u{e756}";
const WEB: &str = "\u{e774}";
const CALCULATOR: &str = "\u{e8ef}";
const PLACEHOLDER: &str = "Application, fenêtre, action, calcul ou commande…";

struct Row {
    entry: Entry,
    /// Those of the name that were typed, in characters.
    letters: Vec<usize>,
    /// On the right.
    detail: String,
    picture: Picture,
}

enum Picture {
    /// Of the icon font of Windows.
    Glyph(&'static str),
    /// What the catalog calls it.
    Icon(String),
}

pub struct Launcher {
    panel: Panel,
    content: Content,
    drawn: Option<Look>,
}

struct Content {
    config: Arc<Config>,
    catalog: Arc<Catalog>,
    messages: Sender<Message>,
    scale: f64,
    rect: Rect,
    /// As of the last search.
    programs: Arc<Vec<Entry>>,
    /// Open windows, with their program and their workspace.
    windows: Vec<(Entry, String, u8)>,
    actions: Vec<(Entry, Option<String>)>,
    field: Field,
    /// First half of a character that needs two.
    half: Option<u16>,
    rows: Vec<Row>,
    selected: usize,
    /// First visible row.
    first: usize,
    /// Turns of the wheel that did not make a whole row yet.
    turns: i32,
    /// Counts the searches.
    search: u32,
}

/// Everything that the drawing depends on.
#[derive(PartialEq)]
struct Look {
    search: u32,
    caret: usize,
    selected: usize,
    first: usize,
    icons: Vec<Option<u64>>,
}

impl Launcher {
    /// `windows` are the ones that can be chosen, with their workspaces.
    pub fn open(
        canvas: &Canvas,
        spot: Spot,
        windows: Vec<(WindowId, u8)>,
        catalog: &Arc<Catalog>,
        messages: &Sender<Message>,
        config: &Arc<Config>,
    ) -> Result<Self> {
        // Everything must be visible, even on a small screen.
        let room = |total: i32| (f64::from(total) - 2.0 * MARGIN * spot.scale).max(1.0);
        let scale = (room(spot.work.w) / f64::from(WIDTH))
            .min(room(spot.work.h) / f64::from(HEIGHT))
            .min(spot.scale);
        let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
        let mut rect = spot.work.centered(Size { w: pixels(WIDTH), h: pixels(HEIGHT) });
        rect.y -= (rect.y - spot.work.y) / 3;

        let _ = messages.send(Message::Open(icon_side(scale)));
        let mut content = Content {
            config: config.clone(),
            catalog: catalog.clone(),
            messages: messages.clone(),
            scale,
            rect,
            programs: catalog.programs(),
            windows: windows.into_iter().filter_map(|(id, n)| describe_window(id, n)).collect(),
            actions: actions(config),
            field: Field::default(),
            half: None,
            rows: Vec::new(),
            selected: 0,
            first: 0,
            turns: 0,
            search: 0,
        };
        content.search();
        let mut launcher = Self { panel: Panel::new(Kind::Focusable)?, content, drawn: None };
        launcher.draw(canvas)?;
        Ok(launcher)
    }

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        let Self { panel, content, drawn } = self;
        let look = Some(content.look());
        if look != *drawn {
            let background = Default::default();
            panel.paint(canvas, content.rect, content.scale, background, |canvas| {
                content.draw_field(canvas)?;
                content.draw_rows(canvas)
            })?;
            *drawn = look;
        }
        Ok(())
    }
}

impl Content {
    // ----- Results -----

    fn search(&mut self) {
        let text = self.field.text();
        let windows = self.windows.iter().map(|(entry, ..)| entry);
        let actions = self.actions.iter().map(|(entry, _)| entry);
        let entries: Vec<Entry> =
            self.programs.iter().chain(windows).chain(actions).cloned().collect();
        let found = self.catalog.search(text, &entries);
        let (first, last) = guesses(text, &self.config.launcher.web_search);
        let found = found.into_iter().take(MOST).map(|f| (entries[f.index].clone(), f.letters));
        let guess = |entry| (entry, Vec::new());
        self.rows = (first.into_iter().map(guess))
            .chain(found)
            .chain(last.into_iter().map(guess))
            .map(|(entry, letters)| self.row(entry, letters))
            .collect();
        self.search += 1;
        self.selected = 0;
        self.first = 0;
        self.want_icons();
    }

    fn row(&self, entry: Entry, letters: Vec<usize>) -> Row {
        let is_web = |address: &str| address.starts_with("http");
        let (detail, picture) = match &entry.target {
            Target::Program(id) => (String::new(), Picture::Icon(id.clone())),
            Target::Window(_) => {
                let known = self.windows.iter().find(|(e, ..)| e.target == entry.target);
                let (exe, n) = known.map_or(("", 0), |(_, exe, n)| (exe.as_str(), *n));
                (format!("Workspace {n}"), Picture::Icon(exe.to_owned()))
            }
            Target::Action(_) => {
                let known = self.actions.iter().find(|(e, _)| e.target == entry.target);
                let keys = known.and_then(|(_, keys)| keys.clone());
                (keys.unwrap_or_else(|| "Reka".into()), Picture::Glyph(ACTION))
            }
            Target::Command(command) if is_web(command) => (String::new(), Picture::Glyph(WEB)),
            Target::Command(_) => (String::new(), Picture::Glyph(COMMAND)),
            Target::Copy(_) => ("Copier".into(), Picture::Glyph(CALCULATOR)),
        };
        Row { entry, letters, detail, picture }
    }

    /// The same results as before, with other programs.
    fn update(&mut self) {
        let programs = self.catalog.programs();
        if !Arc::ptr_eq(&programs, &self.programs) {
            self.programs = programs;
            let selected = self.rows.get(self.selected).map(|row| row.entry.target.clone());
            let was_first = self.selected == 0;
            self.search();
            let same =
                self.rows.iter().position(|row| Some(&row.entry.target) == selected.as_ref());
            if !was_first {
                self.select(same.unwrap_or(0));
            }
        }
    }

    fn visible(&self) -> Range<usize> {
        self.first..(self.first + ROWS).min(self.rows.len())
    }

    fn icon(&self, row: &Row) -> Option<Arc<reka_core::image::Image>> {
        match &row.picture {
            Picture::Icon(id) => self.catalog.icon(id),
            Picture::Glyph(_) => None,
        }
    }

    fn want_icons(&self) {
        let ids = self.rows[self.visible()].iter().filter_map(|row| match &row.picture {
            Picture::Icon(id) => Some(id.clone()),
            Picture::Glyph(_) => None,
        });
        let _ = self.messages.send(Message::Want(ids.collect()));
    }

    // ----- Input -----

    fn select(&mut self, row: usize) {
        self.selected = row.min(self.rows.len().saturating_sub(1));
        let first = self.first.clamp((self.selected + 1).saturating_sub(ROWS), self.selected);
        self.scroll_to(first);
    }

    fn scroll_to(&mut self, first: usize) {
        let first = first.min(self.rows.len().saturating_sub(ROWS));
        if first != self.first {
            self.first = first;
            self.want_icons();
        }
    }

    /// Starts over after the end.
    fn step(&mut self, forward: bool) {
        let count = self.rows.len().max(1);
        self.select((self.selected + if forward { 1 } else { count - 1 }) % count);
    }

    fn turn_wheel(&mut self, delta: i32, at: Point) {
        const NOTCH: i32 = 120;
        self.turns -= delta;
        let rows = self.turns / NOTCH * 3;
        self.turns %= NOTCH;
        let first = self.first.saturating_add_signed(rows as isize);
        self.scroll_to(first);
        // The mouse is now over another one.
        if let Some(row) = self.at(at).filter(|_| rows != 0) {
            self.selected = row;
        }
    }

    fn at(&self, p: Point) -> Option<usize> {
        self.visible().find(|row| self.area(*row).contains(p))
    }

    /// Of a visible row, in pixels from the corner of the window.
    fn area(&self, row: usize) -> Rect {
        row_area(row - self.first).to_pixels(self.scale as f32)
    }

    fn edit(&mut self, edit: Edit) {
        let before = self.field.text().len();
        self.field.edit(edit);
        // Moving in the text does not change the results.
        if self.field.text().len() != before {
            self.search();
        }
    }

    fn insert(&mut self, text: &str) {
        self.field.insert(text);
        self.search();
    }

    /// Characters come as UTF-16.
    fn type_unit(&mut self, unit: u16) {
        let units = self.half.take().into_iter().chain([unit]);
        match char::decode_utf16(units).last() {
            Some(Ok(c)) if !c.is_control() => self.insert(c.encode_utf8(&mut [0; 4])),
            Some(Err(_)) if (0xD800..0xDC00).contains(&unit) => self.half = Some(unit),
            _ => {}
        }
    }

    fn press(&mut self, vk: u8, mods: Mods) -> Reaction {
        // Together, they type characters.
        let ctrl = mods.ctrl && !mods.alt;
        match key(vk) {
            VK_ESCAPE => return Reaction::CLOSE,
            VK_RETURN => return self.activate(self.selected, ctrl && mods.shift),
            VK_DOWN => self.step(true),
            VK_UP => self.step(false),
            VK_TAB => self.step(!mods.shift),
            VK_NEXT => self.select(self.selected + ROWS),
            VK_PRIOR => self.select(self.selected.saturating_sub(ROWS)),
            VK_LEFT => self.edit(if ctrl { Edit::WordLeft } else { Edit::Left }),
            VK_RIGHT => self.edit(if ctrl { Edit::WordRight } else { Edit::Right }),
            VK_HOME => self.edit(Edit::Start),
            VK_END => self.edit(Edit::End),
            VK_BACK => self.edit(if ctrl { Edit::DeleteWord } else { Edit::Backspace }),
            VK_DELETE => self.edit(Edit::Delete),
            VK_N | VK_J if ctrl => self.step(true),
            VK_P | VK_K if ctrl => self.step(false),
            VK_U if ctrl => self.edit(Edit::Clear),
            VK_W if ctrl => self.edit(Edit::DeleteWord),
            VK_V if ctrl => {
                if let Some(text) = launch::paste() {
                    self.insert(&text);
                }
            }
            _ => {}
        }
        Reaction::default()
    }

    fn activate(&self, row: usize, elevated: bool) -> Reaction {
        let Some(Row { entry, .. }) = self.rows.get(row) else { return Reaction::default() };
        if let Some(key) = entry.key() {
            let _ = self.messages.send(Message::Used(key));
        }
        let command = match &entry.target {
            Target::Program(id) => Command::Launch(Launch { elevated, ..Launch::program(id) }),
            Target::Command(text) => Command::Launch(Launch { elevated, ..Launch::command(text) }),
            Target::Window(id) => Command::Run(Action::FocusWindow(*id)),
            Target::Action(action) => Command::Run(action.clone()),
            Target::Copy(text) => Command::Copy(text.clone()),
        };
        Reaction { close: true, run: Some(command) }
    }

    // ----- Drawing -----

    fn look(&self) -> Look {
        let icons = self.rows[self.visible()].iter().map(|r| self.icon(r).map(|i| i.id()));
        Look {
            search: self.search,
            caret: self.field.before().len(),
            selected: self.selected,
            first: self.first,
            icons: icons.collect(),
        }
    }

    fn font(&self, size: f32, weight: Weight) -> Font<'_> {
        let bar = &self.config.bar;
        Font { family: &bar.font, size: bar.font_size * size, weight }
    }

    fn draw_field(&self, canvas: &Canvas) -> Result<()> {
        let theme = &self.config.theme;
        let whole = Area::new(0.0, 0.0, WIDTH, HEIGHT);
        canvas.fill(whole, RADIUS, theme.surface.alpha(0xfa));
        canvas.outline(whole, RADIUS, 1.5, theme.accent);
        canvas.fill(Area::new(1.5, FIELD_HEIGHT, WIDTH - 3.0, 1.0), 0.0, theme.overlay);

        let line = Area::new(0.0, 0.0, WIDTH, FIELD_HEIGHT);
        if let Some(icon) = canvas.icon(SEARCH, 18.0) {
            let left = Area { x: PADDING, w: ICON_WIDTH - PADDING, ..line };
            canvas.write(&icon, left, Align::Center, theme.accent);
        }
        let area = Area { x: ICON_WIDTH, w: WIDTH - ICON_WIDTH - 2.0 * PADDING, ..line };
        let font = self.font(1.45, Weight::Normal);
        let (shown, caret) = fit(canvas, &self.field, font, area.w - CARET);
        if self.field.text().is_empty() {
            if let Some(text) = canvas.text(PLACEHOLDER, font) {
                let area = Area { x: area.x + 2.0 * CARET, w: area.w - 2.0 * CARET, ..area };
                canvas.write(&text, area, Align::Left, theme.muted);
            }
        } else if let Some(text) = canvas.text(shown, font) {
            canvas.write(&text, area, Align::Left, theme.text);
        }
        let height = font.size * 1.35;
        let top = (FIELD_HEIGHT - height) / 2.0;
        canvas.fill(Area::new(area.x + caret, top, CARET, height), 1.0, theme.accent);
        Ok(())
    }

    fn draw_rows(&self, canvas: &Canvas) -> Result<()> {
        let theme = &self.config.theme;
        for (index, row) in self.rows[self.visible()].iter().enumerate() {
            let area = row_area(index);
            let selected = self.first + index == self.selected;
            if selected {
                canvas.fill(area, 8.0, theme.overlay);
                let mark = Area::new(area.x, area.y + 13.0, 3.0, area.h - 26.0);
                canvas.fill(mark, 1.5, theme.accent);
            }
            let left = Area { w: ICON_WIDTH - PADDING, ..area };
            let (x, y) = (left.x + (left.w - ICON) / 2.0, left.y + (left.h - ICON) / 2.0);
            let square = Area::new(x, y, ICON, ICON);
            match (&row.picture, self.icon(row)) {
                (_, Some(icon)) => canvas.image(&icon, square, 0.0),
                (Picture::Glyph(glyph), _) => {
                    if let Some(glyph) = canvas.icon(glyph, 18.0) {
                        canvas.write(&glyph, square, Align::Center, theme.accent);
                    }
                }
                (Picture::Icon(_), None) => {
                    let square = square.inset(1.0);
                    let tint = if selected { theme.surface } else { theme.overlay };
                    canvas.fill(square, 7.0, tint);
                    let letter = row.entry.name.chars().find(|c| c.is_alphanumeric());
                    let letter = letter.map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                    if let Some(letter) = canvas.text(&letter, self.font(1.15, Weight::Bold)) {
                        canvas.write(&letter, square, Align::Center, theme.muted);
                    }
                }
            }

            let detail = canvas.text(&row.detail, self.font(0.92, Weight::Normal));
            let right = detail.as_ref().map_or(0.0, |detail| detail.width + 16.0);
            let inner = Area { x: ICON_WIDTH, w: area.right() - 12.0 - ICON_WIDTH, ..area };
            if let Some(detail) = &detail {
                canvas.write(detail, inner, Align::Right, theme.muted);
            }
            if let Some(name) = canvas.text(&row.entry.name, self.font(1.08, Weight::Normal)) {
                for (start, length) in ranges(&row.entry.name, &row.letters) {
                    canvas.tint(&name, start, length, theme.accent)?;
                }
                let area = Area { w: inner.w - right, ..inner };
                canvas.write(&name, area, Align::Left, theme.text);
            }
        }

        let footer = Area::new(0.0, HEIGHT - FOOTER, WIDTH, FOOTER);
        canvas.fill(Area { x: 1.5, w: WIDTH - 3.0, h: 1.0, ..footer }, 0.0, theme.overlay);
        let inner = Area { x: 18.0, w: WIDTH - 36.0, ..footer };
        let small = self.font(0.85, Weight::Normal);
        let selected = self.rows.get(self.selected);
        if let Some(hint) = canvas.text(selected.map_or("", hint), small) {
            canvas.write(&hint, inner, Align::Left, theme.muted);
        }
        let count = match self.rows.len() {
            count if count > ROWS => format!("{} / {count}", self.selected + 1),
            _ => String::new(),
        };
        if let Some(count) = canvas.text(&count, small) {
            canvas.write(&count, inner, Align::Right, theme.muted);
        }
        Ok(())
    }
}

/// Of the icons to prepare, for a monitor of this scale.
pub fn icon_side(scale: f64) -> u32 {
    (f64::from(ICON) * scale).ceil() as u32
}

/// What a window is called, its program, and its workspace.
fn describe_window(id: WindowId, workspace: u8) -> Option<(Entry, String, u8)> {
    let name = Some(window::title(id)).filter(|title| !title.is_empty())?;
    let exe = window::program(id);
    let file = exe.rsplit(['\\', '/']).next().unwrap_or_default();
    let alias = file.rsplit_once('.').map_or(file, |(stem, _)| stem).to_owned();
    Some((Entry { name, aliases: vec![alias], target: Target::Window(id) }, exe, workspace))
}

/// Every action that makes sense here, with its shortcut.
fn actions(config: &Config) -> Vec<(Entry, Option<String>)> {
    let entry = |(name, description): (&'static str, &'static str)| {
        let action: Action = name.parse().ok()?;
        // The menu asks before anything that closes everything.
        let is_drastic =
            matches!(action, Action::Power(Power::SignOut | Power::Restart | Power::ShutDown));
        if action.needs_mouse() || action == Action::ShowLauncher || is_drastic {
            return None;
        }
        let keys = shortcut(&config.binds, &action, &character);
        let mut chars = description.chars();
        let first = chars.next()?.to_uppercase();
        let entry = Entry {
            name: first.chain(chars).collect(),
            aliases: vec![name.to_owned()],
            target: Target::Action(action),
        };
        Some((entry, keys))
    };
    let theme = |theme: Theme| {
        let action = Action::SetTheme(theme);
        let keys = shortcut(&config.binds, &action, &character);
        let name = format!("Thème {}", theme.label());
        Some((Entry { name, aliases: Vec::new(), target: Target::Action(action) }, keys))
    };
    every_action().filter_map(entry).chain(Theme::ALL.into_iter().filter_map(theme)).collect()
}

fn hint(row: &Row) -> &'static str {
    match &row.entry.target {
        Target::Program(_) => "Entrée : ouvrir    Ctrl+Maj+Entrée : ouvrir en administrateur",
        Target::Window(_) => "Entrée : aller à cette fenêtre",
        Target::Action(_) => "Entrée : le faire",
        Target::Copy(_) => "Entrée : copier le résultat",
        Target::Command(_) => match row.picture {
            Picture::Glyph(WEB) => "Entrée : ouvrir dans le navigateur",
            _ => "Entrée : exécuter    Ctrl+Maj+Entrée : exécuter en administrateur",
        },
    }
}

fn row_area(index: usize) -> Area {
    let y = FIELD_HEIGHT + PADDING + ROW_HEIGHT * index as f32;
    Area::new(PADDING, y, WIDTH - 2.0 * PADDING, ROW_HEIGHT)
}

/// The part of the text that is displayed, and where the caret is: the end of a long text
/// is what matters while typing.
fn fit<'a>(canvas: &Canvas, field: &'a Field, font: Font, room: f32) -> (&'a str, f32) {
    let before = field.before();
    let width = |text: &str| canvas.text(text, font).map_or(0.0, |text: Text| text.width);
    let starts: Vec<usize> = before.char_indices().map(|(i, _)| i).chain([before.len()]).collect();
    let first = starts.partition_point(|start| width(&before[*start..]) > room);
    let start = starts.get(first).copied().unwrap_or(before.len());
    (&field.text()[start..], width(&before[start..]).min(room))
}

/// Neighboring letters together, as positions and lengths in UTF-16.
fn ranges(name: &str, letters: &[usize]) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    let mut at = 0;
    for (i, c) in name.chars().enumerate() {
        let length = c.len_utf16() as u32;
        if letters.binary_search(&i).is_ok() {
            match ranges.last_mut() {
                Some((start, known)) if *start + *known == at => *known += length,
                _ => ranges.push((at, length)),
            }
        }
        at += length;
    }
    ranges
}

impl View for Launcher {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        self.content.update();
        self.draw(canvas)
    }

    fn handle(&mut self, input: Input) -> Reaction {
        self.content.handle(input)
    }

    fn is_clickable(&self, at: Point) -> bool {
        self.content.at(at).is_some()
    }

    fn describe(&self) -> Value {
        self.content.describe()
    }
}

impl Content {
    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Hover(at) => {
                if let Some(row) = self.at(at) {
                    self.selected = row;
                }
            }
            Input::Click(at) => {
                if let Some(row) = self.at(at) {
                    return self.activate(row, false);
                }
            }
            Input::Wheel(delta, at) => self.turn_wheel(delta, at),
            Input::Key(vk, mods) => return self.press(vk, mods),
            Input::Unit(unit) => self.type_unit(unit),
            _ => {}
        }
        Reaction::default()
    }

    fn describe(&self) -> Value {
        let row = |index: usize| {
            let (row, area) = (&self.rows[index], self.area(index));
            let kind = match &row.entry.target {
                Target::Program(_) => "program",
                Target::Window(_) => "window",
                Target::Action(_) => "action",
                Target::Command(_) => "command",
                Target::Copy(_) => "copy",
            };
            json!({
                "kind": kind,
                "name": row.entry.name,
                "detail": row.detail,
                "icon": self.icon(row).is_some(),
                "selected": index == self.selected,
                "rect": Rect { x: self.rect.x + area.x, y: self.rect.y + area.y, ..area },
            })
        };
        json!({
            "panel": "launcher",
            "rect": self.rect,
            "text": self.field.text(),
            "programs": self.programs.len(),
            "rows": self.visible().map(row).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_make_ranges() {
        assert_eq!(ranges("Paramètres", &[0, 1, 2, 5]), [(0, 3), (5, 1)]);
        assert_eq!(ranges("a😀bc", &[1, 2]), [(1, 3)]);
        assert_eq!(ranges("abc", &[]), []);
    }

    #[test]
    fn long_texts_end_at_the_caret() {
        let canvas = Canvas::new().unwrap();
        let font = Font { family: "Segoe UI", size: 14.0, weight: Weight::Normal };
        let mut field = Field::default();
        assert_eq!(fit(&canvas, &field, font, 200.0), ("", 0.0));
        field.insert("abc");
        let (text, caret) = fit(&canvas, &field, font, 200.0);
        assert!(text == "abc" && caret > 0.0 && caret < 100.0, "{caret}");
        field.insert(&"é".repeat(300));
        let (text, caret) = fit(&canvas, &field, font, 200.0);
        assert!(text.len() > 10 && text.len() < 200 && caret <= 200.0, "{} {caret}", text.len());
        field.edit(Edit::Start);
        assert_eq!(fit(&canvas, &field, font, 200.0).0.len(), 603);
    }
}
