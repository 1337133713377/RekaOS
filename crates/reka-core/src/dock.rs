//! The Dock: what is in it, and how it grows under the mouse.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::apps::{is_same, Running};
use crate::wm::MonitorInfo;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct DockOptions {
    pub enabled: bool,
    /// Of the icons, in logical pixels like every other length here.
    pub size: u16,
    /// Under the mouse.
    pub magnified_size: u16,
    /// Whether it hides until the mouse comes to the edge of the screen.
    pub autohide: bool,
}

impl Default for DockOptions {
    fn default() -> Self {
        Self { enabled: true, size: 50, magnified_size: 78, autohide: false }
    }
}

/// Between the glass and the edge of the screen.
pub const EDGE: f32 = 5.0;
/// Between the glass and the icons. The dots of the open applications are below them.
pub const PADDING: f32 = 6.0;
/// Between two icons, once their own margins are counted.
pub const GAP: f32 = 2.0;

impl DockOptions {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !(16..=128).contains(&self.size) {
            return Err(format!("dock.size: {} is not between 16 and 128", self.size));
        }
        if !(self.size..=256).contains(&self.magnified_size) {
            return Err(format!(
                "dock.magnified-size: {} is not between {} (dock.size) and 256",
                self.magnified_size, self.size
            ));
        }
        Ok(())
    }

    /// Height of the glass, in logical pixels.
    pub fn height(&self) -> f32 {
        f32::from(self.size) + 2.0 * PADDING + 3.0
    }

    /// Room that windows leave at the bottom of the screen, in physical pixels.
    pub fn thickness(&self, scale: f64) -> i32 {
        if self.enabled && !self.autohide {
            (f64::from(self.height() + EDGE) * scale).round() as i32
        } else {
            0
        }
    }

    /// Takes this room out of the work area. Does nothing if the system already did.
    pub fn reserve(&self, monitor: &mut MonitorInfo) {
        let thickness = self.thickness(monitor.scale);
        let work = &mut monitor.work;
        let bottom = work.bottom().min(monitor.bounds.bottom() - thickness);
        // On an absurdly small screen, overlapping the Dock beats having no room.
        if bottom - work.y >= thickness {
            work.h = bottom - work.y;
        }
    }
}

// ----- What is in it -----

/// An application that stays there even when it is closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    /// What has its windows, for the shell of the system. A `*` in it stands for anything: some
    /// programs move at each update.
    pub program: String,
    /// What to open, which has its icon too, if this is something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// What to call it, if it does not say it itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Pin {
    pub fn new(program: impl Into<String>) -> Self {
        Self { program: program.into(), target: None, name: None }
    }

    /// From a shortcut: its file, what it opens and with which arguments.
    pub fn from_shortcut(file: &str, target: &str, arguments: &str) -> Self {
        let name = file.rsplit(['\\', '/']).next().unwrap_or(file);
        let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned();
        let shortcut = Some(file.to_owned());
        // Those that open another program, which is next to them, in a directory of its own.
        let started = arguments.split_once("--processStart").map(|(_, rest)| {
            let rest = rest.trim_start_matches(['=', ' ']);
            let end = |c: char| c == '"' || c == ' ';
            rest.trim_start_matches('"').split(end).next().unwrap_or_default()
        });
        if let (Some(exe), Some((directory, _))) =
            (started.filter(|exe| !exe.is_empty()), target.rsplit_once('\\'))
        {
            let program = format!("{directory}\\*\\{exe}");
            return Self { program, target: shortcut, name: Some(name) };
        }
        // Arguments matter: for a page of the web in its own window, for example.
        let target_too = (!arguments.trim().is_empty()).then_some(shortcut).flatten();
        Self { program: target.to_owned(), target: target_too, name: None }
    }

    /// What the shell opens.
    pub fn target(&self) -> &str {
        self.target.as_deref().unwrap_or(&self.program)
    }

    /// Whether this is a program that runs.
    pub fn is(&self, program: &str) -> bool {
        let Some((start, end)) = self.program.split_once('*') else {
            return is_same(&self.program, program);
        };
        let (program, start, end) =
            (program.to_lowercase(), start.to_lowercase(), end.to_lowercase());
        program.len() >= start.len() + end.len()
            && program.starts_with(&start)
            && program.ends_with(&end)
    }
}

/// What the taskbar of Windows has, in order, from the settings where it is written: names of
/// shortcuts, and identifiers of the applications that have none.
pub fn taskbar_order(data: &[u8]) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    // Texts have two bytes for each letter, and start anywhere.
    for start in 0..2 {
        let units = data.get(start..).unwrap_or_default().chunks_exact(2);
        let units: Vec<u16> = units.map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let is_text = |unit: &u16| matches!(unit, 0x20..=0x7E | 0xA0..=0x17F);
        let mut at = 0;
        for run in units.chunk_by(|a, b| is_text(a) == is_text(b)) {
            if run.first().is_some_and(is_text) {
                let text = String::from_utf16_lossy(run);
                let text = text.rsplit('\\').next().unwrap_or_default().to_owned();
                if text.to_lowercase().ends_with(".lnk") || is_application(&text) {
                    found.push((start + 2 * at, text));
                }
            }
            at += run.len();
        }
    }
    found.sort();
    let mut names: Vec<String> = Vec::new();
    for (_, name) in found {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// `Publisher.Name_hash!Application`
fn is_application(text: &str) -> bool {
    let Some((package, name)) = text.split_once('!') else { return false };
    let Some((family, hash)) = package.rsplit_once('_') else { return false };
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    hash.len() == 13
        && hash.chars().all(|c| c.is_ascii_alphanumeric())
        && !family.is_empty()
        && !name.is_empty()
        && family.chars().chain(name.chars()).all(is_plain)
}

/// Before the name of what only exists here.
const OWN: &str = "reka:";
pub const APPS: &str = "reka:apps";
pub const DOWNLOADS: &str = "reka:downloads";
pub const TRASH: &str = "reka:trash";
pub const FULL_TRASH: &str = "reka:trash-full";

/// Something in the Dock.
#[derive(Clone, Debug, PartialEq)]
pub enum Tile {
    Separator,
    App {
        program: Arc<str>,
        /// What has its icon, and what to open.
        target: Arc<str>,
        /// If it does not say it itself.
        name: Option<String>,
        is_pinned: bool,
        app: Option<Running>,
    },
}

impl Tile {
    pub fn program(&self) -> Option<&Arc<str>> {
        match self {
            Self::App { program, .. } => Some(program),
            Self::Separator => None,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::App { app: Some(_), .. })
    }

    /// Whether this is an application, that can be pinned or not.
    pub fn is_program(&self) -> bool {
        self.program().is_some_and(|program| !program.starts_with(OWN))
    }
}

/// The applications that are pinned, then the others that are open, then the rest.
pub fn tiles(pins: &[Pin], running: &[Running], is_trash_full: bool) -> Vec<Tile> {
    let pinned = pins.iter().map(|pin| {
        let app = running.iter().find(|app| pin.is(&app.program)).cloned();
        Tile::App {
            program: app
                .as_ref()
                .map_or_else(|| pin.program.as_str().into(), |a| a.program.clone()),
            target: pin.target().into(),
            name: pin.name.clone(),
            is_pinned: true,
            app,
        }
    });
    let is_pinned = |app: &Running| pins.iter().any(|pin| pin.is(&app.program));
    let others: Vec<Tile> = running
        .iter()
        .filter(|app| !is_pinned(app))
        .map(|app| Tile::App {
            program: app.program.clone(),
            target: app.program.clone(),
            name: None,
            is_pinned: false,
            app: Some(app.clone()),
        })
        .collect();
    let own = |id: &str| Tile::App {
        program: id.into(),
        target: id.into(),
        name: None,
        is_pinned: true,
        app: None,
    };
    let trash = own(if is_trash_full { FULL_TRASH } else { TRASH });
    let mut tiles: Vec<Tile> = pinned.collect();
    if !tiles.is_empty() && !others.is_empty() {
        tiles.push(Tile::Separator);
    }
    tiles.extend(others);
    if !tiles.is_empty() {
        tiles.push(Tile::Separator);
    }
    tiles.extend([own(DOWNLOADS), trash]);
    tiles
}

/// Keeps a program in the Dock, or not. Returns whether something changed.
pub fn pin(pins: &mut Vec<Pin>, program: &str, keep: bool) -> bool {
    let known = pins.iter().position(|pin| pin.is(program) || is_same(&pin.program, program));
    match (known, keep) {
        (None, true) => pins.push(Pin::new(program)),
        (Some(index), false) => drop(pins.remove(index)),
        _ => return false,
    }
    true
}

/// Moves a pinned program to the place of another one. Returns whether something changed.
pub fn reorder(pins: &mut Vec<Pin>, program: &str, to: usize) -> bool {
    let is_it = |pin: &Pin| pin.is(program) || is_same(&pin.program, program);
    let Some(from) = pins.iter().position(is_it) else {
        return false;
    };
    let to = to.min(pins.len() - 1);
    let pin = pins.remove(from);
    pins.insert(to, pin);
    from != to
}

// ----- Magnification -----

/// Part of the length that a separator takes, compared to an icon.
const THIN: f32 = 0.24;
/// How far the mouse is felt, in icons.
const REACH: f32 = 2.6;

/// Where a tile is, in logical pixels from the left of the glass. Its side is also its height,
/// except for separators.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub w: f32,
}

/// The tiles, side by side.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub places: Vec<Place>,
    pub width: f32,
    /// Where the left of the glass is, from the middle of the Dock at rest.
    pub start: f32,
}

/// Places the tiles without any magnification.
pub fn rest(tiles: &[Tile], options: &DockOptions) -> Row {
    row(tiles, options, |_| 1.0)
}

fn row(tiles: &[Tile], options: &DockOptions, zoom: impl Fn(usize) -> f32) -> Row {
    let size = f32::from(options.size);
    let mut x = PADDING;
    let mut places = Vec::with_capacity(tiles.len());
    for (i, tile) in tiles.iter().enumerate() {
        let w = if *tile == Tile::Separator { size * THIN } else { size * zoom(i) };
        places.push(Place { x, w });
        x += w + GAP;
    }
    let width = x - GAP + PADDING;
    Row { places, width, start: -width / 2.0 }
}

/// Places the tiles while the mouse is over the Dock, `mouse` being its distance to the middle
/// of the Dock at rest, and `part` how much of the magnification there is, from 0 to 1.
///
/// What is under the mouse stays under it: the Dock grows on both sides of it.
pub fn magnify(tiles: &[Tile], options: &DockOptions, mouse: f32, part: f32) -> Row {
    let still = rest(tiles, options);
    let most = f32::from(options.magnified_size) / f32::from(options.size) - 1.0;
    let most = most * part.clamp(0.0, 1.0);
    if most <= 0.0 {
        return still;
    }
    let reach = REACH * (f32::from(options.size) + GAP);
    let at = mouse + still.width / 2.0;
    let zoom = |i: usize| {
        let Place { x, w } = still.places[i];
        let distance = ((x + w / 2.0 - at) / reach).clamp(-1.0, 1.0);
        // A smooth hill, flat at its ends.
        1.0 + most * (distance * std::f32::consts::FRAC_PI_2).cos().powi(2)
    };
    let mut large = row(tiles, options, zoom);
    // Where the point under the mouse went.
    let before = still.places.iter().rposition(|place| place.x <= at);
    let moved = before.map_or(at, |i| {
        let (old, new) = (still.places[i], large.places[i]);
        let inside = at - old.x;
        new.x + if inside < old.w { inside / old.w * new.w } else { inside - old.w + new.w }
    });
    large.start = mouse - moved;
    large
}

/// The room to keep on each side of the Dock for its magnification.
pub fn growth(options: &DockOptions) -> f32 {
    let most = f32::from(options.magnified_size) / f32::from(options.size) - 1.0;
    REACH * (f32::from(options.size) + GAP) * most + f32::from(options.magnified_size)
}

/// The tile at a distance from the middle of the Dock at rest. Between two of them, the closest
/// one.
pub fn tile_at(tiles: &[Tile], row: &Row, mouse: f32) -> Option<usize> {
    let x = mouse - row.start;
    if !(0.0..=row.width).contains(&x) {
        return None;
    }
    let distance = |place: &Place| (x - (place.x + place.w / 2.0)).abs() - place.w / 2.0;
    let is_icon = |i: usize| tiles.get(i).is_some_and(|tile| *tile != Tile::Separator);
    let near = row.places.iter().enumerate().filter(|(i, _)| is_icon(*i));
    let closest = near.min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))?;
    (distance(closest.1) <= PADDING).then_some(closest.0)
}

/// How high an icon jumps while its application opens, from 0 to 1, after so many seconds.
/// `None` once it is over.
pub fn bounce(seconds: f32) -> Option<f32> {
    /// Of one jump, in seconds, and how many of them there are at most.
    const JUMP: f32 = 0.62;
    const MOST: f32 = 14.0;
    if !(0.0..JUMP * MOST).contains(&seconds) {
        return None;
    }
    let part = (seconds / JUMP).fract() * 2.0 - 1.0;
    Some(1.0 - part * part)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::apps::OpenWindow;
    use crate::geometry::Rect;
    use crate::wm::WindowId;

    fn running(program: &str) -> Running {
        let window = OpenWindow {
            id: WindowId(1),
            title: program.into(),
            workspace: 1,
            focused: false,
            minimized: false,
            rank: 0,
        };
        Running { program: program.into(), windows: vec![window] }
    }

    fn names(tiles: &[Tile]) -> Vec<String> {
        let name = |tile: &Tile| match tile {
            Tile::Separator => "|".to_owned(),
            Tile::App { program, app, .. } => {
                format!("{program}{}", if app.is_some() { "*" } else { "" })
            }
        };
        tiles.iter().map(name).collect()
    }

    #[test]
    fn pinned_then_open_then_the_rest() {
        let pins = [Pin::new("a"), Pin::new("b")];
        let all = tiles(&pins, &[running("c"), running("B")], false);
        assert_eq!(names(&all), ["a", "B*", "|", "c*", "|", "reka:downloads", "reka:trash"]);
        assert!(all[0].is_program() && !all[6].is_program());
        let all = tiles(&pins, &[], true);
        assert_eq!(names(&all), ["a", "b", "|", "reka:downloads", "reka:trash-full"]);
        assert_eq!(names(&tiles(&[], &[], false)), ["reka:downloads", "reka:trash"]);
    }

    #[test]
    fn pins_change() {
        let mut pins = vec![Pin::new("a"), Pin::new("b"), Pin::new("c")];
        assert!(!pin(&mut pins, "A", true) && !pin(&mut pins, "d", false));
        assert!(pin(&mut pins, "d", true) && pin(&mut pins, "B", false));
        let names = |pins: &[Pin]| pins.iter().map(|pin| pin.program.clone()).collect::<String>();
        assert_eq!(names(&pins), "acd");
        assert!(reorder(&mut pins, "a", 1));
        assert_eq!(names(&pins), "cad");
        assert!(reorder(&mut pins, "c", 99) && !reorder(&mut pins, "z", 0));
        assert_eq!(names(&pins), "adc");
        let pin: Pin = serde_json::from_str(r#"{"program":"x","target":"x.lnk"}"#).unwrap();
        assert_eq!(pin.name, None);
        assert_eq!((pin.target(), Pin::new("x").target()), ("x.lnk", "x"));
        assert_eq!(serde_json::to_string(&Pin::new("x")).unwrap(), r#"{"program":"x"}"#);
    }

    #[test]
    fn shortcuts_become_pins() {
        let pin = Pin::from_shortcut;
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(pin(r"C:\x\Google Chrome.lnk", chrome, ""), Pin::new(chrome));
        let app = pin(r"C:\x\Mail.lnk", chrome, "--app-id=abc");
        assert_eq!((app.program.as_str(), app.target()), (chrome, r"C:\x\Mail.lnk"));

        let discord = pin(
            r"C:\x\Discord.lnk",
            r"C:\Users\A\AppData\Local\Discord\Update.exe",
            "--processStart Discord.exe",
        );
        assert_eq!(discord.name.as_deref(), Some("Discord"));
        assert!(discord.is(r"c:\users\a\appdata\local\discord\app-1.0.9\Discord.exe"));
        assert!(!discord.is(r"C:\Users\A\AppData\Local\Discord\Update.exe"));
        assert!(!discord.is(r"C:\Users\A\AppData\Local\Other\app-1.0.9\Discord.exe"));
        let quoted = pin("a.lnk", r"C:\a\Update.exe", r#"--processStart="Slack.exe" --x"#);
        assert_eq!(quoted.program, r"C:\a\*\Slack.exe");
        // The icon and the windows are those of the program that runs.
        let running = running(r"C:\a\app-2\slack.exe");
        let tiles = tiles(&[quoted], &[running], false);
        assert_eq!(names(&tiles)[0], r"C:\a\app-2\slack.exe*");
    }

    #[test]
    fn the_taskbar_is_understood() {
        let mut data = vec![1u8, 0, 0xFF];
        let mut write = |text: &str, between: &[u8]| {
            data.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            data.extend(between);
        };
        write("Explorateur de fichiers.lnk", &[0, 0, 7]);
        write("Microsoft.WindowsStore_8wekyb3d8bbwe!App", &[0, 0]);
        write("Not_one!App", &[0, 0, 1]);
        write(r"C:\Users\é\Google Chrome.lnk", &[0, 0]);
        write("Explorateur de fichiers.lnk", &[0]);
        let store = "Microsoft.WindowsStore_8wekyb3d8bbwe!App";
        let expected = ["Explorateur de fichiers.lnk", store, "Google Chrome.lnk"];
        assert_eq!(taskbar_order(&data), expected);
        assert!(taskbar_order(&[]).is_empty() && taskbar_order(&[1]).is_empty());
    }

    #[test]
    fn it_takes_its_room_once() {
        let options = DockOptions::default();
        let bounds = Rect::new(0, 0, 1920, 1080);
        let mut monitor =
            MonitorInfo { id: "A".into(), bounds, work: bounds, scale: 1.0, primary: true };
        options.reserve(&mut monitor);
        assert_eq!(monitor.work, Rect::new(0, 0, 1920, 1080 - options.thickness(1.0)));
        options.reserve(&mut monitor);
        assert_eq!(monitor.work.h, 1080 - options.thickness(1.0));
        for options in [
            DockOptions { autohide: true, ..options.clone() },
            DockOptions { enabled: false, ..options },
        ] {
            assert_eq!(options.thickness(2.0), 0);
        }
    }

    #[test]
    fn icons_jump() {
        assert_eq!(bounce(0.0), Some(0.0));
        assert!(bounce(0.31).unwrap() > 0.99);
        assert_eq!((bounce(-1.0), bounce(60.0)), (None, None));
    }

    proptest! {
        #[test]
        fn icons_grow_under_the_mouse(count in 1usize..25, at in 0.0f32..1.0, part in 0.0f32..1.0) {
            let options = DockOptions::default();
            let pins: Vec<Pin> = (0..count).map(|n| Pin::new(n.to_string())).collect();
            let tiles = tiles(&pins, &[], false);
            let still = rest(&tiles, &options);
            let mouse = (at - 0.5) * still.width;
            let large = magnify(&tiles, &options, mouse, part);
            prop_assert!(large.width >= still.width);
            for (i, (a, b)) in still.places.iter().zip(&large.places).enumerate() {
                prop_assert!(b.w >= a.w - 0.001 && b.w <= f32::from(options.magnified_size) + 0.001);
                if i > 0 {
                    let before = large.places[i - 1];
                    prop_assert!((b.x - before.x - before.w - GAP).abs() < 0.01);
                }
            }
            prop_assert_eq!(tile_at(&tiles, &still, mouse), tile_at(&tiles, &large, mouse));
            prop_assert!(still.start - large.start <= growth(&options));
            let right = |row: &Row| row.start + row.width;
            prop_assert!(right(&large) - right(&still) <= growth(&options));
            // No jump: a small move of the mouse changes little.
            let next = magnify(&tiles, &options, mouse + 1.0, part);
            for (a, b) in large.places.iter().zip(&next.places) {
                prop_assert!((a.w - b.w).abs() < 1.5 && (a.x - b.x).abs() < 6.0);
            }
        }

        #[test]
        fn every_icon_can_be_clicked(count in 0usize..25) {
            let options = DockOptions::default();
            let pins: Vec<Pin> = (0..count).map(|n| Pin::new(n.to_string())).collect();
            let tiles = tiles(&pins, &[], false);
            let row = rest(&tiles, &options);
            for (i, place) in row.places.iter().enumerate() {
                let found = tile_at(&tiles, &row, row.start + place.x + place.w / 2.0);
                if tiles[i] == Tile::Separator {
                    prop_assert!(found != Some(i));
                } else {
                    prop_assert_eq!(found, Some(i));
                }
            }
            prop_assert_eq!(tile_at(&tiles, &row, row.start - 1.0), None);
            prop_assert_eq!(tile_at(&tiles, &row, row.start + row.width + 1.0), None);
        }
    }
}
