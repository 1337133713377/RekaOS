//! What the menus of Reka offer.

use reka_core::action::Power;
use reka_core::bar::Command;
use reka_core::sheet::shortcut;
use reka_core::{Action, Config};

use super::menu::{Choice, Item};
use super::sheet::character;
use crate::{autostart, keyboard};

const PROJECT: &str = "https://github.com/1337133713377/RekaOS";

fn run(config: &Config, icon: &'static str, label: &str, action: Action) -> Item {
    let keys = shortcut(&config.binds, &action, &character);
    let command = Command::Run(action);
    Item::Choice(Choice { icon, label: label.into(), keys, checked: None, command })
}

fn option(config: &Config, label: &str, action: Action, on: bool) -> Item {
    let keys = shortcut(&config.binds, &action, &character);
    let command = Command::Run(action);
    Item::Choice(Choice { icon: "", label: label.into(), keys, checked: Some(on), command })
}

/// Of Reka itself.
pub fn main(config: &Config, has_bar: bool, has_taskbar: bool) -> Vec<Item> {
    let run = |icon, label, action| run(config, icon, label, action);
    let option = |label, action, on| option(config, label, action, on);
    let starts = autostart::is_enabled();
    vec![
        run("\u{e721}", "Lanceur", Action::ShowLauncher),
        run("\u{e7c4}", "Vue d'ensemble", Action::ShowOverview),
        run("\u{e8d6}", "Lecteur de musique", Action::ShowPlayer),
        run("\u{e765}", "Raccourcis clavier", Action::ShowBinds),
        run("\u{e790}", "Thèmes", Action::ShowThemes),
        Item::Separator,
        run("\u{e713}", "Modifier la configuration", Action::OpenConfig),
        run("\u{e72c}", "Relire la configuration", Action::ReloadConfig),
        run("\u{e774}", "Page du projet", Action::Spawn(PROJECT.into())),
        Item::Separator,
        option("Barre d'état", Action::ToggleBar, has_bar),
        option("Barre des tâches de Windows", Action::ToggleTaskbar, has_taskbar),
        option("Suspendre les raccourcis", Action::ToggleBinds, keyboard::is_suspended()),
        Item::Choice(Choice {
            icon: "",
            label: "Lancer avec Windows".into(),
            keys: None,
            checked: Some(starts),
            command: Command::SetAutostart(!starts),
        }),
        Item::Separator,
        run("\u{e7e8}", "Quitter Reka", Action::Quit),
    ]
}

/// Of the power button.
pub fn power(config: &Config, is_awake: bool) -> Vec<Item> {
    let run = |icon, label, power| run(config, icon, label, Action::Power(power));
    vec![
        run("\u{e72e}", "Verrouiller", Power::Lock),
        run("\u{e708}", "Mettre en veille", Power::Sleep),
        Item::Separator,
        run("\u{f3b1}", "Se déconnecter", Power::SignOut),
        run("\u{e777}", "Redémarrer", Power::Restart),
        run("\u{e7e8}", "Éteindre", Power::ShutDown),
        Item::Separator,
        option(config, "Rester éveillé", Action::ToggleAwake, is_awake),
    ]
}
