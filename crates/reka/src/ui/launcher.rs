//! The launcher: a line of text on a piece of glass, and what corresponds to it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Instant;

use reka_core::action::{catalog as every_action, Power};
use reka_core::bar::Command;
use reka_core::field::{Edit, Field};
use reka_core::icons::{self, Art};
use reka_core::image::Image;
use reka_core::keys::Mods;
use reka_core::launcher::{completion, guesses, Entry, Launch, Target};
use reka_core::sheet::shortcut;
use reka_core::symbols::Symbol;
use reka_core::theme::Theme;
use reka_core::{Action, Config, Point, Rect, WindowId};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::catalog::{Catalog, Message};
use super::kit::Kit;
use super::pane::{Matter, Pane};
use super::panel::{Kind, Panel};
use super::sheet::character;
use super::{key, Input, Live, Reaction, Spot, View};
use crate::{launch, window};

const WIDTH: f32 = 680.0;
const FIELD_HEIGHT: f32 = 56.0;
const ROW_HEIGHT: f32 = 46.0;
/// Visible at the same time.
const ROWS: usize = 8;
/// Around the results.
const PADDING: f32 = 8.0;
/// Room for the icon, on the left of the names.
const ICON_WIDTH: f32 = 52.0;
/// Of the icons, in logical pixels, and of the one of what is chosen, next to the text.
const ICON: f32 = 34.0;
const LARGE_ICON: f32 = 36.0;
const RADIUS: f32 = 26.0;
const TEXT: f32 = 22.0;
const CARET: f32 = 2.0;
/// Free room around the window, at least.
const MARGIN: f64 = 16.0;
/// Results that can be scrolled to.
const MOST: usize = 60;
/// How long the caret can be seen, then not.
const BLINK: u128 = 530;

const PLACEHOLDER: &str = "Recherche Spotlight";

struct Row {
    entry: Entry,
    /// On the right.
    detail: String,
    picture: Picture,
}

enum Picture {
    Drawn(Art),
    /// What the catalog calls it.
    Icon(String),
}

pub struct Launcher {
    panel: Panel,
    pane: Pane,
    content: Content,
    drawn: Option<Look>,
}

struct Content {
    config: Arc<Config>,
    catalog: Arc<Catalog>,
    messages: Sender<Message>,
    scale: f64,
    /// With all of its rows.
    whole: Rect,
    /// As of the last search.
    programs: Arc<Vec<Entry>>,
    /// Open windows, with their program and their workspace.
    windows: Vec<(Entry, String, u8)>,
    actions: Vec<(Entry, Option<String>)>,
    /// What was drawn for them.
    pictures: HashMap<Art, Arc<Image>>,
    field: Field,
    /// First half of a character that needs two.
    half: Option<u16>,
    rows: Vec<Row>,
    /// Whether there are results without any text.
    is_unfolded: bool,
    selected: usize,
    /// First visible row.
    first: usize,
    /// Turns of the wheel that did not make a whole row yet.
    turns: i32,
    /// Counts the searches.
    search: u32,
    /// When the text was changed last.
    typed: Instant,
}

/// Everything that the drawing depends on.
#[derive(PartialEq)]
struct Look {
    search: u32,
    caret: usize,
    has_caret: bool,
    rows: usize,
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
        let height = height(ROWS);
        let scale = (room(spot.work.w) / f64::from(WIDTH))
            .min(room(spot.work.h) / f64::from(height))
            .min(spot.scale);
        let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
        let (w, h) = (pixels(WIDTH), pixels(height));
        let x = spot.work.x + (spot.work.w - w) / 2;
        // A little above the middle, without going out of the screen with every row.
        let lowest = spot.work.bottom() - h - (MARGIN * spot.scale) as i32;
        let y = (spot.work.y + spot.work.h * 22 / 100).min(lowest);
        let whole = Rect::new(x, y, w, h);

        let _ = messages.send(Message::Open(super::catalog::side(scale)));
        let mut content = Content {
            config: config.clone(),
            catalog: catalog.clone(),
            messages: messages.clone(),
            scale,
            whole,
            programs: catalog.programs(),
            windows: windows.into_iter().filter_map(|(id, n)| describe_window(id, n)).collect(),
            actions: actions(config),
            pictures: HashMap::new(),
            field: Field::default(),
            half: None,
            rows: Vec::new(),
            is_unfolded: false,
            selected: 0,
            first: 0,
            turns: 0,
            search: 0,
            typed: Instant::now(),
        };
        content.search();
        let pane = Pane::new(Matter::Panel, RADIUS, &config.theme);
        let mut panel = Panel::new(Kind::Focusable)?;
        panel.expect(whole, &pane, scale);
        let mut launcher = Self { panel, pane, content, drawn: None };
        launcher.draw(canvas)?;
        Ok(launcher)
    }

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        let Self { panel, pane, content, drawn } = self;
        let look = Some(content.look());
        if look != *drawn {
            content.draw_pictures();
            panel.paint_glass(canvas, content.rect(), content.scale, pane, |canvas| {
                let kit = Kit::new(canvas, &content.config);
                content.draw_field(&kit);
                content.draw_rows(&kit);
                Ok(())
            })?;
            *drawn = look;
        }
        Ok(())
    }
}

/// With this many results.
fn height(rows: usize) -> f32 {
    FIELD_HEIGHT + if rows == 0 { 0.0 } else { ROW_HEIGHT * rows as f32 + 2.0 * PADDING }
}

impl Content {
    fn rect(&self) -> Rect {
        let height = f64::from(height(self.visible().len())) * self.scale;
        Rect { h: height.round() as i32, ..self.whole }
    }

    // ----- Results -----

    fn search(&mut self) {
        let text = self.field.text();
        let windows = self.windows.iter().map(|(entry, ..)| entry);
        let actions = self.actions.iter().map(|(entry, _)| entry);
        let entries: Vec<Entry> =
            self.programs.iter().chain(windows).chain(actions).cloned().collect();
        let found = self.catalog.search(text, &entries);
        let (first, last) = guesses(text, &self.config.launcher.web_search);
        let found = found.into_iter().take(MOST).map(|found| entries[found.index].clone());
        self.rows =
            first.into_iter().chain(found).chain(last).map(|entry| self.row(entry)).collect();
        self.search += 1;
        self.selected = 0;
        self.first = 0;
        self.want_icons();
    }

    fn row(&self, entry: Entry) -> Row {
        let (detail, picture) = match &entry.target {
            Target::Program(id) => ("Application".into(), Picture::Icon(id.clone())),
            Target::Window(_) => {
                let known = self.windows.iter().find(|(e, ..)| e.target == entry.target);
                let (exe, n) = known.map_or(("", 0), |(_, exe, n)| (exe.as_str(), *n));
                (format!("Bureau {n}"), Picture::Icon(exe.to_owned()))
            }
            Target::Action(action) => {
                let known = self.actions.iter().find(|(e, _)| e.target == entry.target);
                let keys = known.and_then(|(_, keys)| keys.clone());
                (keys.unwrap_or_else(|| "Action".into()), Picture::Drawn(art_of(action)))
            }
            Target::Command(command) if is_web(command) => {
                ("Web".into(), Picture::Drawn(plate(Symbol::Globe, 0x4db5ff, 0x0b62f2)))
            }
            Target::Command(_) => ("Commande".into(), Picture::Drawn(Art::Terminal)),
            Target::Copy(_) => ("Copier".into(), Picture::Drawn(Art::Calculator)),
        };
        Row { entry, detail, picture }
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

    /// Nothing before something is typed, unless it is asked for.
    fn is_folded(&self) -> bool {
        self.field.text().is_empty() && !self.is_unfolded
    }

    fn visible(&self) -> Range<usize> {
        if self.is_folded() {
            return 0..0;
        }
        self.first..(self.first + ROWS).min(self.rows.len())
    }

    fn chosen(&self) -> Option<&Row> {
        self.rows.get(self.selected).filter(|_| !self.is_folded())
    }

    fn icon(&self, row: &Row) -> Option<Arc<Image>> {
        match &row.picture {
            Picture::Icon(id) => self.catalog.icon(id),
            Picture::Drawn(art) => self.pictures.get(art).cloned(),
        }
    }

    /// Those that are not known yet.
    fn draw_pictures(&mut self) {
        let side = (LARGE_ICON * self.scale as f32 / 0.86).ceil() as i32;
        for row in self.visible().chain([self.selected]) {
            let Some(Row { picture: Picture::Drawn(art), .. }) = self.rows.get(row) else {
                continue;
            };
            let draw = || Arc::new(icons::draw(*art, side));
            self.pictures.entry(*art).or_insert_with(draw);
        }
    }

    fn want_icons(&self) {
        let ids = self.rows[self.visible()].iter().filter_map(|row| match &row.picture {
            Picture::Icon(id) => Some(id.clone()),
            Picture::Drawn(_) => None,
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
        if self.is_folded() {
            self.is_unfolded = true;
            return self.want_icons();
        }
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

    /// Of a visible row, in pixels from the corner of the glass.
    fn area(&self, row: usize) -> Rect {
        row_area(row - self.first).to_pixels(self.scale as f32)
    }

    fn edit(&mut self, edit: Edit) {
        self.typed = Instant::now();
        let before = self.field.text().len();
        self.field.edit(edit);
        // Moving in the text does not change the results.
        if self.field.text().len() != before {
            self.search();
        }
    }

    fn insert(&mut self, text: &str) {
        self.typed = Instant::now();
        self.field.insert(text);
        self.search();
    }

    /// Characters come as UTF-16.
    fn type_unit(&mut self, unit: u16) {
        if let Some(c) = character_of(&mut self.half, unit) {
            self.insert(c.encode_utf8(&mut [0; 4]));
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
            VK_N | VK_J if ctrl => self.step(true),
            VK_P | VK_K if ctrl => self.step(false),
            VK_V if ctrl => {
                if let Some(text) = launch::paste() {
                    self.insert(&text);
                }
            }
            _ => {
                if let Some(edit) = edit_of(vk, ctrl) {
                    self.edit(edit);
                }
            }
        }
        Reaction::default()
    }

    fn activate(&self, row: usize, elevated: bool) -> Reaction {
        let Some(Row { entry, .. }) = self.rows.get(row).filter(|_| !self.is_folded()) else {
            return Reaction::default();
        };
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
        let visible = self.rows[self.visible()].iter().chain(self.chosen());
        // Those that are drawn here are there as soon as they are needed.
        let icons = visible.map(|row| match &row.picture {
            Picture::Icon(id) => self.catalog.icon(id).map(|icon| icon.id()),
            Picture::Drawn(_) => None,
        });
        Look {
            search: self.search,
            caret: self.field.before().len(),
            has_caret: self.typed.elapsed().as_millis() / BLINK % 2 == 0,
            rows: self.visible().len(),
            selected: self.selected,
            first: self.first,
            icons: icons.collect(),
        }
    }

    fn draw_field(&self, kit: &Kit) {
        let canvas = kit.canvas;
        let line = Area::new(0.0, 0.0, WIDTH, FIELD_HEIGHT);
        let left = Area { x: 8.0, w: ICON_WIDTH, ..line };
        canvas.symbol(Symbol::Search, left.square(21.0), kit.ink(0.62));
        let mut area = Area { x: 60.0, w: WIDTH - 60.0 - 22.0, ..line };
        if let Some(icon) = self.chosen().and_then(|row| self.icon(row)) {
            let side = LARGE_ICON;
            let square = Area::new(WIDTH - side - 14.0, 0.0, side, FIELD_HEIGHT).square(side);
            canvas.image(&icon, square, 0.0);
            area.w -= side;
        }
        let font = kit.font(TEXT, Weight::Normal);
        let (shown, caret) = fit(canvas, &self.field, font, area.w - CARET);
        if self.field.text().is_empty() {
            let area = Area { x: area.x + 2.0 * CARET, w: area.w - 2.0 * CARET, ..area };
            kit.write(PLACEHOLDER, (TEXT, Weight::Normal), area, Align::Left, kit.ink(0.42));
        } else if let Some(text) = canvas.text(shown, font) {
            canvas.write(&text, area, Align::Left, kit.ink(1.0));
            // What Enter would open, as long as nothing is written there.
            let rest = Area { x: area.x + text.width + 1.0, w: area.w - text.width, ..area };
            let is_at_end = self.field.before().len() == self.field.text().len();
            if let Some(row) = self.chosen().filter(|_| is_at_end && rest.w > 40.0) {
                let more = completion(self.field.text(), &row.entry.name);
                kit.write(&more, (TEXT, Weight::Normal), rest, Align::Left, kit.ink(0.42));
            }
        }
        if self.typed.elapsed().as_millis() / BLINK % 2 == 0 {
            let height = TEXT * 1.3;
            let top = (FIELD_HEIGHT - height) / 2.0;
            let line = Area::new(area.x + caret, top, CARET, height);
            canvas.fill(line, 1.0, kit.theme.accent);
        }
        if !self.visible().is_empty() {
            kit.separator(18.0, FIELD_HEIGHT, WIDTH - 36.0);
        }
    }

    fn draw_rows(&self, kit: &Kit) {
        let canvas = kit.canvas;
        for (index, row) in self.rows[self.visible()].iter().enumerate() {
            let area = row_area(index);
            let selected = self.first + index == self.selected;
            if selected {
                canvas.pebble(area, 13.0, kit.ink(0.12));
            }
            let left = Area { x: area.x + 4.0, w: ICON_WIDTH, ..area };
            let square = left.square(ICON);
            match self.icon(row) {
                Some(icon) => canvas.image(&icon, square, 0.0),
                None => canvas.pebble(square.inset(2.5), 7.0, kit.ink(0.12)),
            }
            let x = area.x + 4.0 + ICON_WIDTH;
            let inner = Area { x, w: area.right() - 16.0 - x, ..area };
            let detail = kit.measure(&row.detail, 13.0, Weight::Normal);
            let right = detail.as_ref().map_or(0.0, |detail| detail.width + 16.0);
            if let Some(detail) = &detail {
                canvas.write(detail, inner, Align::Right, kit.ink(0.5));
            }
            let name = Area { w: inner.w - right, ..inner };
            kit.write(&row.entry.name, (15.0, Weight::Medium), name, Align::Left, kit.ink(1.0));
        }
        if self.rows.len() > ROWS && !self.visible().is_empty() {
            // How far the list goes on.
            let room = ROW_HEIGHT * ROWS as f32;
            let h = (room * ROWS as f32 / self.rows.len() as f32).max(24.0);
            let part = self.first as f32 / (self.rows.len() - ROWS) as f32;
            let y = FIELD_HEIGHT + PADDING + (room - h) * part;
            canvas.pebble(Area::new(WIDTH - 5.5, y, 3.0, h), 1.5, kit.ink(0.25));
        }
    }
}

const fn plate(symbol: Symbol, top: u32, bottom: u32) -> Art {
    Art::Plate { symbol, top, bottom, ink: 0xffffff }
}

fn is_web(address: &str) -> bool {
    address.starts_with("http")
}

/// The picture of an action.
fn art_of(action: &Action) -> Art {
    let gray = |symbol| plate(symbol, 0x9a9ca4, 0x5c5e66);
    let blue = |symbol| plate(symbol, 0x4db5ff, 0x0b62f2);
    match action {
        Action::SetTheme(_) | Action::ShowThemes => plate(Symbol::Palette, 0xff9f43, 0xe8468a),
        Action::ToggleAppearance => gray(Symbol::HalfCircle),
        Action::ShowLaunchpad => Art::Applications,
        Action::ShowOverview => plate(Symbol::Cascade, 0x5e6ad2, 0x3b3f9e),
        Action::ShowControls => gray(Symbol::Controls),
        Action::ShowPlayer => plate(Symbol::Music, 0xff6a7d, 0xf0204a),
        Action::ShowMixer => gray(Symbol::SpeakerHigh),
        Action::ShowCalendar => plate(Symbol::Calendar, 0xff6b5e, 0xe0352b),
        Action::ShowBinds | Action::ToggleBinds => gray(Symbol::Keyboard),
        Action::ToggleAwake => plate(Symbol::Cup, 0xc49a6c, 0x7d5533),
        Action::Power(Power::Lock) => gray(Symbol::Lock),
        Action::Power(Power::Sleep) => plate(Symbol::Moon, 0x6f73d9, 0x3a3c9c),
        Action::Power(_) | Action::ShowPowerMenu | Action::Quit => gray(Symbol::Power),
        Action::OpenConfig | Action::ReloadConfig => gray(Symbol::Sliders),
        Action::FocusWorkspace(_)
        | Action::FocusWorkspaceNext
        | Action::FocusWorkspacePrev
        | Action::FocusWorkspaceLast
        | Action::MoveToWorkspace(_) => blue(Symbol::Layers),
        Action::Spawn(_) => Art::Terminal,
        _ => blue(Symbol::Window),
    }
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

fn row_area(index: usize) -> Area {
    let y = FIELD_HEIGHT + PADDING + ROW_HEIGHT * index as f32;
    Area::new(PADDING, y, WIDTH - 2.0 * PADDING, ROW_HEIGHT)
}

// ----- Typing -----

/// What a key does to a text.
pub(super) fn edit_of(vk: u8, ctrl: bool) -> Option<Edit> {
    Some(match key(vk) {
        VK_LEFT if ctrl => Edit::WordLeft,
        VK_LEFT => Edit::Left,
        VK_RIGHT if ctrl => Edit::WordRight,
        VK_RIGHT => Edit::Right,
        VK_HOME => Edit::Start,
        VK_END => Edit::End,
        VK_BACK if ctrl => Edit::DeleteWord,
        VK_BACK => Edit::Backspace,
        VK_DELETE => Edit::Delete,
        VK_U if ctrl => Edit::Clear,
        VK_W if ctrl => Edit::DeleteWord,
        _ => return None,
    })
}

/// The character that was typed, once all of it is there: some of them come in two halves.
pub(super) fn character_of(half: &mut Option<u16>, unit: u16) -> Option<char> {
    let units = half.take().into_iter().chain([unit]);
    match char::decode_utf16(units).last() {
        Some(Ok(c)) => Some(c).filter(|c| !c.is_control()),
        Some(Err(_)) if (0xD800..0xDC00).contains(&unit) => {
            *half = Some(unit);
            None
        }
        _ => None,
    }
}

/// The part of the text that is displayed, and where the caret is: the end of a long text
/// is what matters while typing.
pub(super) fn fit<'a>(canvas: &Canvas, field: &'a Field, font: Font, room: f32) -> (&'a str, f32) {
    let before = field.before();
    let width = |text: &str| canvas.text(text, font).map_or(0.0, |text| text.width);
    let starts: Vec<usize> = before.char_indices().map(|(i, _)| i).chain([before.len()]).collect();
    let first = starts.partition_point(|start| width(&before[*start..]) > room);
    let start = starts.get(first).copied().unwrap_or(before.len());
    (&field.text()[start..], width(&before[start..]).min(room))
}

impl View for Launcher {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    /// Of the caret.
    fn is_moving(&self) -> bool {
        true
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        self.content.update();
        self.draw(canvas)
    }

    fn handle(&mut self, input: Input) -> Reaction {
        self.content.handle(input)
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
        let rect = self.rect();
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
                "rect": area.offset(rect.x, rect.y),
            })
        };
        json!({
            "panel": "launcher",
            "rect": rect,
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
    fn long_texts_end_at_the_caret() {
        let canvas = Canvas::new().unwrap();
        let font = Font { family: "Inter", size: 14.0, weight: Weight::Normal };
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

    #[test]
    fn characters_come_whole() {
        let mut half = None;
        assert_eq!(character_of(&mut half, u16::from(b'a')), Some('a'));
        assert_eq!(character_of(&mut half, 8), None);
        let units: Vec<u16> = "😀".encode_utf16().collect();
        assert_eq!(character_of(&mut half, units[0]), None);
        assert_eq!(character_of(&mut half, units[1]), Some('😀'));
    }
}
