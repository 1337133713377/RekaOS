//! The control center: radios, appearance, brightness, sound, music and a few tools, on tiles.

use std::sync::Arc;
use std::time::Instant;

use reka_core::action::Power;
use reka_core::bar::{one_line, Command, Network, Song, Volume};
use reka_core::controls::{Change, Controls, Expected, Radio};
use reka_core::image::Image;
use reka_core::mixer::{Eager, Mixer, Target};
use reka_core::symbols::Symbol;
use reka_core::{Action, Config, Point, Rect, Size};
use serde_json::{json, Map, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_M, VK_RIGHT, VK_SPACE, VK_UP,
};

use super::canvas::{Align, Area, Canvas, Weight};
use super::kit::{self, Kit};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};
use crate::power;

const WIDTH: f32 = 326.0;
const PADDING: f32 = 13.0;
const GAP: f32 = 11.0;
/// Of a small tile, and of its corners.
const LOW: f32 = 62.0;
const RADIUS: f32 = 17.0;
/// Of the round buttons on the tiles.
const DISC: f32 = 30.0;
/// Of a line that is pulled.
const THICK: f32 = 22.0;
/// Percentage points, for a key.
const STEP: i8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Wifi,
    Bluetooth,
    Airplane,
    Dark,
    Awake,
    Brightness,
    Volume,
    /// Where sound goes, and how loud each application is.
    Output,
    Music,
    PlayPause,
    Next,
    Lock,
    Capture,
    Calculator,
    Settings,
}

impl Part {
    const TOOLS: [Self; 4] = [Self::Lock, Self::Capture, Self::Calculator, Self::Settings];

    const fn name(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Bluetooth => "bluetooth",
            Self::Airplane => "airplane",
            Self::Dark => "dark",
            Self::Awake => "awake",
            Self::Brightness => "brightness",
            Self::Volume => "volume",
            Self::Output => "output",
            Self::Music => "music",
            Self::PlayPause => "play",
            Self::Next => "next",
            Self::Lock => "lock",
            Self::Capture => "capture",
            Self::Calculator => "calculator",
            Self::Settings => "settings",
        }
    }
}

/// Where everything is, in logical pixels.
#[derive(Clone, Debug, Default, PartialEq)]
struct Layout {
    /// What can be clicked. The first ones are in front.
    parts: Vec<(Part, Area)>,
    tiles: Vec<Area>,
    height: f32,
}

impl Layout {
    fn new(has_brightness: bool, has_sound: bool) -> Self {
        let mut layout = Self::default();
        let width = WIDTH - 2.0 * PADDING;
        let half = (width - GAP) / 2.0;
        let right = PADDING + half + GAP;
        let mut y = PADDING;

        let tall = 2.0 * LOW + GAP;
        layout.tiles.push(Area::new(PADDING, y, half, tall));
        for (n, part) in [Part::Wifi, Part::Bluetooth, Part::Airplane].into_iter().enumerate() {
            let line = tall / 3.0;
            layout.parts.push((part, Area::new(PADDING, y + n as f32 * line, half, line)));
        }
        for (n, part) in [Part::Dark, Part::Awake].into_iter().enumerate() {
            let tile = Area::new(right, y + n as f32 * (LOW + GAP), half, LOW);
            layout.tiles.push(tile);
            layout.parts.push((part, tile));
        }
        y += tall + GAP;

        if has_brightness {
            let tile = Area::new(PADDING, y, width, LOW);
            layout.tiles.push(tile);
            layout.parts.push((Part::Brightness, track(tile, 0.0)));
            y += LOW + GAP;
        }
        if has_sound {
            let tile = Area::new(PADDING, y, width, LOW);
            layout.tiles.push(tile);
            let button =
                Area::new(tile.right() - DISC - 9.0, tile.bottom() - DISC - 7.0, DISC, DISC);
            layout.parts.push((Part::Output, button));
            layout.parts.push((Part::Volume, track(tile, DISC + 10.0)));
            y += LOW + GAP;
        }

        let tile = Area::new(PADDING, y, width, LOW + 6.0);
        layout.tiles.push(tile);
        let button = |n: f32| Area::new(tile.right() - 8.0 - n * 38.0, tile.y, 38.0, tile.h);
        layout.parts.push((Part::Next, button(1.0)));
        layout.parts.push((Part::PlayPause, button(2.0)));
        layout.parts.push((Part::Music, tile));
        y += tile.h + GAP;

        let count = Part::TOOLS.len() as f32;
        let w = (width - (count - 1.0) * GAP) / count;
        for (n, part) in Part::TOOLS.into_iter().enumerate() {
            let tile = Area::new(PADDING + n as f32 * (w + GAP), y, w, LOW - 8.0);
            layout.tiles.push(tile);
            layout.parts.push((part, tile));
        }
        layout.height = y + LOW - 8.0 + PADDING;
        layout
    }

    fn area(&self, part: Part) -> Option<Area> {
        self.parts.iter().find(|(known, _)| *known == part).map(|(_, area)| *area)
    }

    fn size(&self, scale: f64) -> Size {
        let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
        Size { w: pixels(WIDTH), h: pixels(self.height) }
    }
}

/// The line to pull on a tile that has a title above it.
fn track(tile: Area, right: f32) -> Area {
    Area::new(tile.x + 12.0, tile.bottom() - THICK - 11.0, tile.w - 24.0 - right, THICK)
}

pub struct Center {
    panel: Panel,
    config: Arc<Config>,
    spot: Spot,
    anchor: Rect,
    rect: Rect,
    layout: Layout,
    expected: Expected,
    eager: Eager,
    state: State,
    hovered: Option<Part>,
    /// The line that the mouse pulls.
    held: Option<Part>,
    drawn: Option<(State, Option<Part>, Option<Part>)>,
}

/// What the drawing shows.
#[derive(Clone, Default, PartialEq)]
struct State {
    controls: Controls,
    mixer: Mixer,
    is_dark: bool,
    is_awake: bool,
    song: Option<Song>,
    cover: Option<Arc<Image>>,
}

impl Center {
    /// `anchor` is what was clicked.
    pub(super) fn open(
        canvas: &Canvas,
        spot: Spot,
        anchor: Rect,
        live: &Live,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let mut center = Self {
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            spot,
            anchor,
            rect: Rect::default(),
            layout: Layout::default(),
            expected: Expected::default(),
            eager: Eager::default(),
            state: State::default(),
            hovered: None,
            held: None,
            drawn: None,
        };
        center.refresh(canvas, live)?;
        Ok(center)
    }

    fn at(&self, p: Point) -> Option<Part> {
        let scale = self.spot.scale as f32;
        let contains = |area: &Area| area.to_pixels(scale).contains(p);
        self.layout.parts.iter().find(|(_, area)| contains(area)).map(|(part, _)| *part)
    }

    /// What a point of a line stands for, in percents.
    fn percent_at(&self, part: Part, p: Point) -> u8 {
        let Some(area) = self.layout.area(part) else { return 0 };
        // The knob is under the mouse, and does not go past the ends.
        let line = Area { x: area.x + area.h / 2.0, w: area.w - area.h, ..area };
        let line = line.to_pixels(self.spot.scale as f32);
        let share = f64::from(p.x - line.x) / f64::from(line.w.max(1));
        (share * 100.0).round().clamp(0.0, 100.0) as u8
    }

    fn pull(&mut self, at: Point) -> Option<Command> {
        let part = self.held?;
        let percent = self.percent_at(part, at);
        if part == Part::Volume {
            return self.eager.set_percent(&Target::Master, percent, Instant::now());
        }
        // The least that lets one see something.
        let change = Change::Brightness(percent.max(1));
        let is_new = self.state.controls.after(change) != self.state.controls;
        is_new.then(|| self.ask(change))
    }

    fn ask(&mut self, change: Change) -> Command {
        self.expected.ask(change, Instant::now());
        Command::Change(change)
    }

    fn click(&mut self, part: Part) -> Reaction {
        let open = |address: &str| Reaction {
            close: true,
            run: Some(Command::Run(Action::Spawn(address.into()))),
        };
        let stay = |command: Command| Reaction { close: false, run: Some(command) };
        let go = |action: Action| Reaction { close: true, run: Some(Command::Run(action)) };
        let Controls { wifi, bluetooth, .. } = self.state.controls;
        match part {
            Part::Wifi => match wifi {
                Some(on) => stay(self.ask(Change::Radio(Radio::Wifi, !on))),
                None => open("ms-settings:network"),
            },
            Part::Bluetooth => match bluetooth {
                Some(on) => stay(self.ask(Change::Radio(Radio::Bluetooth, !on))),
                None => open("ms-settings:bluetooth"),
            },
            Part::Airplane => open("ms-settings:network-airplanemode"),
            Part::Dark => stay(Command::Run(Action::ToggleAppearance)),
            Part::Awake => stay(Command::Run(Action::ToggleAwake)),
            Part::Output => go(Action::ShowMixer),
            Part::Music => go(Action::ShowPlayer),
            Part::PlayPause => stay(Command::PlayPause),
            Part::Next => stay(Command::NextSong),
            Part::Lock => go(Action::Power(Power::Lock)),
            Part::Capture => open("ms-screenclip:"),
            Part::Calculator => open("calc.exe"),
            Part::Settings => open("ms-settings:"),
            // Already followed since the button is down.
            Part::Brightness | Part::Volume => Reaction::default(),
        }
    }
}

/// Draws all of it.
struct Painter<'a> {
    config: &'a Config,
    layout: &'a Layout,
    state: &'a State,
    hovered: Option<Part>,
}

impl Painter<'_> {
    fn paint(&self, canvas: &Canvas) {
        let kit = Kit::new(canvas, self.config);
        for tile in &self.layout.tiles {
            kit.tile(*tile, RADIUS);
        }
        for (part, area) in &self.layout.parts {
            self.paint_part(&kit, *part, *area);
        }
    }

    fn paint_part(&self, kit: &Kit, part: Part, area: Area) {
        let State { controls, mixer, is_dark, is_awake, .. } = self.state;
        let is_hovered = self.hovered == Some(part);
        let on = |is_on: bool| if is_on { "Activé" } else { "Désactivé" };
        match part {
            Part::Wifi => {
                let (symbol, title, detail, is_on) = network(controls);
                self.paint_line(kit, area, symbol, (title, detail), is_on);
            }
            Part::Bluetooth => {
                let is_on = controls.bluetooth == Some(true);
                let detail = controls.bluetooth.map_or("Non disponible", on);
                self.paint_line(kit, area, Symbol::Bluetooth, ("Bluetooth", detail), is_on);
            }
            Part::Airplane => {
                let is_on = controls.is_silent() == Some(true);
                let detail = if controls.is_silent().is_some() { on(is_on) } else { "Réglages" };
                self.paint_line(kit, area, Symbol::Airplane, ("Mode Avion", detail), is_on);
            }
            Part::Dark => {
                let texts = ("Mode sombre", on(*is_dark));
                self.paint_line(kit, area, Symbol::HalfCircle, texts, *is_dark);
            }
            Part::Awake => {
                let texts = ("Rester éveillé", on(*is_awake));
                self.paint_line(kit, area, Symbol::Cup, texts, *is_awake);
            }
            Part::Brightness => {
                let title = Area { y: area.y - 21.0, h: 18.0, ..area };
                kit.title("Moniteur", title);
                let percent = controls.brightness.unwrap_or_default();
                kit.slider(area, f32::from(percent) / 100.0, Some(Symbol::Sun), true);
            }
            Part::Volume => {
                let title = Area { y: area.y - 21.0, h: 18.0, ..area };
                let output = mixer.output().map(|output| one_line(&output.name));
                kit.title("Son", title);
                if let Some(output) = output {
                    let rest = Area { x: title.x + 34.0, w: title.w - 34.0, ..title };
                    let font = (11.5, Weight::Normal);
                    kit.write(&output, font, rest, Align::Right, kit.ink(0.5));
                }
                let volume = mixer.master.unwrap_or(Volume { percent: 0, muted: true });
                let symbol = speaker(volume);
                let level = f32::from(volume.percent) / 100.0;
                kit.slider(area, level, Some(symbol), !volume.muted);
            }
            Part::Output => {
                kit.canvas.pebble(
                    area.square(26.0),
                    13.0,
                    kit.ink(if is_hovered { 0.2 } else { 0.12 }),
                );
                kit.canvas.symbol(Symbol::Sliders, area.square(14.0), kit.ink(0.9));
            }
            Part::Music => self.paint_music(kit, area),
            Part::PlayPause | Part::Next => {
                let Some(song) = &self.state.song else { return };
                let symbol = match part {
                    Part::Next => Symbol::Forward,
                    _ if song.playing => Symbol::Pause,
                    _ => Symbol::Play,
                };
                let is_enabled = part == Part::PlayPause || song.can_next;
                if is_hovered && is_enabled {
                    kit.hover(area.square(34.0), 17.0);
                }
                let ink = kit.ink(if is_enabled { 1.0 } else { 0.28 });
                kit.canvas.symbol(symbol, area.square(21.0), ink);
            }
            Part::Lock | Part::Capture | Part::Calculator | Part::Settings => {
                if is_hovered {
                    kit.hover(area, RADIUS);
                }
                let symbol = match part {
                    Part::Lock => Symbol::Lock,
                    Part::Capture => Symbol::Scissors,
                    Part::Calculator => Symbol::Calculator,
                    _ => Symbol::Gear,
                };
                kit.canvas.symbol(symbol, area.square(22.0), kit.ink(0.95));
            }
        }
    }

    /// A round button, with what it is and how it is.
    fn paint_line(
        &self,
        kit: &Kit,
        area: Area,
        symbol: Symbol,
        (title, detail): (&str, &str),
        is_on: bool,
    ) {
        let disc = Area::new(area.x + 10.0, area.y, DISC, area.h).square(DISC);
        kit.disc(disc, symbol, is_on);
        let x = disc.right() + 8.0;
        let text = Area { x, w: area.right() - 6.0 - x, ..area };
        let middle = area.y + area.h / 2.0;
        let title_area = Area { y: middle - 16.0, h: 17.0, ..text };
        kit.write(title, (12.5, Weight::Bold), title_area, Align::Left, kit.ink(1.0));
        let detail_area = Area { y: middle, h: 15.0, ..text };
        kit.write(detail, (11.0, Weight::Normal), detail_area, Align::Left, kit.ink(0.55));
    }

    fn paint_music(&self, kit: &Kit, tile: Area) {
        let canvas = kit.canvas;
        let side = tile.h - 20.0;
        let picture = Area::new(tile.x + 10.0, tile.y + 10.0, side, side);
        match &self.state.cover {
            Some(cover) => canvas.image(cover, picture, 8.0),
            None => {
                canvas.pebble(picture, 8.0, kit.ink(0.13));
                canvas.symbol(Symbol::Music, picture.square(22.0), kit.ink(0.5));
            }
        }
        let x = picture.right() + 11.0;
        let middle = tile.y + tile.h / 2.0;
        let text = Area::new(x, middle - 17.0, tile.right() - 88.0 - x, 18.0);
        let Some(song) = &self.state.song else {
            let whole = Area { y: tile.y, h: tile.h, w: tile.right() - 12.0 - x, ..text };
            let words = "Aucune lecture en cours";
            return kit.write(words, (13.0, Weight::Medium), whole, Align::Left, kit.ink(0.55));
        };
        let title = one_line(&song.title);
        kit.write(&title, (13.0, Weight::Bold), text, Align::Left, kit.ink(1.0));
        let artist = Area { y: middle + 1.0, h: 16.0, ..text };
        let name = one_line(&song.artist);
        kit.write(&name, (11.5, Weight::Normal), artist, Align::Left, kit.ink(0.6));
    }
}

/// How the computer is connected: its symbol, its name, how it is, and whether it works.
fn network(controls: &Controls) -> (Symbol, &'static str, &'static str, bool) {
    match (controls.wifi, controls.network) {
        (Some(false), _) => (Symbol::WifiOff, "Wi-Fi", "Désactivé", false),
        (Some(true), Some(Network::Wifi(_))) => (Symbol::Wifi, "Wi-Fi", "Connecté", true),
        (Some(true), _) => (Symbol::Wifi, "Wi-Fi", "Activé", true),
        (None, Some(Network::Wifi(_))) => (Symbol::Wifi, "Wi-Fi", "Connecté", true),
        (None, Some(Network::Cellular)) => (Symbol::Cellular, "Cellulaire", "Connecté", true),
        (None, Some(Network::Ethernet)) => (Symbol::Ethernet, "Ethernet", "Connecté", true),
        (None, _) => (Symbol::Ethernet, "Réseau", "Déconnecté", false),
    }
}

pub fn speaker(volume: Volume) -> Symbol {
    match volume {
        Volume { muted: true, .. } => Symbol::SpeakerMute,
        Volume { percent: 0, .. } => Symbol::SpeakerOff,
        Volume { percent: 1..=50, .. } => Symbol::SpeakerLow,
        _ => Symbol::SpeakerHigh,
    }
}

impl View for Center {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn refresh(&mut self, canvas: &Canvas, live: &Live) -> Result<()> {
        let now = Instant::now();
        if let Some(controls) = live.controls {
            self.expected.update(*controls);
        }
        if let Some(mixer) = live.mixer {
            self.eager.update(mixer);
        }
        let mixer = self.eager.mixer(now);
        self.state = State {
            controls: self.expected.state(now),
            // Only what is shown here.
            mixer: Mixer { apps: Vec::new(), ..mixer },
            is_dark: !live.around.is_light,
            is_awake: power::is_awake(),
            song: live.playing.map(|playing| Song {
                // It moves all the time.
                timeline: None,
                ..playing.song.clone()
            }),
            cover: live.playing.and_then(|playing| playing.cover.clone()),
        };
        let look = Some((self.state.clone(), self.hovered, self.held));
        if look == self.drawn {
            return Ok(());
        }
        let has_sound = self.state.mixer.master.is_some();
        self.layout = Layout::new(self.state.controls.brightness.is_some(), has_sound);
        let scale = self.spot.scale;
        let distance = (kit::DISTANCE * scale).round() as i32;
        self.rect = self.spot.work.popup(self.anchor, self.layout.size(scale), distance);
        let pane = kit::pane(&self.config.theme);
        if self.drawn.is_none() {
            let largest = Layout::new(true, true).size(scale);
            self.panel.expect(self.spot.work.popup(self.anchor, largest, distance), &pane, scale);
        }
        let painter = Painter {
            config: &self.config,
            layout: &self.layout,
            state: &self.state,
            hovered: self.hovered,
        };
        self.panel.paint_glass(canvas, self.rect, scale, &pane, |canvas| {
            painter.paint(canvas);
            Ok(())
        })?;
        self.drawn = look;
        Ok(())
    }

    /// Until the system has done what was asked.
    fn is_moving(&self) -> bool {
        true
    }

    fn handle(&mut self, input: Input) -> Reaction {
        let run = match input {
            Input::Hover(at) => {
                self.hovered = self.at(at);
                None
            }
            Input::Leave => {
                self.hovered = None;
                None
            }
            Input::Press(at) => {
                let is_line = |part: &Part| matches!(part, Part::Brightness | Part::Volume);
                self.held = self.at(at).filter(is_line);
                self.pull(at)
            }
            Input::Drag(at) => self.pull(at),
            Input::Click(at) => {
                if self.held.take().is_none() {
                    return self.at(at).map(|part| self.click(part)).unwrap_or_default();
                }
                None
            }
            Input::Wheel(delta, _) if delta != 0 => {
                let by = if delta > 0 { STEP } else { -STEP };
                self.eager.change_percent(&Target::Master, by, Instant::now())
            }
            Input::Key(vk, _) => match key(vk) {
                VK_ESCAPE => return Reaction::CLOSE,
                VK_UP | VK_RIGHT => {
                    self.eager.change_percent(&Target::Master, STEP, Instant::now())
                }
                VK_DOWN | VK_LEFT => {
                    self.eager.change_percent(&Target::Master, -STEP, Instant::now())
                }
                VK_M => self.eager.toggle_mute(&Target::Master, Instant::now()),
                VK_SPACE => Some(Command::PlayPause),
                _ => None,
            },
            _ => None,
        };
        Reaction { close: false, run }
    }

    fn describe(&self) -> Value {
        let State { controls, mixer, is_dark, is_awake, song, .. } = &self.state;
        let place = |(part, area): &(Part, Area)| {
            let rect = area.to_pixels(self.spot.scale as f32).offset(self.rect.x, self.rect.y);
            (part.name().to_owned(), json!({ "rect": rect }))
        };
        json!({
            "panel": "controls",
            "rect": self.rect,
            "parts": self.layout.parts.iter().map(place).collect::<Map<_, _>>(),
            "wifi": controls.wifi,
            "bluetooth": controls.bluetooth,
            "brightness": controls.brightness,
            "volume": mixer.master.map(|volume| volume.percent),
            "muted": mixer.master.map(|volume| volume.muted),
            "dark": is_dark,
            "awake": is_awake,
            "song": song.as_ref().map(|song| &song.title),
        })
    }
}
