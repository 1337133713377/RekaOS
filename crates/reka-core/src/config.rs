//! Configuration file: parsing, validation and window rules.

use std::collections::BTreeMap;
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use serde::Deserialize;

use crate::action::MAX_WORKSPACE;
use crate::anim::Curve;
use crate::bar::BarOptions;
use crate::keys::{Binds, KeyCombo, ModKey};
use crate::layout::{CenterFocused, LayoutKind};

/// The commented file written on first run. Also the source of the default binds.
pub const DEFAULT_TOML: &str = include_str!("../../../config/default.toml");

#[derive(Clone, Debug)]
pub struct Config {
    pub layout: LayoutOptions,
    pub animations: Animations,
    pub border: Border,
    pub bar: BarOptions,
    pub behavior: Behavior,
    pub rules: Vec<Rule>,
    pub binds: Binds,
    pub startup: Vec<String>,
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
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Animations {
    pub enabled: bool,
    pub duration_ms: u16,
    pub curve: Curve,
}

impl Default for Animations {
    fn default() -> Self {
        Self { enabled: true, duration_ms: 180, curve: Curve::default() }
    }
}

impl Animations {
    /// Zero when animations are off.
    pub fn duration(&self) -> Duration {
        Duration::from_millis(if self.enabled { self.duration_ms.into() } else { 0 })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub color: Color,
    pub alpha: u8,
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

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Border {
    pub enabled: bool,
    pub active: Color,
    pub inactive: Color,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            enabled: true,
            active: Color { r: 0x89, g: 0xb4, b: 0xfa },
            inactive: Color { r: 0x45, g: 0x47, b: 0x5a },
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
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| e.to_string())?;
        raw.validate()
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawConfig {
    #[serde(default, rename = "mod")]
    mod_key: ModKey,
    #[serde(default)]
    startup: Vec<String>,
    #[serde(default)]
    layout: LayoutOptions,
    #[serde(default)]
    animations: Animations,
    #[serde(default)]
    border: Border,
    #[serde(default)]
    bar: BarOptions,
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
}

const MAX_GAP: u16 = 500;

impl RawConfig {
    fn validate(self) -> Result<Config, String> {
        let layout = self.layout;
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
        if self.animations.duration_ms > 2000 {
            return Err("animations.duration-ms: must be at most 2000".into());
        }
        self.bar.validate()?;

        let rules = self
            .rules
            .into_iter()
            .enumerate()
            .map(|(i, rule)| rule.validate().map_err(|e| format!("rules[{i}]: {e}")))
            .collect::<Result<_, _>>()?;

        let raw_binds = match self.binds {
            Some(binds) => binds,
            None => toml::from_str::<RawConfig>(DEFAULT_TOML)
                .map_err(|e| e.to_string())?
                .binds
                .unwrap_or_default(),
        };
        let mut binds = Binds::new();
        for (keys, action) in &raw_binds {
            let combo = KeyCombo::parse(keys, self.mod_key).map_err(|e| format!("binds: {e}"))?;
            let action = action.parse().map_err(|e| format!("binds.\"{keys}\": {e}"))?;
            if binds.insert(combo, action).is_some() {
                return Err(format!("binds: `{combo}` is bound twice (once as `{keys}`)"));
            }
        }

        Ok(Config {
            layout,
            animations: self.animations,
            border: self.border,
            bar: self.bar,
            behavior: self.behavior,
            rules,
            binds,
            startup: self.startup,
        })
    }
}

impl RawRule {
    fn validate(self) -> Result<Rule, String> {
        if self.exe.is_none() && self.class.is_none() && self.title.is_none() {
            return Err("needs at least one of exe, class or title".into());
        }
        if let Some(n) = self.workspace.filter(|n| !(1..=MAX_WORKSPACE).contains(n)) {
            return Err(format!("workspace {n} is not between 1 and {MAX_WORKSPACE}"));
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
        assert_eq!(file.border.active, empty.border.active);
        assert_eq!(file.border.inactive, empty.border.inactive);
        assert_eq!(file.bar, empty.bar);
        assert_eq!(file.behavior.focus_follows_mouse, empty.behavior.focus_follows_mouse);
        assert_eq!(file.behavior.hide_method, empty.behavior.hide_method);
    }

    #[test]
    fn translucent_colors() {
        let c = Config::parse("[bar]\nbackground = '#0102037f'\nmodule-background = '#010203'");
        let bar = c.unwrap().bar;
        let color = Color { r: 1, g: 2, b: 3 };
        assert_eq!(bar.background, Rgba { color, alpha: 0x7f });
        assert_eq!(bar.module_background, Rgba { color, alpha: 0xff });
    }

    #[test]
    fn mod_key_applies_to_binds() {
        let c = Config::parse("mod = 'alt'\n[binds]\n'Mod+Left' = 'focus-left'").unwrap();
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
            ("[border]\nactive = 'red'", "red"),
            ("[border]\nactive = '#+12345'", "#+12345"),
            ("[bar]\nheight = 5", "bar.height"),
            ("[bar]\nfont-size = 40", "bar.font-size"),
            ("[bar]\nfont-size = nan", "bar.font-size"),
            ("[bar]\nleft = ['clock']", "Clock is listed twice"),
            ("[bar]\nleft = ['weather']", "weather"),
            ("[bar]\nbackground = '#11223'", "#11223"),
            ("[bar]\nbackground = '#1122334'", "#1122334"),
            ("[bar]\nbackground = '#112233+f'", "#112233+f"),
            ("[bar]\nbackground = '#112233é'", "#112233é"),
            ("[[rules]]\nmode = 'float'", "rules[0]"),
            ("[[rules]]\nexe = '('", "rules[0]"),
            ("[[rules]]\nexe = 'a'\nworkspace = 0", "workspace 0"),
            ("[binds]\n'Mod+A' = 'nope'", "nope"),
            ("[binds]\n'Mod+L' = 'focus-right'", "Win+L"),
            ("[binds]\n'Mod+A' = 'quit'\n'Super+A' = 'quit'", "bound twice"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(expected), "{text:?} gave {error:?}");
        }
    }
}
