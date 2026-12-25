//! What the menus of the bar offer. Those of an application say what most of them understand:
//! they press the keys that everybody knows.

use std::sync::Arc;

use crate::action::{Action, Power, MAX_WORKSPACE};
use crate::apps::OpenWindow;
use crate::bar::{one_line, Command, Errand};
use crate::geometry::Direction;
use crate::keys::{Binds, KeyCombo, Mods};
use crate::launcher::Launch;
use crate::layout::LayoutKind;
use crate::menu::{tidy, Item};
use crate::sheet::{short, shortcut};
use crate::symbols::Symbol;

const PROJECT: &str = "https://github.com/1337133713377/RekaOS";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuKind {
    System,
    /// Of the application in front.
    App,
    File,
    Edit,
    View,
    Window,
    Help,
    /// Of Reka itself, in one place.
    Reka,
}

impl MenuKind {
    /// Those that have a title in the bar, after the name of the application.
    pub const TITLES: [(Self, &'static str); 5] = [
        (Self::File, "Fichier"),
        (Self::Edit, "Édition"),
        (Self::View, "Présentation"),
        (Self::Window, "Fenêtre"),
        (Self::Help, "Aide"),
    ];

    /// For `rekactl get panel`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::App => "app",
            Self::File => "file",
            Self::Edit => "edit",
            Self::View => "view",
            Self::Window => "window",
            Self::Help => "help",
            Self::Reka => "menu",
        }
    }
}

/// The application that menus are about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Front {
    pub name: String,
    pub program: Arc<str>,
    /// All of its windows. None of them has the focus when the desktop is in front.
    pub windows: Vec<OpenWindow>,
    pub is_floating: bool,
    pub is_fullscreen: bool,
    pub layout: LayoutKind,
    pub workspace: u8,
}

impl Front {
    fn has_focus(&self) -> bool {
        self.windows.iter().any(|window| window.focused)
    }
}

/// What the options of the menus show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub awake: bool,
    pub bar: bool,
    pub dock: bool,
    pub taskbar: bool,
    pub suspended: bool,
    pub starts_with_session: bool,
}

pub struct Context<'a> {
    pub binds: &'a Binds,
    /// What a punctuation key types.
    pub character: &'a dyn Fn(u8) -> Option<char>,
    pub front: &'a Front,
    pub state: State,
}

const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false, logo: false };
const CTRL_SHIFT: Mods = Mods { shift: true, ..CTRL };
const LOGO: Mods = Mods { ctrl: false, alt: false, shift: false, logo: true };

pub fn items(kind: MenuKind, context: &Context) -> Vec<Item> {
    tidy(match kind {
        MenuKind::System => context.system(),
        MenuKind::App => context.app(),
        MenuKind::File => context.file(),
        MenuKind::Edit => context.edit(),
        MenuKind::View => context.view(),
        MenuKind::Window => context.window(),
        MenuKind::Help => context.help(),
        MenuKind::Reka => context.reka(),
    })
}

fn open(address: &str) -> Command {
    Command::Run(Action::Spawn(address.into()))
}

impl Context<'_> {
    fn run(&self, label: &str, action: Action) -> Item {
        let keys = shortcut(self.binds, &action, self.character);
        Item::new(label, Command::Run(action)).keys(keys)
    }

    /// Presses keys in the application.
    fn press(&self, label: &str, mods: Mods, vk: u8) -> Item {
        let combo = KeyCombo { mods, vk };
        let keys = short(combo, self.character);
        Item::new(label, Command::Type(combo)).keys(Some(keys)).only_if(self.front.has_focus())
    }

    fn system(&self) -> Vec<Item> {
        vec![
            Item::new("À propos de ce PC", open("ms-settings:about")).symbol(Symbol::Laptop),
            Item::Separator,
            Item::new("Réglages Système…", open("ms-settings:")).symbol(Symbol::Gear),
            Item::new("Store…", open("ms-windows-store:")).symbol(Symbol::Shop),
            Item::Separator,
            Item::menu("Reka", self.reka()).symbol(Symbol::Reka),
            Item::Separator,
            Item::new("Forcer à quitter…", open("taskmgr.exe")).symbol(Symbol::Activity),
            Item::Separator,
            self.run("Suspendre l’activité", Action::Power(Power::Sleep)).symbol(Symbol::Moon),
            Item::new("Redémarrer…", Command::Confirm(Power::Restart)).symbol(Symbol::Reload),
            Item::new("Éteindre…", Command::Confirm(Power::ShutDown)).symbol(Symbol::Power),
            Item::Separator,
            self.run("Verrouiller l’écran", Action::Power(Power::Lock)).symbol(Symbol::Lock),
            Item::new("Fermer la session…", Command::Confirm(Power::SignOut)).symbol(Symbol::Leave),
        ]
    }

    fn reka(&self) -> Vec<Item> {
        let State { awake, bar, dock, taskbar, suspended, starts_with_session } = self.state;
        vec![
            self.run("Recherche", Action::ShowLauncher).symbol(Symbol::Search),
            self.run("Launchpad", Action::ShowLaunchpad).symbol(Symbol::Grid),
            self.run("Mission Control", Action::ShowOverview).symbol(Symbol::Cascade),
            self.run("Centre de contrôle", Action::ShowControls).symbol(Symbol::Controls),
            self.run("Lecteur de musique", Action::ShowPlayer).symbol(Symbol::Music),
            Item::Separator,
            self.run("Raccourcis clavier", Action::ShowBinds).symbol(Symbol::Keyboard),
            self.run("Thèmes", Action::ShowThemes).symbol(Symbol::Palette),
            self.run("Modifier la configuration", Action::OpenConfig).symbol(Symbol::Sliders),
            self.run("Relire la configuration", Action::ReloadConfig).symbol(Symbol::Reload),
            Item::Separator,
            self.run("Barre de menus", Action::ToggleBar).checked(bar),
            self.run("Dock", Action::ToggleDock).checked(dock),
            self.run("Barre des tâches de Windows", Action::ToggleTaskbar).checked(taskbar),
            self.run("Rester éveillé", Action::ToggleAwake).checked(awake),
            self.run("Suspendre les raccourcis", Action::ToggleBinds).checked(suspended),
            Item::new("Ouvrir avec la session", Command::SetAutostart(!starts_with_session))
                .checked(starts_with_session),
            Item::Separator,
            Item::new("Page du projet", open(PROJECT)).symbol(Symbol::Globe),
            self.run("Quitter Reka", Action::Quit).symbol(Symbol::Power),
        ]
    }

    fn app(&self) -> Vec<Item> {
        let Front { name, program, .. } = self.front;
        let has_focus = self.front.has_focus();
        let about = Command::About(program.clone());
        const COMMA: u8 = 0xBC;
        vec![
            Item::new(format!("À propos de {name}"), about).only_if(!program.is_empty()),
            Item::Separator,
            self.press("Réglages…", CTRL, COMMA).symbol(Symbol::Gear),
            Item::Separator,
            self.run(&format!("Masquer {name}"), Action::HideApp).only_if(has_focus),
            self.run("Masquer les autres", Action::HideOthers).only_if(has_focus),
            self.run("Tout afficher", Action::ShowAll),
            Item::Separator,
            self.run(&format!("Quitter {name}"), Action::QuitApp)
                .only_if(!self.front.windows.is_empty()),
        ]
    }

    fn file(&self) -> Vec<Item> {
        // Without a window, there is nobody to press keys for.
        let new = if self.front.has_focus() {
            self.press("Nouvelle fenêtre", CTRL, b'N')
        } else {
            let program = self.front.program.clone();
            let is_known = !program.is_empty();
            Item::new("Nouvelle fenêtre", Command::Program(program, Errand::Open)).only_if(is_known)
        };
        let has_focus = self.front.has_focus();
        vec![
            new.symbol(Symbol::Window),
            self.press("Nouvel onglet", CTRL, b'T').symbol(Symbol::Plus),
            self.press("Ouvrir…", CTRL, b'O').symbol(Symbol::FolderOpen),
            Item::Separator,
            self.press("Fermer l’onglet", CTRL, b'W'),
            self.run("Fermer la fenêtre", Action::CloseWindow)
                .symbol(Symbol::Cross)
                .only_if(has_focus),
            Item::Separator,
            self.press("Enregistrer", CTRL, b'S').symbol(Symbol::Download),
            self.press("Enregistrer sous…", CTRL_SHIFT, b'S'),
            Item::Separator,
            self.press("Imprimer…", CTRL, b'P').symbol(Symbol::Printer),
        ]
    }

    fn edit(&self) -> Vec<Item> {
        const PERIOD: u8 = 0xBE;
        vec![
            self.press("Annuler", CTRL, b'Z').symbol(Symbol::Undo),
            self.press("Rétablir", CTRL, b'Y').symbol(Symbol::Redo),
            Item::Separator,
            self.press("Couper", CTRL, b'X').symbol(Symbol::Scissors),
            self.press("Copier", CTRL, b'C').symbol(Symbol::Copy),
            self.press("Coller", CTRL, b'V').symbol(Symbol::Clipboard),
            self.press("Tout sélectionner", CTRL, b'A'),
            Item::Separator,
            self.press("Rechercher…", CTRL, b'F').symbol(Symbol::Search),
            Item::Separator,
            self.press("Emoji et symboles", LOGO, PERIOD).symbol(Symbol::Heart).keys(None),
        ]
    }

    fn view(&self) -> Vec<Item> {
        const ADD: u8 = 0x6B;
        const SUBTRACT: u8 = 0x6D;
        let has_focus = self.front.has_focus();
        let layout = |label: &str, kind: LayoutKind| {
            self.run(label, Action::SetLayout(kind)).checked(self.front.layout == kind)
        };
        let full =
            if self.front.is_fullscreen { "Quitter le plein écran" } else { "Plein écran" };
        vec![
            self.press("Agrandir le contenu", CTRL, ADD),
            self.press("Réduire le contenu", CTRL, SUBTRACT),
            self.press("Taille réelle", CTRL, b'0'),
            Item::Separator,
            Item::menu(
                "Disposition",
                vec![
                    layout("En colonnes, qui défilent", LayoutKind::Scrolling),
                    layout("En spirale", LayoutKind::Dwindle),
                    layout("Une grande, et une pile", LayoutKind::Master),
                ],
            )
            .symbol(Symbol::Columns),
            self.run("Fenêtre flottante", Action::ToggleFloating)
                .checked(self.front.is_floating)
                .only_if(has_focus),
            Item::Separator,
            self.run(full, Action::ToggleFullscreen).symbol(Symbol::FullScreen).only_if(has_focus),
        ]
    }

    fn window(&self) -> Vec<Item> {
        /// Desktops offered, at least.
        const FEWEST: u8 = 5;
        let has_focus = self.front.has_focus();
        let go = |label: &str, action: Action| self.run(label, action).only_if(has_focus);
        let current = self.front.workspace;
        let last = self.front.windows.iter().map(|w| w.workspace).max().unwrap_or(0);
        let desktops = (1..=last.max(current).clamp(FEWEST, MAX_WORKSPACE))
            .map(|n| go(&format!("Bureau {n}"), Action::MoveToWorkspace(n)).checked(n == current));
        let mut items = vec![
            go("Placer dans le Dock", Action::MinimizeWindow).symbol(Symbol::Minus),
            go("Zoom", Action::MaximizeColumn).symbol(Symbol::Plus),
            go("Centrer", Action::CenterWindow),
            Item::Separator,
            Item::menu(
                "Déplacer",
                vec![
                    go("À gauche", Action::Move(Direction::Left)).symbol(Symbol::ArrowLeft),
                    go("À droite", Action::Move(Direction::Right)).symbol(Symbol::ArrowRight),
                    go("En haut", Action::Move(Direction::Up)).symbol(Symbol::ArrowUp),
                    go("En bas", Action::Move(Direction::Down)).symbol(Symbol::ArrowDown),
                ],
            ),
            Item::menu("Envoyer vers", desktops.collect()),
            Item::Separator,
        ];
        items.extend(windows(&self.front.windows));
        items
    }

    fn help(&self) -> Vec<Item> {
        vec![
            self.run("Recherche", Action::ShowLauncher).symbol(Symbol::Search),
            Item::Separator,
            self.run("Raccourcis clavier", Action::ShowBinds).symbol(Symbol::Keyboard),
            Item::new("Page du projet Reka", open(PROJECT)).symbol(Symbol::Globe),
        ]
    }

    /// Of the power button.
    pub fn power(&self) -> Vec<Item> {
        let run = |label, power| self.run(label, Action::Power(power));
        vec![
            run("Verrouiller", Power::Lock).symbol(Symbol::Lock),
            run("Mettre en veille", Power::Sleep).symbol(Symbol::Moon),
            Item::Separator,
            run("Se déconnecter", Power::SignOut).symbol(Symbol::Leave),
            run("Redémarrer", Power::Restart).symbol(Symbol::Reload),
            run("Éteindre", Power::ShutDown).symbol(Symbol::Power),
            Item::Separator,
            self.run("Rester éveillé", Action::ToggleAwake).checked(self.state.awake),
        ]
    }

    /// Of a program in the Dock.
    pub fn program(&self, is_pinned: bool) -> Vec<Item> {
        let Front { program, windows: open, .. } = self.front;
        let ask = |label: &str, errand| Item::new(label, Command::Program(program.clone(), errand));
        let is_open = !open.is_empty();
        let mut items = windows(open);
        items.push(Item::Separator);
        if is_open {
            items.push(ask("Nouvelle fenêtre", Errand::Open).symbol(Symbol::Window));
        } else {
            items.push(ask("Ouvrir", Errand::Open).symbol(Symbol::Open));
        }
        let options = vec![
            ask("Garder dans le Dock", Errand::Pin(!is_pinned)).checked(is_pinned),
            ask("Afficher dans le Finder", Errand::Reveal)
                .only_if(!program.starts_with("shell:") && !program.is_empty()),
        ];
        items.extend([Item::Separator, Item::menu("Options", options)]);
        if is_open {
            items.extend([
                Item::Separator,
                ask("Masquer", Errand::Hide),
                ask("Quitter", Errand::Quit),
            ]);
        }
        tidy(items)
    }
}

/// Of the recycle bin in the Dock.
pub fn trash(is_full: bool) -> Vec<Item> {
    let open = Command::Launch(Launch::program(TRASH_FOLDER));
    let empty = Item::new("Vider la corbeille…", Command::ConfirmEmptyTrash);
    vec![
        Item::new("Ouvrir", open).symbol(Symbol::Open),
        Item::Separator,
        empty.symbol(Symbol::Trash).only_if(is_full),
    ]
}

/// Of a folder in the Dock.
pub fn folder(id: &str) -> Vec<Item> {
    vec![Item::new("Ouvrir", Command::Launch(Launch::program(id))).symbol(Symbol::Open)]
}

/// Where the shell of the system shows them.
pub const TRASH_FOLDER: &str = "shell:RecycleBinFolder";
pub const DOWNLOADS_FOLDER: &str = "shell:Downloads";

/// One line for each window, to go there.
fn windows(windows: &[OpenWindow]) -> Vec<Item> {
    const LONGEST: usize = 50;
    let title = |window: &OpenWindow| {
        let title = one_line(&window.title);
        match title.char_indices().nth(LONGEST) {
            Some((end, _)) => format!("{}…", title[..end].trim_end()),
            None if title.is_empty() => "Sans titre".into(),
            None => title,
        }
    };
    let item = |window: &OpenWindow| {
        Item::new(title(window), Command::Run(Action::FocusWindow(window.id)))
            .checked(window.focused)
    };
    windows.iter().map(item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wm::WindowId;
    use crate::Config;

    const KINDS: [MenuKind; 8] = [
        MenuKind::System,
        MenuKind::App,
        MenuKind::File,
        MenuKind::Edit,
        MenuKind::View,
        MenuKind::Window,
        MenuKind::Help,
        MenuKind::Reka,
    ];

    fn window(id: i64, title: &str, focused: bool) -> OpenWindow {
        OpenWindow {
            id: WindowId(id),
            title: title.into(),
            workspace: 2,
            focused,
            minimized: false,
            rank: 0,
        }
    }

    fn with<T>(front: &Front, f: impl FnOnce(&Context) -> T) -> T {
        let config = Config::default();
        let state = State { bar: true, ..State::default() };
        f(&Context { binds: &config.binds, character: &|_| None, front, state })
    }

    fn front(windows: Vec<OpenWindow>) -> Front {
        let program = r"C:\a.exe".into();
        Front { name: "Aa".into(), program, windows, workspace: 2, ..Front::default() }
    }

    fn find<'a>(items: &'a [Item], label: &str) -> &'a crate::menu::Choice {
        items.iter().filter_map(Item::choice).find(|choice| choice.label == label).unwrap()
    }

    #[test]
    fn every_menu_has_something_to_offer() {
        for front in [front(vec![]), front(vec![window(1, "T", true)])] {
            for kind in KINDS {
                let items = with(&front, |context| items(kind, context));
                // There is nothing to edit on the desktop.
                let is_useful = kind != MenuKind::Edit || front.has_focus();
                assert_eq!(items.iter().any(Item::is_enabled), is_useful, "{kind:?} {front:?}");
                assert!(items.first() != Some(&Item::Separator), "{kind:?}");
                assert!(items.last() != Some(&Item::Separator), "{kind:?}");
            }
        }
        let names: std::collections::HashSet<_> = KINDS.map(MenuKind::name).into();
        assert_eq!(names.len(), KINDS.len());
    }

    #[test]
    fn menus_press_keys_in_the_window_that_has_the_focus() {
        let copy = |front: &Front| {
            let items = with(front, |context| items(MenuKind::Edit, context));
            find(&items, "Copier").clone()
        };
        let choice = copy(&front(vec![window(1, "T", true)]));
        assert_eq!(choice.keys.as_deref(), Some("⌃C"));
        assert_eq!(choice.command, Some(Command::Type(KeyCombo { mods: CTRL, vk: b'C' })));
        // On the desktop, nobody listens.
        assert_eq!(copy(&front(vec![window(1, "T", false)])).command, None);
        let items = with(&front(vec![]), |context| items(MenuKind::File, context));
        let new = find(&items, "Nouvelle fenêtre");
        assert_eq!(new.command, Some(Command::Program(r"C:\a.exe".into(), Errand::Open)));
    }

    #[test]
    fn windows_are_listed() {
        let long = "é".repeat(80);
        let front =
            front(vec![window(1, "One", false), window(2, &long, true), window(3, "", false)]);
        let items = with(&front, |context| items(MenuKind::Window, context));
        assert_eq!(find(&items, "One").checked, Some(false));
        assert_eq!(
            find(&items, "One").command,
            Some(Command::Run(Action::FocusWindow(WindowId(1))))
        );
        assert_eq!(find(&items, &format!("{}…", "é".repeat(50))).checked, Some(true));
        find(&items, "Sans titre");
        let desktops = &find(&items, "Envoyer vers").children;
        assert_eq!((desktops.len(), desktops[1].choice().unwrap().checked), (5, Some(true)));
    }

    #[test]
    fn the_menu_of_a_program() {
        let labels = |items: &[Item]| {
            items.iter().filter_map(Item::choice).map(|c| c.label.clone()).collect::<Vec<_>>()
        };
        let closed = with(&front(vec![]), |context| context.program(true));
        assert_eq!(labels(&closed), ["Ouvrir", "Options"]);
        let open = with(&front(vec![window(1, "One", true)]), |context| context.program(false));
        assert_eq!(labels(&open), ["One", "Nouvelle fenêtre", "Options", "Masquer", "Quitter"]);
        let options = &find(&open, "Options").children;
        let pin = Command::Program(r"C:\a.exe".into(), Errand::Pin(true));
        assert_eq!(options[0].choice().unwrap().command, Some(pin));
    }
}
