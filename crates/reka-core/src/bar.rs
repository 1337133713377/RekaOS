//! The status bar: its options, what each module shows, and where modules go. Reading
//! the state of the system and drawing are up to the `reka` crate.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::action::{Action, Power};
use crate::config::{Color, Rgba};
use crate::controls::Change;
use crate::keys::KeyCombo;
use crate::launcher::Launch;
use crate::menus::MenuKind;
use crate::mixer::Target;
use crate::theme::Palette;
use crate::wm::{MonitorInfo, WindowId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    /// Opens the menu of the system.
    Logo,
    /// The application in front, and its menus.
    Menus,
    Search,
    Controls,
    Workspaces,
    Window,
    Music,
    Cpu,
    Memory,
    Disk,
    Network,
    Traffic,
    Volume,
    Battery,
    Clock,
    Power,
    /// Says what a command of the user does. This is its name in [`BarOptions::custom`].
    Custom(&'static str),
}

/// Before the name of a module of the user.
const CUSTOM: &str = "custom:";

impl Module {
    const KNOWN: [(&str, Self); 16] = [
        ("logo", Self::Logo),
        ("menus", Self::Menus),
        ("search", Self::Search),
        ("controls", Self::Controls),
        ("workspaces", Self::Workspaces),
        ("window", Self::Window),
        ("music", Self::Music),
        ("cpu", Self::Cpu),
        ("memory", Self::Memory),
        ("disk", Self::Disk),
        ("network", Self::Network),
        ("traffic", Self::Traffic),
        ("volume", Self::Volume),
        ("battery", Self::Battery),
        ("clock", Self::Clock),
        ("power", Self::Power),
    ];
}

impl fmt::Display for Module {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Custom(name) => write!(f, "{CUSTOM}{name}"),
            _ => {
                let known = Self::KNOWN.iter().find(|(_, module)| module == self);
                f.write_str(known.map_or("?", |(name, _)| name))
            }
        }
    }
}

impl FromStr for Module {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if let Some(name) = text.strip_prefix(CUSTOM) {
            return Ok(Self::Custom(lasting(name)));
        }
        let known = Self::KNOWN.iter().find(|(name, _)| *name == text);
        known.map(|(_, module)| *module).ok_or_else(|| {
            let names = Self::KNOWN.map(|(name, _)| name).join(", ");
            format!("unknown module `{text}`, expected {names} or {CUSTOM}<name>")
        })
    }
}

/// The same text for the rest of the program. There are only a few of them, and each one is
/// kept once.
fn lasting(name: &str) -> &'static str {
    static NAMES: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = names.iter().find(|known| **known == name) {
        return known;
    }
    let new = Box::leak(Box::<str>::from(name));
    names.push(new);
    new
}

impl Serialize for Module {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Module {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

/// A module that runs a command, and shows the first line that it writes.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Custom {
    /// As in a terminal.
    pub command: String,
    /// In seconds.
    #[serde(default = "minute")]
    pub interval: u32,
    /// Written before.
    #[serde(default)]
    pub label: String,
    /// The action of a click. Without it, the command is run again.
    pub click: Option<String>,
}

const fn minute() -> u32 {
    60
}

/// Longest time between two runs of a command.
const DAY: u32 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Edge {
    #[default]
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BarOptions {
    pub enabled: bool,
    pub position: Edge,
    /// In logical pixels, like every other length here.
    pub height: u16,
    pub font: String,
    pub font_size: f32,
    pub time_format: String,
    pub date_format: String,
    /// Whether workspaces show the icons of their windows.
    pub window_icons: bool,
    /// Whether music is drawn while it plays.
    pub visualizer: bool,
    /// Whether music comes with its buttons.
    pub music_buttons: bool,
    pub left: Vec<Module>,
    pub center: Vec<Module>,
    pub right: Vec<Module>,
    /// Drive whose free space is shown.
    pub disk: String,
    pub custom: BTreeMap<String, Custom>,
    /// Colors left out come from the theme.
    background: Option<Rgba>,
    module_background: Option<Rgba>,
    foreground: Option<Color>,
    muted: Option<Color>,
    accent: Option<Color>,
    warning: Option<Color>,
    #[serde(skip)]
    pub colors: BarColors,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarColors {
    pub background: Rgba,
    pub module_background: Rgba,
    pub foreground: Color,
    pub muted: Color,
    pub accent: Color,
    pub warning: Color,
}

impl Default for BarOptions {
    fn default() -> Self {
        let mut options = Self {
            enabled: true,
            position: Edge::Top,
            height: 28,
            font: "Inter".into(),
            font_size: 13.0,
            time_format: "HH:mm".into(),
            date_format: "ddd d MMM".into(),
            window_icons: true,
            visualizer: true,
            music_buttons: false,
            left: vec![Module::Logo, Module::Menus],
            center: Vec::new(),
            right: vec![
                Module::Music,
                Module::Volume,
                Module::Battery,
                Module::Network,
                Module::Search,
                Module::Controls,
                Module::Clock,
            ],
            disk: "C:".into(),
            custom: BTreeMap::new(),
            background: None,
            module_background: None,
            foreground: None,
            muted: None,
            accent: None,
            warning: None,
            colors: BarColors::default(),
        };
        options.apply(&Palette::default());
        options
    }
}

impl BarOptions {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !(20..=200).contains(&self.height) {
            return Err(format!("bar.height: {} is not between 20 and 200", self.height));
        }
        // Written so that NaN fails.
        let largest = f32::from(self.height) * 0.75;
        if !(6.0..=largest).contains(&self.font_size) {
            return Err(format!(
                "bar.font-size: {} is not between 6 and {largest} (three quarters of bar.height)",
                self.font_size
            ));
        }
        let modules: Vec<Module> = self.modules().collect();
        for (i, module) in modules.iter().enumerate() {
            if modules[..i].contains(module) {
                return Err(format!("bar: module {module} is listed twice"));
            }
            if let Module::Custom(name) = module {
                if !self.custom.contains_key(*name) {
                    return Err(format!("bar: {module} needs a section [bar.custom.{name}]"));
                }
            }
        }
        for (name, custom) in &self.custom {
            let fail = |what: &str| Err(format!("bar.custom.{name}.{what}"));
            if custom.command.trim().is_empty() {
                return fail("command: empty");
            }
            if !(1..=DAY).contains(&custom.interval) {
                return fail(&format!("interval: not between 1 and {DAY} seconds"));
            }
            if let Some(Err(e)) = custom.click.as_ref().map(|click| click.parse::<Action>()) {
                return fail(&format!("click: {e}"));
            }
        }
        let is_letter = |c: char| c.is_ascii_alphabetic();
        if !(self.disk.len() == 2 && self.disk.starts_with(is_letter) && self.disk.ends_with(':')) {
            return Err(format!("bar.disk: `{}` is not a drive, such as C:", self.disk));
        }
        Ok(())
    }

    /// Those of the files of the first two versions.
    pub(crate) fn forget_default_colors(&mut self, theme: &Palette) {
        self.background.take_if(|c| *c == theme.base.alpha(0));
        self.module_background.take_if(|c| *c == theme.surface.alpha(0xf2));
        self.foreground.take_if(|c| *c == theme.text);
        self.muted.take_if(|c| *c == theme.muted);
        self.accent.take_if(|c| *c == theme.accent);
        self.warning.take_if(|c| *c == theme.warning);
    }

    /// What the default files said before version 4 becomes what they say now.
    pub(crate) fn forget_old_look(&mut self) {
        use Module::{
            Battery, Clock, Cpu, Memory, Music, Network, Power, Volume, Window, Workspaces,
        };
        let new = Self::default();
        if self.height == 38 && self.font_size <= 16.0 {
            self.height = new.height;
        }
        if self.font == "Segoe UI" {
            self.font = new.font;
        }
        if self.left == [Workspaces, Window] {
            self.left = new.left;
        }
        // As it was, then as it is.
        let old = [Cpu, Memory, Network, Volume, Battery, Clock, Power];
        if self.right == old || self.right == old[..6] {
            self.right = new.right;
            if self.center == [Music] {
                self.center = new.center;
            } else {
                self.right.retain(|module| !self.center.contains(module));
            }
        }
        self.left.retain(|module| !self.center.contains(module) && !self.right.contains(module));
    }

    pub(crate) fn apply(&mut self, theme: &Palette) {
        self.colors = BarColors {
            background: self.background.unwrap_or(Rgba { color: theme.base, alpha: 0 }),
            module_background: self
                .module_background
                .unwrap_or(Rgba { color: theme.surface, alpha: 0 }),
            foreground: self.foreground.unwrap_or(theme.text),
            muted: self.muted.unwrap_or(theme.muted),
            accent: self.accent.unwrap_or(theme.accent),
            warning: self.warning.unwrap_or(theme.warning),
        };
    }

    /// The colors to use over this one, which is what the wallpaper looks like there: texts
    /// must be readable, unless their color was chosen.
    pub fn colors_over(&self, wallpaper: Option<Color>) -> BarColors {
        let BarColors { background, module_background, .. } = self.colors;
        let is_opaque = background.alpha.max(module_background.alpha) >= 128;
        let Some(behind) = wallpaper.filter(|_| !is_opaque) else { return self.colors };
        let (black, white) = (Color { r: 0, g: 0, b: 0 }, Color { r: 255, g: 255, b: 255 });
        // White looks better than black on most pictures.
        let ink = if crate::theme::contrast(white, behind) >= 1.9 { white } else { black };
        let mix = |a: u8, b: u8| ((u16::from(a) * 7 + u16::from(b) * 3) / 10) as u8;
        let soft =
            Color { r: mix(ink.r, behind.r), g: mix(ink.g, behind.g), b: mix(ink.b, behind.b) };
        BarColors {
            foreground: self.foreground.unwrap_or(ink),
            muted: self.muted.unwrap_or(soft),
            accent: self.accent.unwrap_or(ink),
            warning: self.warning.unwrap_or(crate::theme::legible(
                self.colors.warning,
                behind,
                3.0,
            )),
            ..self.colors
        }
    }

    pub fn modules(&self) -> impl Iterator<Item = Module> + '_ {
        [&self.left, &self.center, &self.right].into_iter().flatten().copied()
    }

    /// Height in physical pixels.
    pub fn thickness(&self, scale: f64) -> i32 {
        (f64::from(self.height) * scale).round() as i32
    }

    /// Takes the space of the bar out of the work area. Does nothing if the system
    /// already did.
    pub fn reserve(&self, monitor: &mut MonitorInfo) {
        let thickness = self.thickness(monitor.scale);
        let (bounds, work) = (monitor.bounds, &mut monitor.work);
        let (mut top, mut bottom) = (work.y, work.bottom());
        match self.position {
            Edge::Top => top = top.max(bounds.y + thickness),
            Edge::Bottom => bottom = bottom.min(bounds.bottom() - thickness),
        }
        // On an absurdly small screen, overlapping the bar beats having no room.
        if bottom - top >= thickness {
            (work.y, work.h) = (top, bottom - top);
        }
    }
}

// ----- State -----

/// What the window manager says about one monitor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    /// The keyboard is on this monitor.
    pub focused: bool,
    /// In increasing order, with the one displayed, and without the scratchpad.
    pub workspaces: Vec<Space>,
    pub active: u8,
    /// If there is something in it.
    pub scratchpad: Option<Scratchpad>,
    /// Title of the focused window of the workspace, or of the scratchpad.
    pub title: String,
    /// What the application of that window is called.
    pub app: String,
    /// The key bindings are.
    pub suspended: bool,
    /// The computer does not go to sleep on its own.
    pub awake: bool,
}

/// A workspace.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Space {
    pub number: u8,
    /// The same as its number, without another name.
    pub name: String,
    /// Those that are displayed as icons.
    pub windows: Vec<App>,
}

/// What appears over the workspaces on demand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scratchpad {
    pub open: bool,
    pub windows: Vec<App>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub window: WindowId,
    /// What has the icon, for the shell of the system.
    pub program: Arc<str>,
    pub focused: bool,
    pub minimized: bool,
}

/// What the system says. Unavailable things are `None`, and not shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub cpu: Option<u8>,
    pub memory: Option<u8>,
    pub network: Option<Network>,
    pub traffic: Option<Traffic>,
    pub disk: Option<Disk>,
    pub volume: Option<Volume>,
    pub battery: Option<Battery>,
    pub clock: String,
    /// Whether there is something in the recycle bin.
    pub trash: Option<bool>,
    /// Whether what is playing can be heard, to draw it.
    pub is_heard: bool,
    /// What the commands of the user say, by name.
    pub custom: BTreeMap<&'static str, String>,
}

/// What goes through the network, in bytes per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Traffic {
    pub down: u64,
    pub up: u64,
}

/// In bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disk {
    pub free: u64,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Offline,
    Ethernet,
    Cellular,
    /// Signal strength, from 0 to 5.
    Wifi(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub percent: u8,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub plugged: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_seek: bool,
    pub timeline: Option<Timeline>,
    /// Identifies the picture, if there is one.
    pub cover: Option<u64>,
}

/// How far a song was when its player last said it. Durations and dates are in ticks of
/// the system clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeline {
    pub position: i64,
    pub length: i64,
    /// When that was.
    pub at: i64,
    /// Twice as fast is 2.
    pub rate: f64,
}

pub const TICKS_PER_SECOND: i64 = 10_000_000;

impl Song {
    /// How far the song is by now.
    pub fn position(&self, now: i64) -> Option<i64> {
        let Timeline { position, length, at, rate } =
            self.timeline.filter(|timeline| timeline.length > 0)?;
        let elapsed = (now.saturating_sub(at) as f64 * rate) as i64;
        // Some players do not say when, and others stop saying anything.
        let is_plausible = (0..=length).contains(&elapsed);
        let since = if self.playing && is_plausible { elapsed } else { 0 };
        Some(position.saturating_add(since).clamp(0, length))
    }

    /// The same, from 0 to 1.
    pub fn progress(&self, now: i64) -> Option<f32> {
        let length = self.timeline?.length;
        Some((self.position(now)? as f64 / length as f64) as f32)
    }
}

/// A duration in ticks, like `1:05` or `1:02:03`.
pub fn duration(ticks: i64) -> String {
    let seconds = ticks.max(0) / TICKS_PER_SECOND;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

// ----- Content -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Icon {
    /// The picture of the song, with its identifier.
    Cover(u64),
    /// The one of a program, as the shell of the system calls it.
    Program(Arc<str>),
    /// Music without a picture, or whose picture is not there yet.
    Song,
    /// How loud music is at each pitch. This changes all the time, and is drawn apart.
    Levels,
    Previous,
    Play,
    Pause,
    Next,
    /// The scratchpad.
    Layers,
    /// From 0 (silent) to 3.
    Volume(u8),
    Mute,
    /// From 0 to 3.
    Wifi(u8),
    Ethernet,
    Cellular,
    Offline,
    Down,
    Up,
    Disk,
    Logo,
    Search,
    Controls,
    /// From 0 to 10.
    Battery(u8),
    Charging(u8),
    Awake,
    Power,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Highlight {
    #[default]
    None,
    /// The displayed workspace of a monitor without the focus.
    Soft,
    Strong,
}

/// What a click or a turn of the wheel does.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Run(Action),
    PlayPause,
    PreviousSong,
    NextSong,
    /// To a position in the song, in ticks.
    Seek(i64),
    ToggleMute,
    /// In percentage points.
    ChangeVolume(i8),
    SetVolume(Target, Volume),
    /// Sound goes elsewhere.
    SetOutput(Arc<str>),
    /// Whether to start Reka with the session.
    SetAutostart(bool),
    /// Opens a menu next to what was clicked.
    ShowMenu(MenuKind),
    /// Goes from a menu of the bar to the one on its right, or on its left.
    NextMenu(bool),
    /// Presses keys in the window that has the focus.
    Type(KeyCombo),
    /// Asks before ending the session.
    Confirm(Power),
    /// Says what a program is.
    About(Arc<str>),
    /// Something about all the windows of a program.
    Program(Arc<str>, Errand),
    CloseWindow(WindowId),
    /// To a workspace, without following it.
    SendWindow(WindowId, u8),
    Launch(Launch),
    /// Puts a text in the clipboard.
    Copy(String),
    /// Runs the command of a module again.
    Refresh(&'static str),
    /// Of the control center.
    Change(Change),
    /// Asks before emptying the recycle bin, then does it.
    ConfirmEmptyTrash,
    EmptyTrash,
}

/// What to do with a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errand {
    /// Shows one of its windows, or opens it.
    Activate,
    /// Opens it once more.
    Open,
    Hide,
    /// Closes all of its windows.
    Quit,
    /// Keeps it in the Dock, or not.
    Pin(bool),
    /// Shows its file.
    Reveal,
}

/// The smallest part of the bar that can be clicked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub icon: Option<(Icon, Tone)>,
    pub text: Vec<(String, Tone)>,
    /// Written before the icon, in bold letters, or both.
    pub text_first: bool,
    pub is_strong: bool,
    pub highlight: Highlight,
    pub click: Option<Command>,
    pub middle_click: Option<Command>,
}

/// What a module shows, in its own box.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub module: Module,
    pub cells: Vec<Cell>,
    /// The text of the last cell may be cut when room is scarce.
    pub elastic: bool,
    /// How far something is, in thousandths.
    pub progress: Option<u16>,
    pub right_click: Option<Command>,
    pub wheel_up: Option<Command>,
    pub wheel_down: Option<Command>,
}

impl Cell {
    fn text(text: impl Into<String>, tone: Tone) -> Self {
        Self { text: vec![(text.into(), tone)], ..Self::default() }
    }

    fn icon(icon: Icon, tone: Tone) -> Self {
        Self { icon: Some((icon, tone)), ..Self::default() }
    }

    fn on_click(self, command: Command) -> Self {
        Self { click: Some(command), ..self }
    }
}

/// Windows of one workspace that have an icon. When there are more, the others are counted.
const MOST_ICONS: usize = 5;
const VOLUME_STEP: i8 = 5;
const LOW_BATTERY: u8 = 15;
/// Characters of a module of the user.
const LONGEST_CUSTOM: usize = 60;

/// Three digits at most, always as wide: this changes all the time.
fn amount(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["ko", "Mo", "Go", "To"];
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let number = if unit > 0 && value < 9.95 {
        format!("{value:.1}").replace('.', ",")
    } else {
        // As wide as a digit.
        format!("{value:\u{2007}>3.0}")
    };
    format!("{number} {}", UNITS[unit])
}

/// What a module shows, or `None` when it has nothing to say. `now` is the time of the
/// system clock.
pub fn content(
    module: Module,
    options: &BarOptions,
    screen: &Screen,
    status: &Status,
    song: Option<&Song>,
    now: i64,
) -> Option<Group> {
    let open = |target: &str| Command::Run(Action::Spawn(target.into()));
    let mut group = Group {
        module,
        cells: Vec::new(),
        elastic: false,
        progress: None,
        right_click: None,
        wheel_up: None,
        wheel_down: None,
    };
    let usage = |label: &str, percent: u8| Cell {
        text: vec![
            (format!("{label} "), Tone::Muted),
            (format!("{percent}%"), if percent >= 90 { Tone::Warning } else { Tone::Normal }),
        ],
        click: Some(open("taskmgr.exe")),
        ..Cell::default()
    };

    match module {
        Module::Logo => {
            let menu = Command::ShowMenu(MenuKind::System);
            group.cells.push(Cell::icon(Icon::Logo, Tone::Normal).on_click(menu));
            group.right_click = Some(Command::ShowMenu(MenuKind::Reka));
            if screen.suspended {
                let cell = Cell::icon(Icon::Pause, Tone::Warning);
                let text = vec![("Raccourcis suspendus".into(), Tone::Warning)];
                let click = Some(Command::Run(Action::ToggleBinds));
                group.cells.push(Cell { text, click, ..cell });
            }
        }
        Module::Menus => {
            let app = one_line(&screen.app);
            if !app.is_empty() {
                let cell = Cell::text(app, Tone::Normal);
                let cell = cell.on_click(Command::ShowMenu(MenuKind::App));
                group.cells.push(Cell { is_strong: true, ..cell });
            }
            group.cells.extend(MenuKind::TITLES.map(|(kind, title)| {
                Cell::text(title, Tone::Normal).on_click(Command::ShowMenu(kind))
            }));
            group.right_click = Some(Command::ShowMenu(MenuKind::Reka));
        }
        Module::Search => {
            let cell = Cell::icon(Icon::Search, Tone::Normal);
            group.cells.push(cell.on_click(Command::Run(Action::ShowLauncher)));
        }
        Module::Controls => {
            if screen.awake {
                let cell = Cell::icon(Icon::Awake, Tone::Normal);
                group.cells.push(cell.on_click(Command::Run(Action::ToggleAwake)));
            }
            let cell = Cell::icon(Icon::Controls, Tone::Normal);
            group.cells.push(cell.on_click(Command::Run(Action::ShowControls)));
        }
        Module::Workspaces => {
            if screen.suspended {
                let cell = Cell::icon(Icon::Pause, Tone::Warning);
                let text = vec![("Raccourcis suspendus".into(), Tone::Warning)];
                let click = Some(Command::Run(Action::ToggleBinds));
                group.cells.push(Cell { text, click, ..cell });
            }
            let go = |n: u8| Command::Run(Action::FocusWorkspace(n));
            let is_covered = screen.scratchpad.as_ref().is_some_and(|scratchpad| scratchpad.open);
            let has_focus = screen.focused && !is_covered;
            for space in &screen.workspaces {
                let n = space.number;
                let active = n == screen.active;
                let tone = if active { Tone::Normal } else { Tone::Muted };
                let highlight = match (active, has_focus) {
                    (false, _) => Highlight::None,
                    (true, false) => Highlight::Soft,
                    (true, true) => Highlight::Strong,
                };
                let cell = Cell::text(one_line(&space.name), tone).on_click(go(n));
                group.cells.push(Cell { highlight, ..cell });
                group.cells.extend(icons(&space.windows, active));
            }
            if let Some(Scratchpad { open, windows }) = &screen.scratchpad {
                let cell = Cell::icon(Icon::Layers, if *open { Tone::Normal } else { Tone::Muted });
                let highlight = if *open { Highlight::Strong } else { Highlight::None };
                let cell = cell.on_click(Command::Run(Action::ToggleScratchpad));
                group.cells.push(Cell { highlight, ..cell });
                group.cells.extend(icons(windows, *open));
            }
            let numbers = || screen.workspaces.iter().map(|space| space.number);
            group.wheel_up = numbers().filter(|n| *n < screen.active).max().map(go);
            group.wheel_down = numbers().filter(|n| *n > screen.active).min().map(go);
            group.right_click = Some(Command::ShowMenu(MenuKind::Reka));
        }
        Module::Window => {
            let title = one_line(&screen.title);
            if !title.is_empty() {
                group.cells.push(Cell::text(title, Tone::Normal));
            }
            group.elastic = true;
            group.right_click = Some(Command::ShowMenu(MenuKind::Reka));
        }
        Module::Music => {
            let song = song?;
            let (title, artist) = (one_line(&song.title), one_line(&song.artist));
            let mut text = Vec::new();
            if !title.is_empty() {
                text.push((title, if song.playing { Tone::Normal } else { Tone::Muted }));
            }
            if !artist.is_empty() {
                let separator = if text.is_empty() { "" } else { "  " };
                text.push((format!("{separator}{artist}"), Tone::Muted));
            }
            if text.is_empty() {
                return None;
            }
            let button = |icon, command, enabled| {
                let cell = Cell::icon(icon, if enabled { Tone::Normal } else { Tone::Muted });
                Cell { click: enabled.then_some(command), ..cell }
            };
            let toggle = if song.playing { Icon::Pause } else { Icon::Play };
            if options.music_buttons {
                group.cells = vec![
                    button(Icon::Previous, Command::PreviousSong, song.can_previous),
                    button(toggle, Command::PlayPause, true),
                    button(Icon::Next, Command::NextSong, song.can_next),
                ];
            }
            let show_player = Command::Run(Action::ShowPlayer);
            // Also during a pause, for the rest to stay in place.
            if options.visualizer && status.is_heard {
                let levels = Cell::icon(Icon::Levels, Tone::Normal);
                group.cells.push(levels.on_click(show_player.clone()));
            }
            group.cells.push(Cell {
                icon: Some((song.cover.map_or(Icon::Song, Icon::Cover), Tone::Normal)),
                text,
                click: Some(show_player),
                middle_click: Some(Command::PlayPause),
                ..Cell::default()
            });
            group.elastic = true;
            if options.music_buttons {
                // In steps, not to draw the bar all the time.
                const STEP: f32 = 5.0;
                let steps = song.progress(now).map(|p| (p * 1000.0 / STEP).round());
                group.progress = steps.map(|steps| (steps * STEP) as u16);
            } else {
                group.right_click = Some(Command::PlayPause);
                group.wheel_up = song.can_previous.then_some(Command::PreviousSong);
                group.wheel_down = song.can_next.then_some(Command::NextSong);
            }
        }
        Module::Cpu => group.cells.push(usage("CPU", status.cpu?)),
        Module::Memory => group.cells.push(usage("RAM", status.memory?)),
        Module::Network => {
            let cell = match status.network? {
                Network::Offline => Cell {
                    text: vec![("Hors ligne".into(), Tone::Muted)],
                    ..Cell::icon(Icon::Offline, Tone::Muted)
                },
                Network::Ethernet => Cell::icon(Icon::Ethernet, Tone::Normal),
                Network::Cellular => Cell::icon(Icon::Cellular, Tone::Normal),
                Network::Wifi(bars) => {
                    Cell::icon(Icon::Wifi(bars.saturating_sub(1).min(3)), Tone::Normal)
                }
            };
            group.cells.push(cell.on_click(open("ms-settings:network")));
        }
        Module::Traffic => {
            let Traffic { down, up } = status.traffic?;
            for (icon, bytes) in [(Icon::Down, down), (Icon::Up, up)] {
                let cell = Cell {
                    text: vec![(format!("{}/s", amount(bytes)), Tone::Normal)],
                    ..Cell::icon(icon, Tone::Muted)
                };
                group.cells.push(cell.on_click(open("ms-settings:network")));
            }
        }
        Module::Disk => {
            let Disk { free, total } = status.disk?;
            let is_full = free < total / 10;
            let tone = if is_full { Tone::Warning } else { Tone::Normal };
            let cell = Cell {
                text: vec![(amount(free).trim_start_matches('\u{2007}').to_owned(), tone)],
                ..Cell::icon(Icon::Disk, tone)
            };
            group.cells.push(cell.on_click(open("ms-settings:storagesense")));
        }
        Module::Volume => {
            let volume = status.volume?;
            let (icon, tone) = match (volume.muted, volume.percent) {
                (true, _) => (Icon::Mute, Tone::Muted),
                (false, percent) => (Icon::Volume(percent.min(100).div_ceil(34)), Tone::Normal),
            };
            // As on a Mac, how loud it is can be seen from the waves.
            let cell = Cell::icon(icon, tone).on_click(Command::Run(Action::ShowMixer));
            group.cells.push(Cell { middle_click: Some(Command::ToggleMute), ..cell });
            group.right_click = Some(Command::ToggleMute);
            group.wheel_up = Some(Command::ChangeVolume(VOLUME_STEP));
            group.wheel_down = Some(Command::ChangeVolume(-VOLUME_STEP));
        }
        Module::Battery => {
            let battery = status.battery?;
            let level = ((u16::from(battery.percent.min(100)) + 5) / 10) as u8;
            let low = battery.percent <= LOW_BATTERY && !battery.plugged;
            let tone = if low { Tone::Warning } else { Tone::Normal };
            let icon = if battery.plugged { Icon::Charging(level) } else { Icon::Battery(level) };
            group.cells.push(Cell {
                icon: Some((icon, tone)),
                text: vec![(format!("{}\u{a0}%", battery.percent), tone)],
                text_first: true,
                click: Some(open("ms-settings:powersleep")),
                ..Cell::default()
            });
        }
        Module::Clock => {
            if !status.clock.is_empty() {
                let cell = Cell::text(status.clock.as_str(), Tone::Normal);
                group.cells.push(cell.on_click(Command::Run(Action::ShowCalendar)));
            }
        }
        Module::Power => {
            if screen.awake {
                let cell = Cell::icon(Icon::Awake, Tone::Normal);
                group.cells.push(cell.on_click(Command::Run(Action::ToggleAwake)));
            }
            let cell = Cell::icon(Icon::Power, Tone::Normal);
            group.cells.push(cell.on_click(Command::Run(Action::ShowPowerMenu)));
        }
        Module::Custom(name) => {
            let custom = options.custom.get(name)?;
            let mut text = one_line(status.custom.get(name)?);
            if text.is_empty() {
                return None;
            }
            if let Some((end, _)) = text.char_indices().nth(LONGEST_CUSTOM) {
                text.truncate(end);
                text.push('…');
            }
            let action = custom.click.as_ref().and_then(|click| click.parse().ok());
            let mut cell = Cell::text(text, Tone::Normal);
            if !custom.label.is_empty() {
                cell.text.insert(0, (format!("{} ", custom.label), Tone::Muted));
            }
            group.cells.push(cell.on_click(action.map_or(Command::Refresh(name), Command::Run)));
            group.right_click = Some(Command::Refresh(name));
        }
    }
    (!group.cells.is_empty()).then_some(group)
}

/// The windows of a workspace.
fn icons(windows: &[App], active: bool) -> Vec<Cell> {
    let mut shown: Vec<&App> = windows.iter().collect();
    if windows.len() > MOST_ICONS {
        // The one that has the focus is always there.
        let focused = windows.iter().position(|app| app.focused);
        let end = focused.map_or(0, |n| n + 1).max(MOST_ICONS - 1);
        shown = shown[end + 1 - MOST_ICONS..end].to_vec();
    }
    let left = windows.len() - shown.len();
    let icon = |app: &App| Cell {
        icon: Some((
            Icon::Program(app.program.clone()),
            if app.minimized { Tone::Muted } else { Tone::Normal },
        )),
        highlight: if app.focused && active { Highlight::Soft } else { Highlight::None },
        click: Some(Command::Run(Action::FocusWindow(app.window))),
        middle_click: Some(Command::CloseWindow(app.window)),
        ..Cell::default()
    };
    let more = Cell::text(format!("+{left}"), Tone::Muted);
    let more = more.on_click(Command::Run(Action::ShowOverview));
    shown.into_iter().map(icon).chain((left > 0).then_some(more)).collect()
}

/// Titles come from applications and web pages: anything can be in there.
pub fn one_line(text: &str) -> String {
    const LONGEST: usize = 200;
    // These reorder the text around them, including the rest of the bar's.
    let harmful = |c: char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let clean: String = text
        .chars()
        .filter(|c| !harmful(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = clean.split_whitespace().collect();
    words.join(" ").chars().take(LONGEST).collect()
}

// ----- Layout -----

/// Width that a group would like, and the one it can live with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wish {
    pub ideal: f32,
    pub least: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub x: f32,
    pub w: f32,
}

/// Places the groups of the three sections on a bar of the given width. When room is
/// scarce, elastic groups shrink first, then whole groups disappear (`None`).
pub fn arrange(width: f32, gap: f32, sections: [&[Wish]; 3]) -> [Vec<Option<Span>>; 3] {
    let mut kept = sections.map(|wishes| wishes.iter().copied().map(Some).collect::<Vec<_>>());
    let total = |kept: &[Vec<Option<Wish>>; 3], size: fn(Wish) -> f32| {
        let all: Vec<f32> = kept.iter().flatten().flatten().map(|w| size(*w)).collect();
        all.iter().sum::<f32>() + gap * all.len().saturating_sub(1) as f32
    };
    // What matters most is at the ends: workspaces on the left, the clock on the right.
    while total(&kept, |w| w.least) > width {
        let [left, center, right] = &mut kept;
        let from_end = |list: &mut Vec<Option<Wish>>| {
            list.iter_mut().rev().find(|w| w.is_some()).map(Option::take).is_some()
        };
        let only_one = |list: &[Option<Wish>]| list.iter().flatten().count() <= 1;
        let dropped = from_end(center)
            || (!only_one(left) && from_end(left))
            || (right.iter_mut().find(|w| w.is_some()).map(Option::take).is_some())
            || from_end(left);
        if !dropped {
            break;
        }
    }

    let least = total(&kept, |w| w.least);
    let extra = total(&kept, |w| w.ideal) - least;
    let share = if extra > 0.0 { ((width - least) / extra).clamp(0.0, 1.0) } else { 1.0 };
    let size = |w: Wish| w.least + (w.ideal - w.least) * share;
    let place = |wishes: &[Option<Wish>], start: f32| {
        let mut x = start;
        let spans = wishes.iter().map(|wish| {
            wish.map(|wish| {
                let span = Span { x, w: size(wish) };
                x += span.w + gap;
                span
            })
        });
        spans.collect::<Vec<_>>()
    };
    let length = |wishes: &[Option<Wish>]| {
        let sizes: Vec<f32> = wishes.iter().flatten().map(|w| size(*w)).collect();
        sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32
    };

    let [left, center, right] = kept;
    let (left_length, center_length, right_length) =
        (length(&left), length(&center), length(&right));
    let after_left = if left_length > 0.0 { left_length + gap } else { 0.0 };
    let before_right = if right_length > 0.0 { width - right_length - gap } else { width };
    // In the middle of the screen, unless a side needs the room.
    let middle = ((width - center_length) / 2.0).min(before_right - center_length).max(after_left);
    [place(&left, 0.0), place(&center, middle), place(&right, width - right_length)]
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::geometry::Rect;

    fn screen() -> Screen {
        Screen {
            focused: true,
            workspaces: [(1, "1"), (2, "web"), (5, "5")]
                .map(|(number, name)| Space { number, name: name.into(), windows: Vec::new() })
                .to_vec(),
            active: 2,
            title: "Bloc-notes".into(),
            ..Screen::default()
        }
    }

    fn content(
        module: Module,
        screen: &Screen,
        status: &Status,
        song: Option<&Song>,
        now: i64,
    ) -> Option<Group> {
        super::content(module, &BarOptions::default(), screen, status, song, now)
    }

    fn show(module: Module, status: &Status, song: Option<&Song>) -> Option<Group> {
        content(module, &screen(), status, song, 0)
    }

    fn text(group: &Group) -> String {
        group.cells.iter().flat_map(|c| &c.text).map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn unavailable_things_are_not_shown() {
        let status = Status::default();
        for module in [
            Module::Music,
            Module::Cpu,
            Module::Memory,
            Module::Disk,
            Module::Network,
            Module::Traffic,
            Module::Volume,
            Module::Battery,
            Module::Clock,
            Module::Custom("nothing"),
        ] {
            assert_eq!(show(module, &status, None), None, "{module:?}");
        }
        assert_eq!(content(Module::Window, &Screen::default(), &status, None, 0), None);
        assert_eq!(show(Module::Music, &status, Some(&Song::default())), None);
    }

    #[test]
    fn workspaces() {
        let go = |n| Some(Command::Run(Action::FocusWorkspace(n)));
        let group = show(Module::Workspaces, &Status::default(), None).unwrap();
        assert_eq!(
            group.cells.iter().map(|c| c.click.clone()).collect::<Vec<_>>(),
            [go(1), go(2), go(5)]
        );
        let texts: Vec<_> = group.cells.iter().map(|c| c.text[0].0.as_str()).collect();
        assert_eq!(texts, ["1", "web", "5"]);
        let highlights: Vec<_> = group.cells.iter().map(|c| c.highlight).collect();
        assert_eq!(highlights, [Highlight::None, Highlight::Strong, Highlight::None]);
        assert_eq!((group.wheel_up, group.wheel_down), (go(1), go(5)));

        // The wheel stops at the ends.
        let last = Screen { active: 5, focused: false, ..screen() };
        let group = content(Module::Workspaces, &last, &Status::default(), None, 0).unwrap();
        assert_eq!((group.wheel_up, group.wheel_down), (go(2), None));
        assert_eq!(group.cells[2].highlight, Highlight::Soft);

        // The scratchpad is over them, and has the focus.
        let app =
            App { window: WindowId(7), program: "a.exe".into(), focused: true, minimized: false };
        let highlights = |open, screen: Screen| {
            let scratchpad = Some(Scratchpad { open, windows: vec![app.clone()] });
            let screen = Screen { scratchpad, ..screen };
            let group = content(Module::Workspaces, &screen, &Status::default(), None, 0).unwrap();
            assert_eq!(group.cells[3].click, Some(Command::Run(Action::ToggleScratchpad)));
            assert_eq!((group.wheel_up, group.wheel_down), (go(1), go(5)));
            group.cells.iter().skip(1).map(|c| c.highlight).collect::<Vec<_>>()
        };
        let (none, soft, strong) = (Highlight::None, Highlight::Soft, Highlight::Strong);
        assert_eq!(highlights(false, screen()), [strong, none, none, none]);
        assert_eq!(highlights(true, screen()), [soft, none, strong, soft]);

        // Bindings that do nothing would be puzzling otherwise.
        let suspended = Screen { suspended: true, ..screen() };
        let group = content(Module::Workspaces, &suspended, &Status::default(), None, 0).unwrap();
        assert_eq!(group.cells.len(), 4);
        assert_eq!(group.cells[0].click, Some(Command::Run(Action::ToggleBinds)));
    }

    #[test]
    fn windows_are_icons() {
        let app = |n: i64| App {
            window: WindowId(n),
            program: format!("{n}.exe").into(),
            focused: n == 7,
            minimized: n == 9,
        };
        let shown = |numbers: std::ops::Range<i64>, active| {
            let cells = icons(&numbers.map(app).collect::<Vec<_>>(), active);
            let name = |cell: &Cell| match &cell.icon {
                Some((Icon::Program(program), _)) => program.trim_end_matches(".exe").to_owned(),
                _ => cell.text[0].0.clone(),
            };
            (cells.iter().map(name).collect::<Vec<_>>().join(" "), cells)
        };
        assert_eq!(shown(1..6, true).0, "1 2 3 4 5");
        assert_eq!(shown(1..7, true).0, "1 2 3 4 +2");
        // The one that has the focus is always there.
        assert_eq!(shown(1..10, true).0, "4 5 6 7 +5");
        assert_eq!(shown(1..1, true).0, "");
        let (_, cells) = shown(7..10, true);
        assert_eq!(cells[0].highlight, Highlight::Soft);
        assert_eq!(cells[0].click, Some(Command::Run(Action::FocusWindow(WindowId(7)))));
        assert_eq!(cells[0].middle_click, Some(Command::CloseWindow(WindowId(7))));
        assert_eq!(cells[2].icon.as_ref().unwrap().1, Tone::Muted);
        assert_eq!(shown(7..10, false).1[0].highlight, Highlight::None);
    }

    #[test]
    fn the_power_button_says_when_the_computer_stays_awake() {
        let cells = |awake| {
            let screen = Screen { awake, ..screen() };
            content(Module::Power, &screen, &Status::default(), None, 0).unwrap().cells
        };
        assert_eq!(cells(false).len(), 1);
        assert_eq!(cells(true)[0].click, Some(Command::Run(Action::ToggleAwake)));
        assert_eq!(cells(true)[1..], cells(false));
    }

    #[test]
    fn music() {
        let song = Song {
            title: "  Around\nthe World ".into(),
            artist: "Daft Punk".into(),
            playing: true,
            can_next: true,
            cover: Some(7),
            ..Song::default()
        };
        let clicks =
            |group: &Group| group.cells.iter().map(|c| c.click.clone()).collect::<Vec<_>>();
        let open = Some(Command::Run(Action::ShowPlayer));
        let buttons = BarOptions { music_buttons: true, ..BarOptions::default() };
        let show = |options: &BarOptions, song: &Song| {
            let status = Status::default();
            super::content(Module::Music, options, &screen(), &status, Some(song), 0).unwrap()
        };
        let group = show(&buttons, &song);
        assert_eq!(text(&group), "Around the World  Daft Punk");
        let expected = [None, Some(Command::PlayPause), Some(Command::NextSong), open.clone()];
        assert_eq!(clicks(&group), expected);
        assert_eq!(group.cells[1].icon, Some((Icon::Pause, Tone::Normal)));
        assert_eq!(group.cells[3].icon, Some((Icon::Cover(7), Tone::Normal)));
        assert_eq!(group.progress, None);
        // Without them, the wheel and the other buttons of the mouse do the same.
        let group = show(&BarOptions::default(), &song);
        assert_eq!(clicks(&group), [open]);
        assert_eq!(group.right_click, Some(Command::PlayPause));
        assert_eq!((group.wheel_up, group.wheel_down), (None, Some(Command::NextSong)));

        let paused = Song { playing: false, artist: String::new(), cover: None, ..song };
        let group = show(&buttons, &paused);
        assert_eq!(text(&group), "Around the World");
        assert_eq!(group.cells[1].icon, Some((Icon::Play, Tone::Normal)));
        assert_eq!(group.cells[3].icon, Some((Icon::Song, Tone::Normal)));
    }

    #[test]
    fn menus() {
        let screen = Screen { app: "Finder".into(), suspended: true, ..screen() };
        let show = |module| content(module, &screen, &Status::default(), None, 0).unwrap();
        let group = show(Module::Menus);
        let titles: Vec<_> = group.cells.iter().map(|c| c.text[0].0.as_str()).collect();
        assert_eq!(titles, ["Finder", "Fichier", "Édition", "Présentation", "Fenêtre", "Aide"]);
        assert!(group.cells[0].is_strong && !group.cells[1].is_strong);
        assert_eq!(group.cells[2].click, Some(Command::ShowMenu(MenuKind::Edit)));
        // Bindings that do nothing would be puzzling otherwise.
        assert_eq!(show(Module::Logo).cells[1].click, Some(Command::Run(Action::ToggleBinds)));
        assert_eq!(show(Module::Search).cells.len(), 1);
        let awake = Screen { awake: true, ..screen.clone() };
        let group = content(Module::Controls, &awake, &Status::default(), None, 0).unwrap();
        assert_eq!(group.cells[0].click, Some(Command::Run(Action::ToggleAwake)));
        assert_eq!(group.cells[1..], show(Module::Controls).cells);
    }

    #[test]
    fn texts_are_readable_over_the_wallpaper() {
        let options = BarOptions::default();
        let color = |v: u8| Color { r: v, g: v, b: v };
        let ink = |behind| options.colors_over(Some(color(behind))).foreground;
        assert_eq!([ink(0), ink(110), ink(200), ink(255)], [255, 255, 0, 0].map(color));
        assert_eq!(options.colors_over(None), options.colors);
        // Not when the bar hides it, nor when the color was chosen.
        let with = |text: &str| crate::Config::parse(&format!("[bar]\n{text}")).unwrap().bar;
        let solid = with("background = '#101010'");
        assert_eq!(solid.colors_over(Some(color(255))), solid.colors);
        let red = with("foreground = '#ff0000'").colors_over(Some(color(255))).foreground;
        assert_eq!(red, Color { r: 255, g: 0, b: 0 });
    }

    #[test]
    fn songs_move_on() {
        let seconds = |n: i64| n * TICKS_PER_SECOND;
        let timeline =
            Timeline { position: seconds(30), length: seconds(200), at: seconds(1000), rate: 1.0 };
        let song = Song {
            title: "Voyager".into(),
            playing: true,
            timeline: Some(timeline),
            ..Song::default()
        };
        assert_eq!(song.position(seconds(1000)), Some(seconds(30)));
        assert_eq!(song.position(seconds(1070)), Some(seconds(100)));
        assert_eq!(song.progress(seconds(1070)), Some(0.5));
        // Until the end.
        assert_eq!(song.position(seconds(1190)), Some(seconds(200)));
        // A clock that makes no sense is ignored.
        assert_eq!(song.position(seconds(5000)), Some(seconds(30)));
        assert_eq!(song.position(seconds(10)), Some(seconds(30)));
        let with = |timeline| Song { timeline: Some(timeline), ..song.clone() };
        let fast = with(Timeline { rate: 2.0, ..timeline });
        assert_eq!(fast.position(seconds(1010)), Some(seconds(50)));
        assert_eq!(with(Timeline { length: 0, ..timeline }).position(seconds(1000)), None);
        assert_eq!(with(Timeline { rate: f64::NAN, ..timeline }).position(0), Some(seconds(30)));
        let paused = Song { playing: false, ..song.clone() };
        assert_eq!(paused.position(seconds(1070)), Some(seconds(30)));

        let status = Status::default();
        let options = BarOptions { music_buttons: true, ..BarOptions::default() };
        let progress = |now: i64| {
            let (module, now) = (Module::Music, seconds(now));
            let group = super::content(module, &options, &screen(), &status, Some(&song), now);
            group.unwrap().progress
        };
        assert_eq!((progress(1000), progress(1070)), (Some(150), Some(500)));
    }

    #[test]
    fn durations() {
        let show = |seconds: i64| duration(seconds * TICKS_PER_SECOND + 9_999_999);
        assert_eq!([show(0), show(65), show(3723)], ["0:00", "1:05", "1:02:03"]);
        assert_eq!(duration(-5), "0:00");
    }

    #[test]
    fn icons_follow_levels() {
        let icon =
            |status: Status, module| show(module, &status, None).unwrap().cells[0].icon.clone();
        let volume = |percent, muted| {
            let status = Status { volume: Some(Volume { percent, muted }), ..Status::default() };
            icon(status, Module::Volume).unwrap().0
        };
        assert_eq!(volume(0, false), Icon::Volume(0));
        assert_eq!(volume(1, false), Icon::Volume(1));
        assert_eq!(volume(50, false), Icon::Volume(2));
        assert_eq!(volume(100, false), Icon::Volume(3));
        assert_eq!(volume(100, true), Icon::Mute);

        let battery = |percent, plugged| {
            let battery = Some(Battery { percent, plugged });
            icon(Status { battery, ..Status::default() }, Module::Battery).unwrap()
        };
        assert_eq!(battery(100, false), (Icon::Battery(10), Tone::Normal));
        assert_eq!(battery(4, false), (Icon::Battery(0), Tone::Warning));
        assert_eq!(battery(4, true), (Icon::Charging(0), Tone::Normal));

        let wifi = |bars| {
            let network = Some(Network::Wifi(bars));
            icon(Status { network, ..Status::default() }, Module::Network).unwrap().0
        };
        assert_eq!([0, 1, 2, 4, 5].map(wifi), [0, 0, 1, 3, 3].map(Icon::Wifi));
    }

    #[test]
    fn modules_have_names() {
        for (name, module) in Module::KNOWN {
            assert_eq!((name.parse(), module.to_string().as_str()), (Ok(module), name));
        }
        let custom: Module = "custom:météo".parse().unwrap();
        assert_eq!(
            (custom, custom.to_string().as_str()),
            (Module::Custom("météo"), "custom:météo")
        );
        assert!("Clock".parse::<Module>().is_err());
        assert_eq!(lasting("a").as_ptr(), lasting(&String::from('a')).as_ptr());
    }

    #[test]
    fn amounts_keep_their_width() {
        const K: u64 = 1024;
        for (bytes, expected) in [
            (0, "\u{2007}\u{2007}0 ko"),
            (600, "\u{2007}\u{2007}1 ko"),
            (42 * K, "\u{2007}42 ko"),
            (999 * K, "999 ko"),
            // The next unit, instead of a fourth digit.
            (1000 * K, "1,0 Mo"),
            (1536 * K, "1,5 Mo"),
            (K * K * 994 / 100, "9,9 Mo"),
            (K * K * 996 / 100, "\u{2007}10 Mo"),
            (321 * K * K * K, "321 Go"),
            (5000 * K * K * K * K, "5000 To"),
        ] {
            assert_eq!(amount(bytes), expected, "{bytes}");
        }
    }

    #[test]
    fn network_and_disk() {
        let traffic = Some(Traffic { down: 1_258_291, up: 40_960 });
        let status = Status { traffic, ..Status::default() };
        let group = show(Module::Traffic, &status, None).unwrap();
        assert_eq!(text(&group), "1,2 Mo/s\u{2007}40 ko/s");
        const GIGABYTE: u64 = 1 << 30;
        let disk = |free| {
            let disk = Some(Disk { free: free * GIGABYTE, total: 500 * GIGABYTE });
            let status = Status { disk, ..Status::default() };
            let group = show(Module::Disk, &status, None).unwrap();
            (text(&group), group.cells[0].text[0].1)
        };
        assert_eq!(disk(120), ("120 Go".into(), Tone::Normal));
        assert_eq!(disk(49), ("49 Go".into(), Tone::Warning));
    }

    #[test]
    fn modules_of_the_user() {
        let custom = |click: Option<&str>, label: &str| Custom {
            command: "x".into(),
            interval: 1,
            label: label.into(),
            click: click.map(Into::into),
        };
        let options = BarOptions {
            custom: [
                ("a".into(), custom(None, "")),
                ("b".into(), custom(Some("show-binds"), "Paris")),
                ("silent".into(), custom(None, "Never alone")),
            ]
            .into(),
            ..BarOptions::default()
        };
        let texts = [("a", " 12° \r\nand more"), ("b", "13°"), ("silent", "\n")];
        let texts = texts.map(|(name, text)| (name, text.to_owned())).into();
        let status = Status { custom: texts, ..Status::default() };
        let show = |name| {
            super::content(Module::Custom(name), &options, &screen(), &status, None, 0)
                .map(|group| (text(&group), group.cells[0].click.clone().unwrap()))
        };
        assert_eq!(show("a"), Some(("12° and more".into(), Command::Refresh("a"))));
        assert_eq!(show("b"), Some(("Paris 13°".into(), Command::Run(Action::ShowBinds))));
        assert_eq!((show("silent"), show("unknown")), (None, None));

        // Other modules need some room too.
        let custom = [("a", "é".repeat(100))].into();
        let status = Status { custom, ..Status::default() };
        let group = super::content(Module::Custom("a"), &options, &screen(), &status, None, 0);
        assert_eq!(text(&group.unwrap()), "é".repeat(LONGEST_CUSTOM) + "…");
    }

    #[test]
    fn titles_are_cleaned() {
        assert_eq!(one_line("a\t\r\n  b\u{202e}c"), "a bc");
        assert_eq!(one_line(&"é".repeat(5000)).chars().count(), 200);
        assert_eq!(one_line(" \n "), "");
    }

    #[test]
    fn the_bar_takes_its_room_once() {
        let options = BarOptions { height: 38, ..BarOptions::default() };
        let bounds = Rect::new(-1920, 0, 1920, 1080);
        let mut monitor = MonitorInfo {
            id: "A".into(),
            bounds,
            work: Rect::new(-1920, 0, 1920, 1040),
            scale: 1.5,
            primary: true,
        };
        options.reserve(&mut monitor);
        assert_eq!(monitor.work, Rect::new(-1920, 57, 1920, 983));
        options.reserve(&mut monitor);
        assert_eq!(monitor.work, Rect::new(-1920, 57, 1920, 983));

        // Under a taskbar that is already there, taller than the bar.
        let bottom = BarOptions { position: Edge::Bottom, ..options };
        monitor.work = Rect::new(-1920, 0, 1920, 1000);
        bottom.reserve(&mut monitor);
        assert_eq!(monitor.work, Rect::new(-1920, 0, 1920, 1000));
    }

    fn rigid(w: f32) -> Wish {
        Wish { ideal: w, least: w }
    }

    #[test]
    fn center_is_centered_when_possible() {
        let spans = arrange(1000.0, 10.0, [&[rigid(100.0)], &[rigid(200.0)], &[rigid(300.0)]]);
        assert_eq!(spans[0], [Some(Span { x: 0.0, w: 100.0 })]);
        assert_eq!(spans[1], [Some(Span { x: 400.0, w: 200.0 })]);
        assert_eq!(spans[2], [Some(Span { x: 700.0, w: 300.0 })]);
        // Pushed by the right.
        let spans = arrange(1000.0, 10.0, [&[rigid(100.0)], &[rigid(200.0)], &[rigid(500.0)]]);
        assert_eq!(spans[1], [Some(Span { x: 290.0, w: 200.0 })]);
    }

    #[test]
    fn crowded_bars_keep_the_ends() {
        let spans = arrange(
            250.0,
            10.0,
            [&[rigid(100.0), rigid(100.0)], &[rigid(100.0)], &[rigid(100.0), rigid(100.0)]],
        );
        assert_eq!(spans[0], [Some(Span { x: 0.0, w: 100.0 }), None]);
        assert_eq!(spans[1], [None]);
        assert_eq!(spans[2], [None, Some(Span { x: 150.0, w: 100.0 })]);
    }

    fn wishes() -> impl Strategy<Value = Vec<Wish>> {
        let wish = (1.0f32..500.0, 0.0f32..=1.0)
            .prop_map(|(ideal, least)| Wish { ideal, least: ideal * least });
        prop::collection::vec(wish, 0..6)
    }

    proptest! {
        #[test]
        fn groups_never_overlap_nor_overflow(
            width in 0.0f32..4000.0, gap in 0.0f32..20.0,
            left in wishes(), center in wishes(), right in wishes(),
        ) {
            const SLACK: f32 = 0.01;
            let wanted = [&left[..], &center[..], &right[..]];
            let spans = arrange(width, gap, wanted);
            let mut end = -gap;
            for (span, wish) in spans.iter().flatten().zip(wanted.into_iter().flatten()) {
                let Some(span) = span else { continue };
                prop_assert!(span.x >= end + gap - SLACK, "{spans:?}");
                prop_assert!(span.w >= wish.least - SLACK && span.w <= wish.ideal + SLACK);
                end = span.x + span.w;
            }
            prop_assert!(end <= width + SLACK, "{spans:?}");

            // Nothing is cut nor dropped without need.
            let count = left.len() + center.len() + right.len();
            let ideal: f32 = wanted.into_iter().flatten().map(|w| w.ideal).sum();
            if ideal + gap * count.saturating_sub(1) as f32 <= width {
                for (span, wish) in spans.iter().flatten().zip(wanted.into_iter().flatten()) {
                    prop_assert!(span.is_some_and(|s| (s.w - wish.ideal).abs() < SLACK));
                }
            }
        }
    }
}
