//! The cheat sheet: every key binding, sorted, grouped and named for humans.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::action::Power::{Lock, Restart, ShutDown, SignOut, Sleep};
use crate::action::{split_command, Action, MAX_WORKSPACE};
use crate::geometry::Direction;
use crate::keys::{is_wheel, Binds, KeyCombo, Mods, WHEEL_DOWN, WHEEL_LEFT, WHEEL_RIGHT, WHEEL_UP};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Keys to press together.
    pub keys: Vec<String>,
    pub label: String,
}

/// Actions that go together, with the name of the whole.
struct Family {
    section: usize,
    actions: Vec<Action>,
    label: String,
}

const SECTIONS: [&str; 6] =
    ["Programmes", "Fenêtres", "Focus", "Tailles et disposition", "Workspaces", "Reka"];
const PROGRAMS: usize = 0;
const WINDOWS: usize = 1;
const FOCUS: usize = 2;
const SIZES: usize = 3;
const WORKSPACES: usize = 4;
const REKA: usize = 5;

/// Every binding, as rows of a few sections. `character` gives what a punctuation key
/// types on the current keyboard.
pub fn sheet(binds: &Binds, character: &dyn Fn(u8) -> Option<char>) -> Vec<Section> {
    let mut left: BTreeMap<String, (KeyCombo, &Action)> =
        binds.iter().map(|(combo, action)| (combo.to_string(), (*combo, action))).collect();
    let mut sections = SECTIONS.map(|title| Section { title, rows: Vec::new() });

    for family in families(binds) {
        // Several keys may do the same thing: the first ones together, then the second...
        let mut layers: BTreeMap<(Mods, usize), Vec<KeyCombo>> = BTreeMap::new();
        for action in &family.actions {
            let mut seen: BTreeMap<Mods, usize> = BTreeMap::new();
            let mut combos: Vec<KeyCombo> =
                left.values().filter(|(_, a)| *a == action).map(|(combo, _)| *combo).collect();
            combos.sort_by_key(|combo| (!is_arrow(combo.vk), combo.vk));
            for combo in combos {
                left.remove(&combo.to_string());
                let layer = seen.entry(combo.mods).or_default();
                layers.entry((combo.mods, *layer)).or_default().push(combo);
                *layer += 1;
            }
        }
        for ((mods, _), combos) in layers {
            let mut keys = names(mods);
            keys.push(merge(&combos, character));
            sections[family.section].rows.push(Row { keys, label: family.label.clone() });
        }
    }
    sections.into_iter().filter(|s| !s.rows.is_empty()).collect()
}

fn families(binds: &Binds) -> Vec<Family> {
    use Action::*;
    let one = |section, action: Action| Family {
        section,
        label: capitalized(action.description()),
        actions: vec![action],
    };
    let many = |section, actions: Vec<Action>, label: &str| Family {
        section,
        actions,
        label: label.to_owned(),
    };
    let directions = |make: fn(Direction) -> Action| Direction::ALL.map(make).to_vec();
    let numbers = |make: fn(u8) -> Action| (1..=MAX_WORKSPACE).map(make).collect::<Vec<_>>();

    let mut list = Vec::new();
    // Free parameters: only what is there.
    let mut commands: Vec<&String> =
        binds.values().filter_map(|a| if let Spawn(c) = a { Some(c) } else { None }).collect();
    commands.sort();
    commands.dedup();
    list.extend(binds.values().filter_map(|action| {
        let SetTheme(theme) = action else { return None };
        let label = format!("Thème {}", theme.label());
        Some(Family { section: REKA, actions: vec![action.clone()], label })
    }));
    list.extend(commands.into_iter().map(|command| Family {
        section: PROGRAMS,
        actions: vec![Spawn(command.clone())],
        label: format!("Ouvrir {}", program_name(command)),
    }));
    let mut resizes: Vec<&Action> =
        binds.values().filter(|a| matches!(a, ResizeWidth(_) | ResizeHeight(_))).collect();
    // Left, right, up, down.
    resizes.sort_by(|a, b| {
        let key = |action: &Action| match action {
            ResizeWidth(by) => (0, *by),
            ResizeHeight(by) => (1, *by),
            _ => (2, 0.0),
        };
        let ((kind_a, by_a), (kind_b, by_b)) = (key(a), key(b));
        kind_a.cmp(&kind_b).then(by_a.total_cmp(&by_b))
    });
    let resizes = resizes.into_iter().cloned().collect();
    let windows = binds.values().filter(|a| matches!(a, FocusWindow(_))).cloned().collect();

    list.extend([
        one(WINDOWS, CloseWindow),
        one(WINDOWS, MinimizeWindow),
        one(WINDOWS, HideApp),
        one(WINDOWS, HideOthers),
        one(WINDOWS, ShowAll),
        one(WINDOWS, QuitApp),
        many(WINDOWS, directions(Move), "Déplacer"),
        many(WINDOWS, vec![ConsumeOrExpelLeft, ConsumeOrExpelRight], "Empiler, ou désempiler"),
        one(WINDOWS, ToggleFloating),
        one(WINDOWS, ToggleFullscreen),
        many(WINDOWS, vec![MouseMove], "Déplacer la fenêtre sous la souris"),
        many(WINDOWS, vec![MouseResize], "La redimensionner"),
        many(WINDOWS, directions(MoveToMonitor), "Envoyer sur un autre écran"),
        many(FOCUS, vec![SwitchApp, SwitchAppBack], "Changer d'application"),
        many(FOCUS, directions(Focus), "Changer de fenêtre"),
        many(FOCUS, vec![FocusColumnFirst, FocusColumnLast], "Première, dernière colonne"),
        many(FOCUS, windows, "Aller à une fenêtre précise"),
        one(FOCUS, SwitchFocusFloating),
        one(FOCUS, FocusWindowLast),
        many(FOCUS, directions(FocusMonitor), "Changer d'écran"),
        many(SIZES, resizes, "Redimensionner"),
        one(SIZES, CycleWidth),
        one(SIZES, MaximizeColumn),
        one(SIZES, ExpandColumn),
        one(SIZES, CenterWindow),
        one(SIZES, ResetSizes),
        one(SIZES, ToggleLayout),
        many(SIZES, vec![SetLayout(crate::LayoutKind::Scrolling)], "Disposition scrolling"),
        many(SIZES, vec![SetLayout(crate::LayoutKind::Dwindle)], "Disposition dwindle"),
        many(SIZES, vec![SetLayout(crate::LayoutKind::Master)], "Disposition master"),
        one(SIZES, ToggleSplit),
        many(WORKSPACES, numbers(FocusWorkspace), "Aller au workspace"),
        many(WORKSPACES, numbers(MoveToWorkspace), "Y envoyer la fenêtre"),
        many(WORKSPACES, numbers(MoveToWorkspaceSilent), "L'envoyer sans la suivre"),
        many(WORKSPACES, vec![FocusWorkspacePrev, FocusWorkspaceNext], "Précédent, suivant"),
        one(WORKSPACES, FocusWorkspaceLast),
        many(WORKSPACES, vec![ToggleScratchpad], "Afficher ou masquer le scratchpad"),
        many(WORKSPACES, vec![MoveToScratchpad], "Y ranger la fenêtre, ou l'en sortir"),
        many(WORKSPACES, directions(MoveWorkspaceToMonitor), "Envoyer sur un autre écran"),
        one(PROGRAMS, ShowLauncher),
        one(PROGRAMS, ShowLaunchpad),
        one(WORKSPACES, ShowOverview),
        one(REKA, ShowBinds),
        one(REKA, ShowControls),
        one(REKA, ShowPlayer),
        one(REKA, ShowMixer),
        many(REKA, vec![VolumeDown, VolumeUp], "Baisser, monter le son"),
        one(REKA, ToggleMute),
        one(REKA, ShowCalendar),
        one(REKA, ShowThemes),
        one(REKA, ToggleAppearance),
        one(REKA, ToggleBar),
        one(REKA, ToggleDock),
        one(REKA, ToggleTaskbar),
        one(REKA, OpenConfig),
        one(REKA, ReloadConfig),
        one(REKA, ToggleBinds),
        one(REKA, ShowPowerMenu),
        one(REKA, ToggleAwake),
        one(REKA, Power(Lock)),
        one(REKA, Power(Sleep)),
        one(REKA, Power(SignOut)),
        one(REKA, Power(Restart)),
        one(REKA, Power(ShutDown)),
        one(REKA, Quit),
    ]);
    list
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

/// What people call the program of a command line.
fn program_name(command: &str) -> String {
    let (program, _) = split_command(command);
    let file = program.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(program);
    let stem = file.strip_suffix(".exe").unwrap_or(file);
    match stem.to_ascii_lowercase().as_str() {
        "wt" => "le terminal".into(),
        "cmd" => "l'invite de commandes".into(),
        "explorer" => "l'explorateur de fichiers".into(),
        "taskmgr" => "le gestionnaire des tâches".into(),
        "msedge" => "Edge".into(),
        "chrome" | "firefox" | "discord" | "spotify" | "code" => capitalized(stem),
        _ => stem.to_owned(),
    }
}

/// The keys that run an action, such as `⇧⌘E`.
pub fn shortcut(
    binds: &Binds,
    action: &Action,
    character: &dyn Fn(u8) -> Option<char>,
) -> Option<String> {
    let combos = binds.iter().filter(|(_, a)| *a == action).map(|(combo, _)| combo);
    combos
        .min_by_key(|combo| (combo.is_mouse(), combo.mods, combo.vk))
        .map(|combo| short(*combo, character))
}

/// A combination, as menus show it. The sign of each modifier is explained in the cheat sheet.
pub fn short(KeyCombo { mods, vk }: KeyCombo, character: &dyn Fn(u8) -> Option<char>) -> String {
    let signs = [(mods.ctrl, '⌃'), (mods.alt, '⌥'), (mods.shift, '⇧'), (mods.logo, '⌘')];
    let mut text: String = signs.iter().filter(|(on, _)| *on).map(|(_, sign)| *sign).collect();
    let key = match vk {
        0x08 => "⌫",
        0x09 => "⇥",
        0x0D => "↩",
        0x1B => "⎋",
        0x24 => "↖",
        0x23 => "↘",
        0x2E => "⌦",
        0x6B => "+",
        0x6D => "−",
        _ => &key_name(vk, character),
    };
    text.push_str(key);
    text
}

// ----- Names of the keys -----

fn names(mods: Mods) -> Vec<String> {
    let all = [(mods.logo, "Win"), (mods.ctrl, "Ctrl"), (mods.alt, "Alt"), (mods.shift, "Maj")];
    all.into_iter().filter(|(on, _)| *on).map(|(_, name)| name.to_owned()).collect()
}

const fn is_arrow(vk: u8) -> bool {
    matches!(vk, 0x25..=0x28)
}

/// One name for keys that do similar things.
fn merge(combos: &[KeyCombo], character: &dyn Fn(u8) -> Option<char>) -> String {
    let name = |combo: &KeyCombo| key_name(combo.vk, character);
    if combos.len() == 4 && combos.iter().all(|c| is_arrow(c.vk)) {
        return "Flèches".into();
    }
    if combos.len() > 1 && combos.iter().all(|c| is_wheel(c.vk)) {
        return "Molette".into();
    }
    match combos {
        [] => String::new(),
        [first, .., last] if combos.len() > 4 => format!("{} … {}", name(first), name(last)),
        _ => combos.iter().map(name).collect::<Vec<_>>().join(" / "),
    }
}

/// What is written on the key.
fn key_name(vk: u8, character: &dyn Fn(u8) -> Option<char>) -> String {
    let name = match vk {
        0x01 => "Clic gauche",
        0x02 => "Clic droit",
        0x04 => "Clic molette",
        0x05 => "Bouton précédent",
        0x06 => "Bouton suivant",
        WHEEL_UP => "Molette ↑",
        WHEEL_DOWN => "Molette ↓",
        WHEEL_LEFT => "Molette ←",
        WHEEL_RIGHT => "Molette →",
        0x08 => "Retour arrière",
        0x09 => "Tab",
        0x0D => "Entrée",
        0x13 => "Pause",
        0x1B => "Échap",
        0x20 => "Espace",
        0x21 => "Page préc.",
        0x22 => "Page suiv.",
        0x23 => "Fin",
        0x24 => "Début",
        0x25 => "←",
        0x26 => "↑",
        0x27 => "→",
        0x28 => "↓",
        0x2C => "Impr. écran",
        0x2D => "Inser",
        0x2E => "Suppr",
        0x5D => "Menu",
        0x6A => "Pavé ×",
        0x6B => "Pavé +",
        0x6D => "Pavé −",
        0x6E => "Pavé .",
        0x6F => "Pavé ÷",
        0xAD => "Muet",
        0xAE => "Volume −",
        0xAF => "Volume +",
        0xB0 => "Piste suivante",
        0xB1 => "Piste précédente",
        0xB2 => "Arrêt",
        0xB3 => "Lecture",
        0x60..=0x69 => return format!("Pavé {}", vk - 0x60),
        0x70..=0x87 => return format!("F{}", vk - 0x6F),
        _ if vk.is_ascii_alphanumeric() => return char::from(vk).to_string(),
        _ => {
            let typed = character(vk).filter(|c| !c.is_control() && !c.is_whitespace());
            return typed.map_or_else(
                || KeyCombo { mods: Mods::default(), vk }.to_string(),
                |c| c.to_uppercase().to_string(),
            );
        }
    };
    name.to_owned()
}

// ----- Layout -----

/// Splits a list of heights into at most `count` columns, in order, so that the highest
/// one is as low as possible.
pub fn columns(heights: &[f32], count: usize) -> Vec<Range<usize>> {
    let count = count.clamp(1, heights.len().max(1));
    // Few enough sections to try every height that a column can have.
    let mut limits: Vec<f32> = (0..heights.len())
        .flat_map(|start| {
            let mut sum = 0.0;
            heights[start..].iter().map(move |h| {
                sum += h;
                sum
            })
        })
        .collect();
    limits.sort_by(f32::total_cmp);
    let split = |limit: f32| {
        let (mut columns, mut start, mut sum) = (Vec::new(), 0, 0.0);
        for (i, h) in heights.iter().enumerate() {
            if i > start && sum + h > limit {
                columns.push(start..i);
                (start, sum) = (i, 0.0);
            }
            sum += h;
        }
        columns.push(start..heights.len());
        columns
    };
    let fits = |columns: &Vec<Range<usize>>| columns.len() <= count;
    limits.into_iter().map(split).find(fits).unwrap_or_else(|| std::iter::once(0..0).collect())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::keys::ModKey;
    use crate::Config;

    fn rows(binds: &Binds) -> Vec<(String, String)> {
        let typed = |vk| (vk == 0xBF).then_some(':');
        sheet(binds, &typed)
            .into_iter()
            .flat_map(|s| s.rows)
            .map(|row| (row.keys.join("+"), row.label))
            .collect()
    }

    fn binds(list: &[(&str, &str)]) -> Binds {
        let parse = |(keys, action): &(&str, &str)| {
            (KeyCombo::parse(keys, ModKey::Super).unwrap(), action.parse().unwrap())
        };
        list.iter().map(parse).collect()
    }

    #[test]
    fn default_bindings_are_all_there_and_short() {
        let config = Config::default();
        let sections = sheet(&config.binds, &|_| None);
        assert_eq!(sections.iter().map(|s| s.title).collect::<Vec<_>>(), SECTIONS);
        let rows = rows(&config.binds);
        let has = |keys: &str, label: &str| {
            assert!(rows.contains(&(keys.into(), label.into())), "{keys} {label}: {rows:#?}");
        };
        has("Win+Entrée", "Ouvrir le terminal");
        has("Win+Flèches", "Changer de fenêtre");
        has("Win+Maj+Flèches", "Déplacer");
        has("Win+Ctrl+Flèches", "Redimensionner");
        has("Win+1 … 0", "Aller au workspace");
        has("Win+Page préc. / Page suiv.", "Précédent, suivant");
        assert!(rows.len() < 56, "{}", rows.len());
    }

    #[test]
    fn no_binding_is_forgotten() {
        // One key for each action that exists.
        let mut all = Binds::new();
        let usages = crate::action::catalog().map(|(usage, _)| usage);
        let examples = usages.map(|usage| match usage.split_once(' ') {
            None => usage.to_owned(),
            Some((name @ ("resize-width" | "resize-height"), _)) => format!("{name} +10%"),
            Some((name @ "set-layout", _)) => format!("{name} dwindle"),
            Some((name @ "set-theme", _)) => format!("{name} nord"),
            Some((name @ "spawn", _)) => format!("{name} notepad.exe"),
            Some((name, _)) => format!("{name} 3"),
        });
        for (vk, action) in (0x30u8..).filter(|vk| !crate::keys::is_modifier(*vk)).zip(examples) {
            let mods = Mods { logo: true, ..Mods::default() };
            all.insert(KeyCombo { mods, vk }, action.parse().unwrap());
        }
        let shown: usize = sheet(&all, &|_| None)
            .iter()
            .flat_map(|s| &s.rows)
            .map(|row| row.keys.last().unwrap().split(" / ").count())
            .sum();
        assert_eq!(shown, all.len());
    }

    #[test]
    fn alternatives_and_odd_keys() {
        let rows = rows(&binds(&[
            ("Mod+Left", "focus-left"),
            ("Mod+Right", "focus-right"),
            ("Mod+Up", "focus-up"),
            ("Mod+Down", "focus-down"),
            ("Mod+H", "focus-left"),
            ("Mod+K", "focus-right"),
            ("Mod+Slash", "quit"),
            ("Mod+Oem8", "toggle-bar"),
            ("Mod+E", r#"spawn "C:\Program Files\Foo\bar.exe" -x"#),
        ]));
        let expected = [
            ("Win+E", "Ouvrir bar"),
            ("Win+Flèches", "Changer de fenêtre"),
            ("Win+H / K", "Changer de fenêtre"),
            ("Win+Oem8", "Afficher ou masquer la barre de menus"),
            ("Win+:", "Quitter Reka et remettre les fenêtres en place"),
        ];
        assert_eq!(rows, expected.map(|(keys, label)| (keys.to_owned(), label.to_owned())));
    }

    #[test]
    fn shortcut_of_an_action() {
        let binds = binds(&[("Mod+Shift+E", "quit"), ("Mod+X", "quit"), ("Mod+B", "toggle-bar")]);
        let keys = |action: Action| shortcut(&binds, &action, &|_| None);
        assert_eq!(keys(Action::Quit).as_deref(), Some("⌘X"));
        assert_eq!(keys(Action::ToggleBar).as_deref(), Some("⌘B"));
        assert_eq!(keys(Action::ReloadConfig), None);
        let show = |text: &str| short(KeyCombo::parse(text, ModKey::Super).unwrap(), &|_| None);
        assert_eq!(show("Super+Shift+Alt+Ctrl+Return"), "⌃⌥⇧⌘↩");
        assert_eq!((show("Alt+F4"), show("Ctrl+Space")), ("⌥F4".into(), "⌃Espace".into()));
    }

    #[test]
    fn balanced_columns() {
        assert_eq!(columns(&[3.0, 1.0, 1.0, 1.0], 2), [0..1, 1..4]);
        assert_eq!(columns(&[1.0, 1.0, 1.0, 3.0], 2), [0..3, 3..4]);
        assert_eq!(columns(&[5.0], 3), vec![0..1; 1]);
        assert_eq!(columns(&[], 3), vec![0..0; 1]);
    }

    proptest! {
        #[test]
        fn columns_hold_everything_in_order(
            heights in prop::collection::vec(0.5f32..10.0, 1..9), count in 1usize..5,
        ) {
            let columns = columns(&heights, count);
            prop_assert!(columns.len() <= count);
            prop_assert_eq!(columns[0].start, 0);
            prop_assert_eq!(columns[columns.len() - 1].end, heights.len());
            prop_assert!(columns.windows(2).all(|w| w[0].end == w[1].start));
            prop_assert!(columns.iter().all(|c| !c.is_empty()));
        }
    }
}
