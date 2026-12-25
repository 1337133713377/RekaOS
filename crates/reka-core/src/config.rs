//! Configuration file: parsing, validation and window rules.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::action::{Action, MAX_WORKSPACE};
use crate::anim::Curve;
use crate::bar::BarOptions;
use crate::dock::DockOptions;
use crate::frame::FrameOptions;
use crate::keys::{is_mouse_button, Binds, KeyCombo, ModKey};
use crate::layout::{CenterFocused, LayoutKind};
use crate::theme::{Around, Palette, Theme, ALIAS_OF_OLD_THEME};

/// The commented file written on first run. Also the source of the default binds.
pub const DEFAULT_TOML: &str = include_str!("../../../config/default.toml");

/// Version of the file format, for files to say which default bindings they know of.
const VERSION: u32 = 4;

/// Default bindings that appeared with each version. Older files get them too, as long
/// as nothing in there uses the same keys or does the same thing.
const NEW_BINDS: &[(u32, &[&str])] = &[
    (2, &["Mod+B"]),
    (
        3,
        &[
            "Mod+D",
            "Mod+F1",
            "Mod+M",
            "Mod+O",
            "Mod+MouseLeft",
            "Mod+MouseRight",
            "Mod+MouseMiddle",
            "Mod+WheelUp",
            "Mod+WheelDown",
            "Mod+Shift+WheelUp",
            "Mod+Shift+WheelDown",
            "Mod+Shift+B",
            "Mod+Shift+P",
            "Mod+Shift+C",
            "Mod+Ctrl+F",
            "Mod+Tab",
            "Mod+S",
            "Mod+Ctrl+S",
            "Mod+Ctrl+T",
            "Mod+Ctrl+V",
        ],
    ),
    (
        4,
        &[
            "Mod+Space",
            "Mod+A",
            "Mod+Shift+D",
            "Mod+H",
            "Mod+Ctrl+H",
            "Mod+Shift+M",
            "Mod+Shift+Q",
            "Mod+Ctrl+D",
            "Alt+Tab",
            "Alt+Shift+Tab",
            "VolumeUp",
            "VolumeDown",
            "VolumeMute",
        ],
    ),
];

/// Digests of the previous [`DEFAULT_TOML`]s, from [`digest`].
const OLD_DEFAULTS: [u64; 3] =
    [0x8002_4732_a1eb_9a09, 0xda45_0ebc_2937_6726, 0x684c_4a72_a840_1881];

/// The theme of the default files before version 4. There, it means that nobody chose one.
const OLD_THEME: &str = "catppuccin-mocha";

/// Whether the text is the default file of an older version, that the user never
/// changed: it can be replaced with the current one without losing anything.
pub fn is_old_default(text: &str) -> bool {
    OLD_DEFAULTS.contains(&digest(text))
}

/// FNV-1a, ignoring the kind of line endings.
fn digest(text: &str) -> u64 {
    text.bytes().filter(|b| *b != b'\r').fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The text of a configuration file, once another theme is chosen. Everything else stays
/// as it was written.
pub fn with_theme(text: &str, theme: Theme) -> Result<String, String> {
    // Notepad may add a byte order mark, and it is not part of the first line.
    let (mark, body) = match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text),
    };
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let is_table = |line: &str| line.trim_start().starts_with('[');
    let value = |line: &str| {
        let rest = line.trim_start().strip_prefix("theme")?.trim_start().strip_prefix('=')?;
        let quote = rest.trim_start().chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let start = line.len() - rest.trim_start().len();
        let end = line[start + 1..].find(quote)? + start + 2;
        Some(start..end)
    };
    // Keys that come after the name of a table belong to it.
    let top = body.split_inclusive('\n').take_while(|line| !is_table(line));
    let (mut position, mut found) = (0, None);
    for line in top {
        if let Some(range) = value(line) {
            found = Some(position + range.start..position + range.end);
        }
        position += line.len();
    }
    let version = toml::from_str::<Versioned>(body).map_or(VERSION, |file| file.version);
    let mut name = theme.to_string();
    if version < 4 && name == OLD_THEME {
        // This time, somebody did.
        name = ALIAS_OF_OLD_THEME.into();
    }
    let new = match found {
        Some(range) => format!("{}\"{name}\"{}", &body[..range.start], &body[range.end..]),
        None => format!("theme = \"{name}\"{newline}{body}"),
    };
    // Files can be written in more ways than the ones above.
    match Config::parse(&new) {
        Ok(config) if config.theme_name == theme => Ok(format!("{mark}{new}")),
        Ok(_) => Err("the line of the theme was not found".into()),
        Err(e) => Err(e),
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub theme_name: Theme,
    /// Its colors. Until [`Config::wear`], they are only close for the ones of the wallpaper.
    pub theme: Palette,
    pub layout: LayoutOptions,
    pub animations: Animations,
    pub border: Border,
    pub bar: BarOptions,
    pub dock: DockOptions,
    /// What windows wear.
    pub windows: FrameOptions,
    pub launcher: LauncherOptions,
    pub behavior: Behavior,
    pub rules: Vec<Rule>,
    pub binds: Binds,
    pub startup: Vec<String>,
    pub tray_icon: bool,
    /// Whether the taskbar of Windows goes away while Reka is there.
    pub hide_taskbar: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct LayoutOptions {
    pub default: LayoutKind,
    pub gaps_inner: u16,
    pub gaps_outer: u16,
    pub default_column_width: f64,
    pub preset_column_widths: Vec<f64>,
    pub center_focused_column: CenterFocused,
    pub center_single_column: bool,
    /// Whether a window that fills its workspace has neither gaps nor border.
    pub smart_gaps: bool,
    /// Part of the screen that the scratchpad takes, in both directions.
    pub scratchpad_size: f64,
    /// They have their own section.
    #[serde(skip)]
    pub workspaces: BTreeMap<u8, WorkspaceOptions>,
}

impl LayoutOptions {
    /// The position of the monitor chosen for a workspace, if there is one.
    pub fn monitor_of(&self, n: u8) -> Option<usize> {
        self.workspaces.get(&n)?.monitor.map(|monitor| usize::from(monitor) - 1)
    }
}

/// What is decided in advance about one workspace.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WorkspaceOptions {
    /// Shown instead of its number.
    pub name: Option<String>,
    pub layout: Option<LayoutKind>,
    /// The main one is the first, and the others follow from left to right.
    pub monitor: Option<u8>,
    /// Whether it exists even without any window.
    pub persistent: bool,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            default: LayoutKind::Scrolling,
            gaps_inner: 8,
            gaps_outer: 8,
            default_column_width: 0.5,
            preset_column_widths: vec![1.0 / 3.0, 0.5, 2.0 / 3.0],
            center_focused_column: CenterFocused::Never,
            center_single_column: false,
            smart_gaps: false,
            scratchpad_size: 0.8,
            workspaces: BTreeMap::new(),
        }
    }
}

/// The search box.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct LauncherOptions {
    /// Address that searches the web for what takes the place of `{}`. Empty for none.
    pub web_search: String,
}

impl Default for LauncherOptions {
    fn default() -> Self {
        Self { web_search: "https://www.google.com/search?q={}".into() }
    }
}

impl LauncherOptions {
    fn validate(&self) -> Result<(), String> {
        let address = &self.web_search;
        let is_web = address.starts_with("https://") || address.starts_with("http://");
        if address.is_empty() || is_web && address.contains("{}") {
            Ok(())
        } else {
            Err(format!("launcher.web-search: `{address}` is not like `https://...{{}}`"))
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Animations {
    pub enabled: bool,
    pub duration_ms: u16,
    pub curve: Curve,
    /// Whether windows slide when the workspace changes.
    pub workspaces: bool,
}

impl Default for Animations {
    fn default() -> Self {
        Self { enabled: true, duration_ms: 180, curve: Curve::default(), workspaces: true }
    }
}

impl Animations {
    /// Zero when animations are off.
    pub fn duration(&self) -> Duration {
        Duration::from_millis(if self.enabled { self.duration_ms.into() } else { 0 })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    /// The same color, see-through: 0 is invisible, 255 opaque.
    pub const fn alpha(self, alpha: u8) -> Rgba {
        Rgba { color: self, alpha }
    }
}

impl std::fmt::Display for Color {
    /// As it is written in the configuration.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

impl Serialize for Color {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let digits = s
            .strip_prefix('#')
            .filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        let value = digits
            .and_then(|d| u32::from_str_radix(d, 16).ok())
            .ok_or_else(|| format!("invalid color `{s}`, expected something like `#89b4fa`"))?;
        let [_, r, g, b] = value.to_be_bytes();
        Ok(Self { r, g, b })
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// A color that may be translucent: `#89b4fa` or `#89b4fa80`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgba {
    pub color: Color,
    pub alpha: u8,
}

impl From<Color> for Rgba {
    fn from(color: Color) -> Self {
        color.alpha(255)
    }
}

impl TryFrom<String> for Rgba {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let (color, alpha) = match s.char_indices().nth(7) {
            Some((end, _)) if s.len() == end + 2 => (&s[..end], &s[end..]),
            _ => (s.as_str(), "ff"),
        };
        let color = Color::try_from(color.to_owned());
        let alpha = Some(alpha).filter(|a| a.bytes().all(|b| b.is_ascii_hexdigit()));
        match (color, alpha.and_then(|a| u8::from_str_radix(a, 16).ok())) {
            (Ok(color), Some(alpha)) => Ok(Self { color, alpha }),
            _ => Err(format!(
                "invalid color `{s}`, expected something like `#1e1e2e` or `#1e1e2ef2`"
            )),
        }
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// From one color to another: `["#89b4fa", "#cba6f7"]`, or just one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Paint {
    pub from: Rgba,
    pub to: Rgba,
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Self { from: color.into(), to: color.into() }
    }
}

impl From<Rgba> for Paint {
    fn from(color: Rgba) -> Self {
        Self { from: color, to: color }
    }
}

impl<'de> Deserialize<'de> for Paint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Paint;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a color, or a list of two")
            }

            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Paint, E> {
                let color = Rgba::try_from(s.to_owned()).map_err(E::custom)?;
                Ok(Paint { from: color, to: color })
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut list: A,
            ) -> Result<Paint, A::Error> {
                let mut next = |index| {
                    let missing = || serde::de::Error::invalid_length(index, &self);
                    list.next_element::<Rgba>()?.ok_or_else(missing)
                };
                let paint = Paint { from: next(0)?, to: next(1)? };
                match list.next_element::<Rgba>()? {
                    None => Ok(paint),
                    Some(_) => Err(serde::de::Error::invalid_length(3, &self)),
                }
            }
        }

        d.deserialize_any(Visitor)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Border {
    pub enabled: bool,
    /// In logical pixels. With 0, the thin border that Windows 11 draws itself.
    pub width: u16,
    /// Of the corners of the windows, in logical pixels.
    pub radius: Option<u16>,
    /// Of the gradient, in degrees: 0 goes to the right, 90 to the bottom.
    pub angle: f32,
    /// Colors left out come from the theme.
    active: Option<Paint>,
    inactive: Option<Paint>,
    #[serde(skip)]
    pub colors: BorderColors,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BorderColors {
    pub active: Paint,
    pub inactive: Paint,
}

impl Default for Border {
    fn default() -> Self {
        let mut border = Self {
            enabled: false,
            width: 3,
            radius: None,
            angle: 45.0,
            active: None,
            inactive: None,
            colors: BorderColors::default(),
        };
        border.apply(&Palette::default());
        border
    }
}

impl Border {
    fn validate(&self) -> Result<(), String> {
        if self.width > 20 {
            return Err(format!("border.width: {} is more than 20", self.width));
        }
        if self.radius.is_some_and(|radius| radius > 50) {
            return Err("border.radius: more than 50".into());
        }
        if !self.angle.is_finite() {
            return Err("border.angle: not a number".into());
        }
        Ok(())
    }

    /// What the default files said before version 4: windows have no border anymore.
    fn forget_old_look(&mut self) {
        let is_plain = self.active.is_none() && self.inactive.is_none() && self.radius.is_none();
        if self.width == 3 && is_plain {
            self.enabled = false;
        }
    }

    fn forget_default_colors(&mut self, default: &Palette) {
        self.active.take_if(|paint| *paint == default.accent.into());
        self.inactive.take_if(|paint| *paint == default.overlay.into());
    }

    fn apply(&mut self, theme: &Palette) {
        let gradient = Paint { from: theme.accent.into(), to: theme.accent2.into() };
        self.colors = BorderColors {
            active: self.active.unwrap_or(gradient),
            inactive: self.inactive.unwrap_or(theme.overlay.into()),
        };
    }

    /// Width of the border that we draw, in logical pixels.
    pub fn drawn_width(&self) -> u16 {
        if self.enabled {
            self.width
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HideMethod {
    #[default]
    Auto,
    Offscreen,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Behavior {
    pub focus_follows_mouse: bool,
    /// Only when the focus changes from the keyboard.
    pub mouse_follows_focus: bool,
    pub hide_method: HideMethod,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleMode {
    Tile,
    Float,
    Ignore,
}

#[derive(Clone, Debug)]
pub struct Rule {
    exe: Option<Regex>,
    class: Option<Regex>,
    title: Option<Regex>,
    outcome: RuleOutcome,
}

/// What the matching rules say about a window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RuleOutcome {
    pub mode: Option<RuleMode>,
    pub workspace: Option<u8>,
    pub column_width: Option<f64>,
    /// Whether it can have our title bar.
    pub title_bar: Option<bool>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| e.to_string())?;
        raw.validate()
    }

    /// Changes the theme. Colors that are written in the file stay.
    pub fn wear(&mut self, theme: Theme, around: &Around) {
        self.theme_name = theme;
        self.theme = theme.colors(around);
        self.bar.apply(&self.theme);
        self.border.apply(&self.theme);
    }

    /// Options of the layouts, that leave room for the borders: gaps are between them.
    pub fn tiling(&self) -> LayoutOptions {
        let width = self.border.drawn_width();
        LayoutOptions {
            gaps_inner: self.layout.gaps_inner + 2 * width,
            gaps_outer: self.layout.gaps_outer + width,
            ..self.layout.clone()
        }
    }

    /// What a workspace is called: its number, without a name.
    pub fn workspace_name(&self, n: u8) -> String {
        let named = self.layout.workspaces.get(&n).and_then(|ws| ws.name.clone());
        named.unwrap_or_else(|| n.to_string())
    }

    /// Merges every rule matching the window; later rules win.
    pub fn rules_for(&self, exe: &str, class: &str, title: &str) -> RuleOutcome {
        let mut out = RuleOutcome::default();
        for rule in &self.rules {
            let ok = |re: &Option<Regex>, s: &str| re.as_ref().is_none_or(|re| re.is_match(s));
            if ok(&rule.exe, exe) && ok(&rule.class, class) && ok(&rule.title, title) {
                out.mode = rule.outcome.mode.or(out.mode);
                out.workspace = rule.outcome.workspace.or(out.workspace);
                out.column_width = rule.outcome.column_width.or(out.column_width);
                out.title_bar = rule.outcome.title_bar.or(out.title_bar);
            }
        }
        out
    }
}

impl Default for Config {
    /// The configuration of [`DEFAULT_TOML`].
    fn default() -> Self {
        Self::parse(DEFAULT_TOML).expect("the built-in configuration is covered by tests")
    }
}

/// The only thing to know about a file at first.
#[derive(Deserialize)]
struct Versioned {
    #[serde(default = "first_version")]
    version: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawConfig {
    /// Files written before this existed do not have it.
    #[serde(default = "first_version")]
    version: u32,
    #[serde(default, rename = "mod")]
    mod_key: ModKey,
    theme: Option<String>,
    #[serde(default)]
    startup: Vec<String>,
    #[serde(default = "yes")]
    tray_icon: bool,
    #[serde(default = "yes")]
    hide_taskbar: bool,
    #[serde(default)]
    layout: LayoutOptions,
    /// By number.
    #[serde(default)]
    workspaces: BTreeMap<String, WorkspaceOptions>,
    #[serde(default)]
    animations: Animations,
    #[serde(default)]
    border: Border,
    #[serde(default)]
    bar: BarOptions,
    #[serde(default)]
    dock: DockOptions,
    #[serde(default)]
    windows: FrameOptions,
    #[serde(default)]
    launcher: LauncherOptions,
    #[serde(default)]
    behavior: Behavior,
    #[serde(default)]
    rules: Vec<RawRule>,
    /// Omitting the whole table keeps the default bindings.
    binds: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawRule {
    exe: Option<String>,
    class: Option<String>,
    title: Option<String>,
    mode: Option<RuleMode>,
    workspace: Option<u8>,
    column_width: Option<f64>,
    title_bar: Option<bool>,
}

const fn first_version() -> u32 {
    1
}

const fn yes() -> bool {
    true
}

/// In the place of an action, leaves the keys to Windows.
const NO_ACTION: &str = "none";

const MAX_GAP: u16 = 500;
/// Longest name of a workspace. There are other things in the bar.
const MAX_NAME: usize = 40;

impl RawConfig {
    fn validate(mut self) -> Result<Config, String> {
        let binds = self.binds()?;
        let mut layout = self.layout;
        for (number, options) in self.workspaces {
            let n = number.parse().ok().filter(|n| (1..=MAX_WORKSPACE).contains(n));
            let n = n.ok_or_else(|| {
                format!("workspaces.{number}: not a number between 1 and {MAX_WORKSPACE}")
            })?;
            let length = options.name.as_ref().map(|name| name.trim().chars().count());
            if length.is_some_and(|length| !(1..=MAX_NAME).contains(&length)) {
                return Err(format!("workspaces.{number}.name: not 1 to {MAX_NAME} characters"));
            }
            if options.monitor == Some(0) {
                return Err(format!("workspaces.{number}.monitor: the first one is 1"));
            }
            layout.workspaces.insert(n, options);
        }
        for (name, gap) in [("gaps-inner", layout.gaps_inner), ("gaps-outer", layout.gaps_outer)] {
            if gap > MAX_GAP {
                return Err(format!("layout.{name}: {gap} is too large (at most {MAX_GAP})"));
            }
        }
        check_width("layout.default-column-width", layout.default_column_width)?;
        for width in &layout.preset_column_widths {
            check_width("layout.preset-column-widths", *width)?;
        }
        if layout.preset_column_widths.windows(2).any(|w| w[0] >= w[1]) {
            return Err("layout.preset-column-widths: widths must be in increasing order".into());
        }
        if !(0.2..=1.0).contains(&layout.scratchpad_size) {
            return Err("layout.scratchpad-size: must be between 0.2 and 1".into());
        }
        if self.animations.duration_ms > 2000 {
            return Err("animations.duration-ms: must be at most 2000".into());
        }
        self.bar.validate()?;
        self.border.validate()?;
        self.dock.validate()?;
        self.launcher.validate()?;
        if self.version < 3 {
            // They came with every color written down, which would hide the theme.
            let old = Theme::CatppuccinMocha.palette();
            self.bar.forget_default_colors(&old);
            self.border.forget_default_colors(&old);
        }
        if self.version < 4 {
            self.bar.forget_old_look();
            self.border.forget_old_look();
            // The Dock takes the place of the taskbar.
            self.hide_taskbar |= self.dock.enabled;
        }
        let theme = match self.theme.as_deref() {
            Some(OLD_THEME) if self.version < 4 => Theme::default(),
            Some(name) => name.parse()?,
            None => Theme::default(),
        };

        let rules = self
            .rules
            .into_iter()
            .enumerate()
            .map(|(i, rule)| rule.validate().map_err(|e| format!("rules[{i}]: {e}")))
            .collect::<Result<_, _>>()?;

        let mut config = Config {
            theme_name: theme,
            theme: Palette::default(),
            layout,
            animations: self.animations,
            border: self.border,
            bar: self.bar,
            dock: self.dock,
            windows: self.windows,
            launcher: self.launcher,
            behavior: self.behavior,
            rules,
            binds,
            startup: self.startup,
            tray_icon: self.tray_icon,
            hide_taskbar: self.hide_taskbar,
        };
        config.wear(theme, &Around::default());
        Ok(config)
    }

    fn binds(&mut self) -> Result<Binds, String> {
        let default = || {
            let file: RawConfig = toml::from_str(DEFAULT_TOML).map_err(|e| e.to_string())?;
            Ok::<_, String>(file.binds.unwrap_or_default())
        };
        let Some(written) = self.binds.take() else {
            return parse_binds(&default()?, self.mod_key).map(|(binds, _)| binds);
        };
        let (mut binds, freed) = parse_binds(&written, self.mod_key)?;
        if self.version < VERSION {
            let (mut new, _) = parse_binds(&default()?, self.mod_key)?;
            let versions = NEW_BINDS.iter().filter(|(version, _)| *version > self.version);
            // Compared with what is written only: some actions come with several keys.
            let mut added = Binds::new();
            for keys in versions.flat_map(|(_, keys)| *keys) {
                let combo = KeyCombo::parse(keys, self.mod_key)?;
                let Some(action) = new.remove(&combo) else { continue };
                let taken = binds.contains_key(&combo) || freed.contains(&combo);
                // The mouse comes in addition to the keyboard.
                let mut others = binds.iter().filter(|(c, _)| c.is_mouse() == combo.is_mouse());
                if !taken && !others.any(|(_, a)| *a == action) {
                    added.insert(combo, action);
                }
            }
            binds.extend(added);
        }
        Ok(binds)
    }
}

/// The bindings, and the keys that are explicitly left alone.
fn parse_binds(
    raw: &BTreeMap<String, String>,
    mod_key: ModKey,
) -> Result<(Binds, HashSet<KeyCombo>), String> {
    let (mut binds, mut freed) = (Binds::new(), HashSet::new());
    // Whether each of them was written with `Mod`.
    let mut known: HashMap<KeyCombo, bool> = HashMap::new();
    for (keys, action) in raw {
        let combo = KeyCombo::parse(keys, mod_key).map_err(|e| format!("binds: {e}"))?;
        let is_relative = keys.split('+').any(|part| part.trim().eq_ignore_ascii_case("mod"));
        match known.insert(combo, is_relative) {
            Some(before) if before == is_relative => {
                return Err(format!("binds: `{combo}` is bound twice (once as `{keys}`)"));
            }
            // `Alt+Tab` keeps its meaning when `Mod` becomes Alt.
            Some(false) => {
                known.insert(combo, false);
                continue;
            }
            Some(true) => {
                binds.remove(&combo);
                freed.remove(&combo);
            }
            None => {}
        }
        if action.trim() == NO_ACTION {
            freed.insert(combo);
        } else {
            let action: Action = action.parse().map_err(|e| format!("binds.\"{keys}\": {e}"))?;
            if action.needs_mouse() && !is_mouse_button(combo.vk) {
                return Err(format!(
                    "binds.\"{keys}\": `{action}` needs a button of the mouse, such as \
                     Mod+MouseLeft"
                ));
            }
            binds.insert(combo, action);
        }
    }
    Ok((binds, freed))
}

impl RawRule {
    fn validate(self) -> Result<Rule, String> {
        if self.exe.is_none() && self.class.is_none() && self.title.is_none() {
            return Err("needs at least one of exe, class or title".into());
        }
        if let Some(n) = self.workspace.filter(|n| *n > MAX_WORKSPACE) {
            return Err(format!("workspace {n} is more than {MAX_WORKSPACE}"));
        }
        if let Some(width) = self.column_width {
            check_width("column-width", width)?;
        }
        let compile = |pattern: Option<String>| {
            pattern
                .map(|p| RegexBuilder::new(&p).case_insensitive(true).build())
                .transpose()
                .map_err(|e| e.to_string())
        };
        Ok(Rule {
            exe: compile(self.exe)?,
            class: compile(self.class)?,
            title: compile(self.title)?,
            outcome: RuleOutcome {
                mode: self.mode,
                workspace: self.workspace,
                column_width: self.column_width,
                title_bar: self.title_bar,
            },
        })
    }
}

fn check_width(name: &str, width: f64) -> Result<(), String> {
    // Written so that NaN fails.
    if (0.1..=1.0).contains(&width) {
        Ok(())
    } else {
        Err(format!("{name}: {width} is not between 0.1 and 1.0"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Action;
    use crate::geometry::Direction;
    use crate::tints::Tints;

    #[test]
    fn default_file_is_valid_and_matches_code_defaults() {
        let file = Config::parse(DEFAULT_TOML).unwrap();
        let empty = Config::parse("").unwrap();
        assert_eq!(file.binds, empty.binds);
        assert!(file.binds.len() > 50);
        assert_eq!(file.layout.default, empty.layout.default);
        assert_eq!(file.layout.gaps_inner, empty.layout.gaps_inner);
        assert_eq!(file.layout.gaps_outer, empty.layout.gaps_outer);
        assert_eq!(file.layout.default_column_width, empty.layout.default_column_width);
        assert_eq!(file.layout.center_focused_column, empty.layout.center_focused_column);
        assert_eq!(file.layout.center_single_column, empty.layout.center_single_column);
        assert_eq!(file.animations.duration(), empty.animations.duration());
        assert_eq!(file.animations.curve, empty.animations.curve);
        assert_eq!(file.theme, empty.theme);
        assert_eq!(file.border.colors, empty.border.colors);
        assert_eq!(file.border.width, empty.border.width);
        assert_eq!(file.border.radius, empty.border.radius);
        assert_eq!(file.border.angle, empty.border.angle);
        assert_eq!(file.bar, empty.bar);
        assert_eq!(file.launcher, empty.launcher);
        assert_eq!(file.dock, empty.dock);
        assert_eq!(file.windows, empty.windows);
        assert_eq!(file.border.enabled, empty.border.enabled);
        assert_eq!(file.hide_taskbar, empty.hide_taskbar);
        assert_eq!(file.behavior.focus_follows_mouse, empty.behavior.focus_follows_mouse);
        assert_eq!(file.behavior.mouse_follows_focus, empty.behavior.mouse_follows_focus);
        assert_eq!(file.behavior.hide_method, empty.behavior.hide_method);
    }

    #[test]
    fn launcher() {
        let web = |address: &str| {
            Config::parse(&format!("[launcher]\nweb-search = '{address}'")).map(|c| c.launcher)
        };
        assert_eq!(web("").unwrap().web_search, "");
        assert!(web("https://duckduckgo.com/?q={}").is_ok());
        assert!(web("https://duckduckgo.com").is_err());
        assert!(web("calc.exe {}").is_err());
    }

    #[test]
    fn translucent_colors() {
        let c = Config::parse("[bar]\nbackground = '#0102037f'\nmodule-background = '#010203'");
        let bar = c.unwrap().bar.colors;
        let color = Color { r: 1, g: 2, b: 3 };
        assert_eq!(bar.background, Rgba { color, alpha: 0x7f });
        assert_eq!(bar.module_background, Rgba { color, alpha: 0xff });
    }

    #[test]
    fn the_theme_changes_and_nothing_else() {
        let change = |text: &str| with_theme(text, Theme::Nord);
        // The one of the default file, among its comments.
        let new = change(DEFAULT_TOML).unwrap();
        let line = |theme: &str| format!("\ntheme = \"{theme}\"\n");
        assert_eq!(new, DEFAULT_TOML.replace(&line("macos"), &line("nord")));
        assert_eq!(with_theme(&new, Theme::Macos).unwrap(), DEFAULT_TOML);

        for (before, after) in [
            ("", "theme = \"nord\"\n"),
            ("[bar]\nenabled = true", "theme = \"nord\"\n[bar]\nenabled = true"),
            ("mod = 'alt'\r\n", "theme = \"nord\"\r\nmod = 'alt'\r\n"),
            ("\u{feff}theme='oled'", "\u{feff}theme=\"nord\""),
            ("  theme  =  'oled' # 'dark'\r\n", "  theme  =  \"nord\" # 'dark'\r\n"),
            // In a comment, it is not the one.
            ("# theme = 'oled'\n", "theme = \"nord\"\n# theme = 'oled'\n"),
            // With accents before it.
            ("# é\ntheme = \"oled\"\n[layout]", "# é\ntheme = \"nord\"\n[layout]"),
        ] {
            assert_eq!(change(before).as_deref(), Ok(after), "{before:?}");
        }
        // Written in a way that is not expected, or with an error.
        assert!(change("\"theme\" = 'oled'").is_err());
        assert!(change("theme = '''oled'''").is_err());
        assert!(change("theme = 'nothing'\n[bar]\nheight = -1").is_err());
        // The default one of the older files is not chosen there, unless it is on purpose.
        let old = "version = 3\ntheme = \"catppuccin-mocha\"\n";
        assert_eq!(Config::parse(old).unwrap().theme_name, Theme::Macos);
        let new = with_theme(old, Theme::CatppuccinMocha).unwrap();
        assert_eq!(new, "version = 3\ntheme = \"catppuccin\"\n");
        assert_eq!(Config::parse(&new).unwrap().theme_name, Theme::CatppuccinMocha);
        let recent = format!("version = {VERSION}\ntheme = \"catppuccin-mocha\"\n");
        assert_eq!(Config::parse(&recent).unwrap().theme_name, Theme::CatppuccinMocha);
        // An error of the theme itself goes away.
        assert_eq!(change("theme = 'nothing'").as_deref(), Ok("theme = \"nord\""));
    }

    #[test]
    fn themes_can_be_tried() {
        let text = "theme = 'nord'\n[bar]\naccent = '#010203'";
        let mut c = Config::parse(text).unwrap();
        c.wear(Theme::Dracula, &Around::default());
        let dracula = Theme::Dracula.palette();
        assert_eq!((c.theme_name, c.theme), (Theme::Dracula, dracula));
        assert_eq!(c.bar.colors.warning, dracula.warning);
        assert_eq!(c.bar.colors.accent, Color { r: 1, g: 2, b: 3 });
        assert_eq!(c.border.colors.active.from, dracula.accent.into());

        // Until its colors are known, the wallpaper gives others.
        let mut c = Config::parse("theme = 'wallpaper'").unwrap();
        assert_eq!(c.theme, Theme::CatppuccinMocha.palette());
        let tints = Tints::plain(Color { r: 200, g: 40, b: 40 });
        let around = Around { tints: Some(tints), is_light: true };
        c.wear(Theme::Wallpaper, &around);
        assert_eq!(c.theme, tints.palette(false));
        c.wear(Theme::WallpaperLight, &around);
        assert_eq!(c.theme, tints.palette(true));
        c.wear(Theme::Nord, &around);
        assert_eq!(c.theme, Theme::Nord.palette());
        c.wear(Theme::Macos, &around);
        assert_eq!(c.theme, Theme::MacosLight.palette());
    }

    #[test]
    fn themes_apply_to_what_is_not_written() {
        let nord = Theme::Nord.palette();
        let c = Config::parse("theme = 'nord'\n[bar]\naccent = '#010203'").unwrap();
        assert_eq!(c.theme, nord);
        let active = Paint { from: nord.accent.into(), to: nord.accent2.into() };
        assert_eq!(c.border.colors, BorderColors { active, inactive: nord.overlay.into() });
        assert_eq!(c.bar.colors.accent, Color { r: 1, g: 2, b: 3 });
        assert_eq!(c.bar.colors.foreground, nord.text);
        // Translucent parts stay so.
        assert_eq!(c.bar.colors.background, Rgba { color: nord.base, alpha: 0 });

        // The first files had the default colors written down, but not on purpose.
        let old = "theme = 'nord'\n[border]\nactive = '#89b4fa'\ninactive = '#010203'";
        let c = Config::parse(old).unwrap();
        assert_eq!(c.border.colors.active, active);
        assert_eq!(c.border.colors.inactive, Color { r: 1, g: 2, b: 3 }.into());
        let recent = Config::parse(&format!("version = {VERSION}\n{old}")).unwrap();
        assert_eq!(recent.border.colors.active, Color { r: 0x89, g: 0xb4, b: 0xfa }.into());
    }

    #[test]
    fn borders_have_their_own_room() {
        let gaps = |text: &str| {
            let options = Config::parse(text).unwrap().tiling();
            (options.gaps_inner, options.gaps_outer)
        };
        let layout = "[layout]\ngaps-inner = 10\ngaps-outer = 5\n";
        assert_eq!(gaps(&format!("{layout}[border]\nenabled = true\nwidth = 4")), (18, 9));
        assert_eq!(gaps(&format!("{layout}[border]\nenabled = true\nwidth = 0")), (10, 5));
        assert_eq!(gaps(&format!("{layout}[border]\nenabled = false")), (10, 5));
    }

    #[test]
    fn untouched_old_files_are_recognized() {
        assert!(!is_old_default(DEFAULT_TOML));
        assert!(is_old_default(include_str!("../../reka/tests/data/config-v0.3.0.toml")));
        assert_eq!(digest("a\r\nb"), digest("a\nb"));
        assert_ne!(digest("ab"), digest("ba"));
    }

    #[test]
    fn older_files_get_the_new_bindings() {
        let bind = |c: &Config, keys: &str| {
            c.binds.get(&KeyCombo::parse(keys, ModKey::Super).unwrap()).cloned()
        };
        let old = Config::parse("[binds]\n'Mod+Q' = 'close-window'").unwrap();
        assert_eq!(bind(&old, "Mod+B"), Some(Action::ToggleBar));
        // Not the ones that were there from the start: they were removed on purpose.
        assert_eq!(bind(&old, "Mod+F"), None);
        // Neither when the keys are taken, or explicitly free, nor twice.
        for line in ["'Mod+B' = 'quit'", "'Mod+B' = 'none'", "'Mod+F9' = 'toggle-bar'"] {
            let c = Config::parse(&format!("[binds]\n{line}")).unwrap();
            assert_ne!(bind(&c, "Mod+B"), Some(Action::ToggleBar), "{line}");
        }
        // An action can have several keys.
        assert_eq!(bind(&old, "Mod+O"), Some(Action::ShowOverview));
        assert_eq!(bind(&old, "Mod+Tab"), Some(Action::ShowOverview));
        let other = Config::parse("[binds]\n'Mod+N' = 'show-overview'").unwrap();
        assert_eq!((bind(&other, "Mod+O"), bind(&other, "Mod+Tab")), (None, None));
        // The mouse does what keys already do.
        let keyboard = Config::parse("[binds]\n'Mod+N' = 'focus-workspace-next'").unwrap();
        assert_eq!(bind(&keyboard, "Mod+WheelDown"), Some(Action::FocusWorkspaceNext));
        let mouse = Config::parse("[binds]\n'Alt+WheelUp' = 'focus-workspace-next'").unwrap();
        assert_eq!(bind(&mouse, "Mod+WheelDown"), None);
        // A recent file means what it says.
        let recent = format!("version = {VERSION}\n[binds]\n'Mod+Q' = 'close-window'");
        assert_eq!(Config::parse(&recent).unwrap().binds.len(), 1);
    }

    #[test]
    fn alt_keeps_its_own_keys() {
        // The other meaning of the same keys would be a mistake in any other case.
        let config = Config::parse(&DEFAULT_TOML.replace("mod = \"super\"", "mod = \"alt\""));
        let config = config.unwrap();
        let of = |keys: &str| config.binds.get(&KeyCombo::parse(keys, ModKey::Alt).unwrap());
        assert_eq!(of("Alt+Tab"), Some(&Action::SwitchApp));
        assert_eq!(of("Mod+Tab"), Some(&Action::SwitchApp));
        assert_eq!(of("Mod+O"), Some(&Action::ShowOverview));
        for text in [
            "\"Super+Tab\" = 'quit'\n\"Mod+Tab\" = 'none'",
            "\"Mod+Tab\" = 'quit'\n\"Win+Tab\" = 'none'",
        ] {
            let config = Config::parse(&format!("version = 4\n[binds]\n{text}")).unwrap();
            let tab = KeyCombo::parse("Super+Tab", ModKey::Super).unwrap();
            let is_quit = text.starts_with("\"Super");
            assert_eq!(config.binds.get(&tab) == Some(&Action::Quit), is_quit, "{text}");
        }
        let twice = "version = 4\n[binds]\n\"Win+Tab\" = 'quit'\n\"Super+Tab\" = 'none'";
        assert!(Config::parse(twice).unwrap_err().contains("twice"));
    }

    #[test]
    fn new_bindings_are_in_the_default_file() {
        let default = Config::default();
        for keys in NEW_BINDS.iter().flat_map(|(_, keys)| *keys) {
            let combo = KeyCombo::parse(keys, ModKey::Super).unwrap();
            assert!(default.binds.contains_key(&combo), "{keys}");
        }
        assert!(DEFAULT_TOML.contains(&format!("\nversion = {VERSION}\n")));
        assert!(NEW_BINDS.iter().all(|(version, _)| *version <= VERSION));
    }

    #[test]
    fn older_files_get_the_new_look() {
        let new = Config::default();
        let old = Config::parse(include_str!("../../reka/tests/data/config-v0.3.0.toml")).unwrap();
        assert_eq!((old.theme_name, &old.bar, &old.dock), (new.theme_name, &new.bar, &new.dock));
        assert_eq!((old.border.enabled, old.hide_taskbar), (false, true));
        // So do those that say nothing.
        assert_eq!(Config::parse("").unwrap().bar, new.bar);

        // What was chosen stays, and nothing is there twice.
        let old = "[bar]\nheight = 40\nleft = ['clock']\ncenter = ['music']\n\
                   right = ['cpu', 'memory', 'network', 'volume', 'battery', 'clock', 'power']";
        assert!(Config::parse(old).is_err());
        let old = old.replace("['clock']", "['window']");
        let bar = Config::parse(&old).unwrap().bar;
        assert_eq!((bar.height, &bar.left[..]), (40, &[crate::bar::Module::Window][..]));
        assert!(bar.center.is_empty() && bar.right == new.bar.right);
        let border = |text: &str| Config::parse(&format!("[border]\n{text}")).unwrap().border;
        assert!(!border("enabled = true\nwidth = 3").enabled);
        assert!(border("enabled = true\nwidth = 5").enabled);
        assert!(border("enabled = true\nactive = '#ff0000'").enabled);
        let recent = Config::parse("version = 4\n[border]\nenabled = true\nwidth = 3").unwrap();
        assert!(recent.border.enabled);
        assert!(!Config::parse("version = 4\nhide-taskbar = false").unwrap().hide_taskbar);
    }

    #[test]
    fn mod_key_applies_to_binds() {
        let text = "mod = 'alt'\n[binds]\n'Mod+Left' = 'focus-left'";
        let c = Config::parse(&format!("version = {VERSION}\n{text}")).unwrap();
        let combo = KeyCombo::parse("Alt+Left", ModKey::Super).unwrap();
        assert_eq!(c.binds.len(), 1);
        assert_eq!(c.binds.get(&combo), Some(&Action::Focus(Direction::Left)));
        // The default bindings also work with Alt.
        assert!(Config::parse("mod = 'alt'").is_ok());
    }

    #[test]
    fn rules_merge_and_later_ones_win() {
        let c = Config::parse(
            r#"
            [[rules]]
            exe = '^discord\.exe$'
            workspace = 9
            mode = "float"
            [[rules]]
            exe = 'discord'
            title = 'call'
            mode = "tile"
            "#,
        )
        .unwrap();
        let out = c.rules_for("Discord.exe", "Chrome_WidgetWin_1", "General");
        assert_eq!((out.workspace, out.mode), (Some(9), Some(RuleMode::Float)));
        let out = c.rules_for("Discord.exe", "Chrome_WidgetWin_1", "Call with Bob");
        assert_eq!((out.workspace, out.mode), (Some(9), Some(RuleMode::Tile)));
        assert_eq!(c.rules_for("notepad.exe", "", ""), RuleOutcome::default());
    }

    #[test]
    fn errors_say_what_is_wrong() {
        for (text, expected) in [
            ("nope = 1", "nope"),
            ("[layout]\ngap = 1", "gap"),
            ("[layout]\ngaps-inner = 9999", "gaps-inner"),
            ("[layout]\ndefault-column-width = 0.0", "default-column-width"),
            ("[layout]\ndefault-column-width = nan", "default-column-width"),
            ("[layout]\npreset-column-widths = [0.5, 0.3]", "increasing"),
            ("[layout]\ndefault = 'grid'", "grid"),
            ("[animations]\nduration-ms = 60000", "duration-ms"),
            ("theme = 'blue'", "catppuccin-mocha"),
            ("[binds]\n'Mod+A' = 'mouse-move'", "MouseLeft"),
            ("[binds]\n'Mod+WheelUp' = 'mouse-resize'", "MouseLeft"),
            ("[border]\nactive = 'red'", "red"),
            ("[border]\nactive = '#+12345'", "#+12345"),
            ("[border]\nactive = ['#123456', 'red']", "red"),
            ("[border]\nactive = ['#123456']", "list of two"),
            ("[border]\nactive = ['#123456', '#123456', '#123456']", "list of two"),
            ("[border]\nactive = 3", "a color"),
            ("[border]\nwidth = 21", "21"),
            ("[border]\nangle = nan", "angle"),
            ("[bar]\nheight = 5", "bar.height"),
            ("[bar]\nfont-size = 40", "bar.font-size"),
            ("[bar]\nfont-size = nan", "bar.font-size"),
            ("[bar]\nleft = ['clock']", "clock is listed twice"),
            ("[bar]\nleft = ['custom:a']", "[bar.custom.a]"),
            ("[bar.custom.a]\ncommand = ' '", "bar.custom.a.command"),
            ("[bar.custom.a]\ninterval = 5", "command"),
            ("[bar.custom.a]\ncommand = 'x'\ninterval = 0", "bar.custom.a.interval"),
            ("[bar.custom.a]\ncommand = 'x'\nclick = 'x'", "bar.custom.a.click"),
            ("[bar]\ndisk = 'C'", "bar.disk"),
            ("[dock]\nsize = 5", "dock.size"),
            ("[dock]\nsize = 60\nmagnified-size = 50", "dock.magnified-size"),
            ("[bar]\nleft = ['weather']", "weather"),
            ("[bar]\nbackground = '#11223'", "#11223"),
            ("[bar]\nbackground = '#1122334'", "#1122334"),
            ("[bar]\nbackground = '#112233+f'", "#112233+f"),
            ("[bar]\nbackground = '#112233é'", "#112233é"),
            ("[[rules]]\nmode = 'float'", "rules[0]"),
            ("[[rules]]\nexe = '('", "rules[0]"),
            ("[[rules]]\nexe = 'a'\nworkspace = 100", "workspace 100"),
            ("[layout]\nscratchpad-size = 1.5", "layout.scratchpad-size"),
            ("[workspaces.0]\nname = 'a'", "workspaces.0"),
            ("[workspaces.web]\nname = 'a'", "workspaces.web"),
            ("[workspaces.1]\nname = ' '", "workspaces.1.name"),
            ("[workspaces.1]\nmonitor = 0", "workspaces.1.monitor"),
            ("[binds]\n'Mod+A' = 'nope'", "nope"),
            ("[binds]\n'Mod+L' = 'focus-right'", "Win+L"),
            ("[binds]\n'Win+A' = 'quit'\n'Super+A' = 'quit'", "bound twice"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(expected), "{text:?} gave {error:?}");
        }
    }
}
