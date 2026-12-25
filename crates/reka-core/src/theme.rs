//! Color themes, for everything that Reka draws.

use std::fmt;
use std::str::FromStr;

use serde::Serialize;

use crate::config::Color;
use crate::geometry::Direction;
use crate::tints::Tints;

/// The colors that everything else derives from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Palette {
    /// Behind the boxes: the background of the bar, and of the panels.
    pub base: Color,
    /// Boxes, on which texts are written.
    pub surface: Color,
    /// Separators, selections, and the border of the inactive windows.
    pub overlay: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    /// The other end of the gradients that start with the accent.
    pub accent2: Color,
    pub warning: Color,
}

impl Palette {
    pub fn is_light(&self) -> bool {
        luminance(self.surface) > luminance(self.text)
    }
}

/// What some themes depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Around {
    /// The colors of the wallpaper, if they are known.
    pub tints: Option<Tints>,
    /// Whether applications are light, according to the settings of the system.
    pub is_light: bool,
}

/// Another name of the theme that was the default one before version 4 of the configuration.
pub const ALIAS_OF_OLD_THEME: &str = "catppuccin";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// Light or dark, like applications.
    #[default]
    Macos,
    MacosLight,
    MacosDark,
    CatppuccinMocha,
    CatppuccinMacchiato,
    CatppuccinFrappe,
    CatppuccinLatte,
    Dracula,
    Everforest,
    Gruvbox,
    GruvboxLight,
    Kanagawa,
    Nord,
    Oled,
    OneDark,
    RosePine,
    RosePineDawn,
    Solarized,
    TokyoNight,
    /// From the colors of the wallpaper.
    Wallpaper,
    WallpaperLight,
}

impl Theme {
    pub const ALL: [Self; 21] = [
        Self::Macos,
        Self::MacosLight,
        Self::MacosDark,
        Self::CatppuccinMocha,
        Self::CatppuccinMacchiato,
        Self::CatppuccinFrappe,
        Self::CatppuccinLatte,
        Self::Dracula,
        Self::Everforest,
        Self::Gruvbox,
        Self::GruvboxLight,
        Self::Kanagawa,
        Self::Nord,
        Self::Oled,
        Self::OneDark,
        Self::RosePine,
        Self::RosePineDawn,
        Self::Solarized,
        Self::TokyoNight,
        Self::Wallpaper,
        Self::WallpaperLight,
    ];

    pub const fn is_from_wallpaper(self) -> bool {
        matches!(self, Self::Wallpaper | Self::WallpaperLight)
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|theme| *theme == self).unwrap_or(0)
    }

    /// The one that comes so many places later, in a circle.
    pub fn plus(self, by: isize) -> Self {
        let place = self.index() as isize + by;
        Self::ALL[place.rem_euclid(Self::ALL.len() as isize) as usize]
    }

    /// The next one in a direction, once they are all arranged in lines.
    pub fn towards(self, dir: Direction, columns: usize) -> Self {
        let index = self.index();
        let next = match dir {
            Direction::Left => return self.plus(-1),
            Direction::Right => return self.plus(1),
            Direction::Up => index.checked_sub(columns),
            Direction::Down => Some(index + columns),
        };
        next.and_then(|index| Self::ALL.get(index)).copied().unwrap_or(self)
    }

    /// How to call it, for people.
    pub fn label(self) -> String {
        match self {
            Self::Macos => "Automatique".into(),
            Self::MacosLight => "Clair".into(),
            Self::MacosDark => "Sombre".into(),
            Self::Wallpaper => "Fond d’écran".into(),
            Self::WallpaperLight => "Fond d’écran clair".into(),
            _ => {
                let name = self.to_string();
                let words = name.split('-').map(|word| {
                    let (first, rest) = word.split_at(1);
                    first.to_uppercase() + rest
                });
                words.collect::<Vec<_>>().join(" ")
            }
        }
    }

    /// Its colors, given what is around.
    pub fn colors(self, around: &Around) -> Palette {
        match around.tints {
            Some(tints) if self.is_from_wallpaper() => tints.palette(self == Self::WallpaperLight),
            _ if self == Self::Macos && around.is_light => Self::MacosLight.palette(),
            _ => self.palette(),
        }
    }

    /// Those that depend on something look like others until it is known.
    pub const fn palette(self) -> Palette {
        // In the order of the fields.
        let colors = match self {
            Self::MacosLight => {
                [0xececec, 0xffffff, 0xd4d4d8, 0x1d1d1f, 0x6e6e73, 0x007aff, 0x5856d6, 0xd70015]
            }
            Self::Macos | Self::MacosDark => {
                [0x1c1c1e, 0x2a2a2c, 0x545458, 0xf5f5f7, 0xa1a1a6, 0x0a84ff, 0xbf5af2, 0xff6961]
            }
            Self::CatppuccinMocha | Self::Wallpaper => {
                [0x11111b, 0x1e1e2e, 0x45475a, 0xcdd6f4, 0x9399b2, 0x89b4fa, 0xcba6f7, 0xf38ba8]
            }
            Self::CatppuccinMacchiato => {
                [0x181926, 0x24273a, 0x494d64, 0xcad3f5, 0x939ab7, 0x8aadf4, 0xc6a0f6, 0xed8796]
            }
            Self::CatppuccinFrappe => {
                [0x232634, 0x303446, 0x51576d, 0xc6d0f5, 0x949cbb, 0x8caaee, 0xca9ee6, 0xe78284]
            }
            Self::CatppuccinLatte | Self::WallpaperLight => {
                [0xdce0e8, 0xeff1f5, 0xbcc0cc, 0x4c4f69, 0x6c6f85, 0x1e66f5, 0x8839ef, 0xd20f39]
            }
            Self::Dracula => {
                [0x191a21, 0x282a36, 0x44475a, 0xf8f8f2, 0x9ba6cd, 0xbd93f9, 0xff79c6, 0xff5555]
            }
            Self::Everforest => {
                [0x232a2e, 0x2d353b, 0x475258, 0xd3c6aa, 0x9da9a0, 0xa7c080, 0x7fbbb3, 0xe67e80]
            }
            Self::Gruvbox => {
                [0x1d2021, 0x282828, 0x504945, 0xebdbb2, 0xa89984, 0xfabd2f, 0xfe8019, 0xfb4934]
            }
            Self::GruvboxLight => {
                [0xf2e5bc, 0xfbf1c7, 0xd5c4a1, 0x3c3836, 0x7c6f64, 0xaf3a03, 0xb57614, 0x9d0006]
            }
            Self::Kanagawa => {
                [0x16161d, 0x1f1f28, 0x54546d, 0xdcd7ba, 0x9a9680, 0x7e9cd8, 0x957fb8, 0xe46876]
            }
            Self::Nord => {
                [0x242933, 0x2e3440, 0x4c566a, 0xe5e9f0, 0x9da7ba, 0x88c0d0, 0xb48ead, 0xd57780]
            }
            Self::Oled => {
                [0x000000, 0x0c0c0c, 0x333333, 0xf2f2f2, 0x9a9a9a, 0xffffff, 0x7d7d7d, 0xff6b6b]
            }
            Self::OneDark => {
                [0x21252b, 0x282c34, 0x4b5263, 0xc8ccd4, 0x8b92a0, 0x61afef, 0xc678dd, 0xe06c75]
            }
            Self::RosePine => {
                [0x191724, 0x1f1d2e, 0x403d52, 0xe0def4, 0x908caa, 0xc4a7e7, 0xebbcba, 0xeb6f92]
            }
            Self::RosePineDawn => {
                [0xf2e9e1, 0xfffaf3, 0xdfdad9, 0x575279, 0x797593, 0x907aa9, 0xd7827e, 0xb4637a]
            }
            Self::Solarized => {
                [0x00212b, 0x073642, 0x35555e, 0xeee8d5, 0x93a1a1, 0x4ba3e3, 0x2aa198, 0xef6b61]
            }
            Self::TokyoNight => {
                [0x16161e, 0x1a1b26, 0x414868, 0xc0caf5, 0x8a93bd, 0x7aa2f7, 0xbb9af7, 0xf7768e]
            }
        };
        let [base, surface, overlay, text, muted, accent, accent2, warning] = colors;
        Palette {
            base: rgb(base),
            surface: rgb(surface),
            overlay: rgb(overlay),
            text: rgb(text),
            muted: rgb(muted),
            accent: rgb(accent),
            accent2: rgb(accent2),
            warning: rgb(warning),
        }
    }
}

impl fmt::Display for Theme {
    /// As written in the configuration.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, c) in format!("{self:?}").char_indices() {
            if i > 0 && c.is_ascii_uppercase() {
                f.write_str("-")?;
            }
            write!(f, "{}", c.to_ascii_lowercase())?;
        }
        Ok(())
    }
}

impl FromStr for Theme {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        if name == ALIAS_OF_OLD_THEME {
            return Ok(Self::CatppuccinMocha);
        }
        let found = Self::ALL.into_iter().find(|theme| theme.to_string() == name);
        found.ok_or_else(|| {
            let names = Self::ALL.map(|theme| theme.to_string()).join(", ");
            format!("unknown theme `{name}`, expected one of: {names}")
        })
    }
}

impl Default for Palette {
    fn default() -> Self {
        Theme::default().palette()
    }
}

const fn rgb(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    Color { r, g, b }
}

/// Relative luminance, from 0 (black) to 1 (white), as defined by the WCAG.
fn luminance(c: Color) -> f64 {
    let linear = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// From 1 (same luminance) to 21 (black on white). Texts need at least 4.5.
pub fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Whichever of the two colors is easier to read on the background.
pub fn readable(on: Color, first: Color, second: Color) -> Color {
    if contrast(on, first) >= contrast(on, second) {
        first
    } else {
        second
    }
}

/// The color, or the closest one that stands out enough from the background.
pub fn legible(color: Color, on: Color, least: f64) -> Color {
    let end = readable(on, rgb(0), rgb(0xffffff));
    let mix = |step: u16| {
        let part =
            |from: u8, to: u8| ((u16::from(from) * (20 - step) + u16::from(to) * step) / 20) as u8;
        Color { r: part(color.r, end.r), g: part(color.g, end.g), b: part(color.b, end.b) }
    };
    (0..=20).map(mix).find(|c| contrast(on, *c) >= least).unwrap_or(end)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::{Config, DEFAULT_TOML};

    pub fn check_readable(name: &str, p: &Palette) {
        let check = |what: &str, a, b, least: f64| {
            let ratio = contrast(a, b);
            assert!(ratio >= least, "{name}: {what} has a contrast of {ratio:.2} in {p:?}");
        };
        check("text", p.text, p.surface, 4.5);
        check("text on the base", p.text, p.base, 4.5);
        check("text on a selection", p.text, p.overlay, 3.0);
        check("muted text", p.muted, p.surface, 4.0);
        check("warning", p.warning, p.surface, 4.0);
        check("accent", p.accent, p.surface, 3.0);
        let on_accent = readable(p.accent, p.surface, p.text);
        check("text on the accent", on_accent, p.accent, 3.5);
    }

    #[test]
    fn known_contrasts() {
        let (black, white) = (rgb(0), rgb(0xffffff));
        assert!((contrast(black, white) - 21.0).abs() < 1e-9);
        assert_eq!(contrast(white, white), 1.0);
        assert!((contrast(rgb(0x777777), white) - 4.48).abs() < 0.01);
        assert_eq!(readable(rgb(0x89b4fa), white, black), black);
    }

    #[test]
    fn legible_colors() {
        for theme in Theme::ALL {
            let on = theme.palette().surface;
            for color in [0, 0xffffff, 0x808080, 0xff0000, 0x0000ff, 0xffff00].map(rgb) {
                let fixed = legible(color, on, 3.0);
                assert!(contrast(on, fixed) >= 3.0, "{theme:?}: {color:?}");
                assert!(contrast(on, color) < 3.0 || fixed == color);
            }
        }
    }

    #[test]
    fn every_theme_is_readable() {
        for theme in Theme::ALL {
            check_readable(&theme.label(), &theme.palette());
        }
        assert_eq!(Theme::RosePineDawn.label(), "Rose Pine Dawn");
        assert!(Theme::MacosLight.palette().is_light() && !Theme::MacosDark.palette().is_light());
    }

    #[test]
    fn some_themes_depend_on_what_is_around() {
        let light = Around { is_light: true, tints: None };
        assert_eq!(Theme::Macos.colors(&light), Theme::MacosLight.palette());
        assert_eq!(Theme::Macos.colors(&Around::default()), Theme::MacosDark.palette());
        assert_eq!(Theme::MacosDark.colors(&light), Theme::MacosDark.palette());
        assert_eq!(Theme::Nord.colors(&light), Theme::Nord.palette());
    }

    #[test]
    fn every_theme_is_listed_once() {
        for (i, theme) in Theme::ALL.iter().enumerate() {
            assert!(!Theme::ALL[..i].contains(theme), "{theme:?}");
            // Under the name that the configuration understands, and documented there.
            let config = Config::parse(&format!("version = 4\ntheme = '{theme}'")).unwrap();
            assert_eq!(config.theme, theme.palette());
            assert!(DEFAULT_TOML.contains(&format!("\"{theme}\"")), "{theme}");
            assert_eq!(theme.to_string().parse(), Ok(*theme));
        }
    }

    #[test]
    fn going_from_one_to_the_next() {
        let (first, last) = (Theme::ALL[0], Theme::ALL[Theme::ALL.len() - 1]);
        assert_eq!((first.plus(-1), last.plus(1)), (last, first));
        assert_eq!(first.plus(7), Theme::ALL[7]);
        let go = |from: usize, dir| Theme::ALL[from].towards(dir, 5).index();
        use Direction::*;
        assert_eq!([Left, Right, Up, Down].map(|dir| go(6, dir)), [5, 7, 1, 11]);
        // The last line is shorter.
        assert_eq!([Up, Down].map(|dir| go(3, dir)), [3, 8]);
        assert_eq!([Down, Right].map(|dir| go(20, dir)), [20, 0]);
        assert_eq!(go(17, Down), 17);
    }
}
