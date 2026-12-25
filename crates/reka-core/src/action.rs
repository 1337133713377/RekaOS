//! User actions, with the textual form shared by key bindings and `rekactl`.

use std::fmt;
use std::str::FromStr;

use crate::geometry::Direction::{self, Down, Left, Right, Up};
use crate::layout::LayoutKind;
use crate::theme::Theme;
use crate::wm::WindowId;

/// Workspaces are numbered from 1 to this.
pub const MAX_WORKSPACE: u8 = 99;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    // Focus
    Focus(Direction),
    FocusColumnFirst,
    FocusColumnLast,
    FocusMonitor(Direction),
    FocusWindow(WindowId),
    SwitchFocusFloating,
    FocusWindowLast,
    // Moving windows
    Move(Direction),
    ConsumeOrExpelLeft,
    ConsumeOrExpelRight,
    MoveToMonitor(Direction),
    // Sizes and layout
    CycleWidth,
    MaximizeColumn,
    ExpandColumn,
    CenterWindow,
    ResetSizes,
    ResizeWidth(f64),
    ResizeHeight(f64),
    ToggleSplit,
    ToggleLayout,
    SetLayout(LayoutKind),
    // Window state
    ToggleFloating,
    ToggleFullscreen,
    MinimizeWindow,
    CloseWindow,
    // About all the windows of an application
    HideApp,
    HideOthers,
    ShowAll,
    QuitApp,
    // From one application to another, for as long as the modifiers are held
    SwitchApp,
    SwitchAppBack,
    // For as long as a button of the mouse is held
    MouseMove,
    MouseResize,
    // Workspaces
    FocusWorkspace(u8),
    FocusWorkspaceNext,
    FocusWorkspacePrev,
    FocusWorkspaceLast,
    MoveToWorkspace(u8),
    MoveToWorkspaceSilent(u8),
    ToggleScratchpad,
    MoveToScratchpad,
    MoveWorkspaceToMonitor(Direction),
    // Session
    Spawn(String),
    OpenConfig,
    ReloadConfig,
    ToggleBar,
    ToggleDock,
    ToggleTaskbar,
    ToggleAppearance,
    ToggleBinds,
    ShowBinds,
    ShowCalendar,
    ShowControls,
    ShowMixer,
    ShowLauncher,
    ShowLaunchpad,
    ShowOverview,
    ShowPlayer,
    ShowPowerMenu,
    ShowThemes,
    SetTheme(Theme),
    ToggleAwake,
    // Sound
    VolumeUp,
    VolumeDown,
    ToggleMute,
    Power(Power),
    Quit,
}

/// What the menu of the power button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
}

/// Every action without a free parameter: name, value, description.
const SIMPLE: &[(&str, Action, &str)] = &[
    ("focus-left", Action::Focus(Left), "fenêtre de gauche, ou écran de gauche au bord"),
    ("focus-right", Action::Focus(Right), "fenêtre de droite, ou écran de droite au bord"),
    ("focus-up", Action::Focus(Up), "fenêtre du dessus, ou écran du dessus au bord"),
    ("focus-down", Action::Focus(Down), "fenêtre du dessous, ou écran du dessous au bord"),
    ("focus-column-first", Action::FocusColumnFirst, "première colonne (scrolling)"),
    ("focus-column-last", Action::FocusColumnLast, "dernière colonne (scrolling)"),
    ("focus-monitor-left", Action::FocusMonitor(Left), "écran de gauche"),
    ("focus-monitor-right", Action::FocusMonitor(Right), "écran de droite"),
    ("focus-monitor-up", Action::FocusMonitor(Up), "écran du dessus"),
    ("focus-monitor-down", Action::FocusMonitor(Down), "écran du dessous"),
    (
        "switch-focus-floating",
        Action::SwitchFocusFloating,
        "passer des tuiles aux fenêtres flottantes",
    ),
    ("focus-window-last", Action::FocusWindowLast, "revenir à la fenêtre précédente"),
    ("move-left", Action::Move(Left), "déplacer à gauche la fenêtre, ou sa colonne (scrolling)"),
    ("move-right", Action::Move(Right), "déplacer à droite la fenêtre, ou sa colonne (scrolling)"),
    ("move-up", Action::Move(Up), "déplacer la fenêtre vers le haut"),
    ("move-down", Action::Move(Down), "déplacer la fenêtre vers le bas"),
    (
        "consume-or-expel-left",
        Action::ConsumeOrExpelLeft,
        "empiler dans la colonne de gauche, ou sortir de la pile par la gauche (scrolling)",
    ),
    (
        "consume-or-expel-right",
        Action::ConsumeOrExpelRight,
        "empiler dans la colonne de droite, ou sortir de la pile par la droite (scrolling)",
    ),
    (
        "move-to-monitor-left",
        Action::MoveToMonitor(Left),
        "envoyer la fenêtre sur l'écran de gauche",
    ),
    (
        "move-to-monitor-right",
        Action::MoveToMonitor(Right),
        "envoyer la fenêtre sur l'écran de droite",
    ),
    ("move-to-monitor-up", Action::MoveToMonitor(Up), "envoyer la fenêtre sur l'écran du dessus"),
    (
        "move-to-monitor-down",
        Action::MoveToMonitor(Down),
        "envoyer la fenêtre sur l'écran du dessous",
    ),
    ("cycle-width", Action::CycleWidth, "largeur de colonne suivante (scrolling)"),
    ("maximize-column", Action::MaximizeColumn, "colonne en pleine largeur (scrolling)"),
    (
        "expand-column",
        Action::ExpandColumn,
        "élargir la colonne à la place libre de l'écran (scrolling)",
    ),
    (
        "center-window",
        Action::CenterWindow,
        "centrer la colonne (scrolling) ou la fenêtre flottante",
    ),
    ("reset-sizes", Action::ResetSizes, "remettre les fenêtres du workspace à leur taille"),
    ("toggle-split", Action::ToggleSplit, "changer le sens de la découpe (dwindle, master)"),
    ("toggle-layout", Action::ToggleLayout, "changer la disposition du workspace"),
    ("toggle-floating", Action::ToggleFloating, "fenêtre flottante ou en tuile"),
    ("toggle-fullscreen", Action::ToggleFullscreen, "plein écran"),
    ("minimize-window", Action::MinimizeWindow, "réduire la fenêtre dans le Dock"),
    ("close-window", Action::CloseWindow, "fermer la fenêtre"),
    ("hide-app", Action::HideApp, "masquer l'application, dont les fenêtres vont dans le Dock"),
    ("hide-others", Action::HideOthers, "masquer les autres applications"),
    ("show-all", Action::ShowAll, "remontrer tout ce qui est dans le Dock"),
    ("quit-app", Action::QuitApp, "fermer toutes les fenêtres de l'application"),
    (
        "switch-app",
        Action::SwitchApp,
        "passer d'une application à l'autre, tant que Alt ou Win reste enfoncée",
    ),
    ("switch-app-back", Action::SwitchAppBack, "la même chose dans l'autre sens"),
    (
        "mouse-move",
        Action::MouseMove,
        "déplacer la fenêtre sous la souris (avec un bouton de souris)",
    ),
    (
        "mouse-resize",
        Action::MouseResize,
        "redimensionner la fenêtre sous la souris (avec un bouton de souris)",
    ),
    ("focus-workspace-next", Action::FocusWorkspaceNext, "workspace suivant de cet écran"),
    ("focus-workspace-prev", Action::FocusWorkspacePrev, "workspace précédent de cet écran"),
    ("focus-workspace-last", Action::FocusWorkspaceLast, "dernier workspace visité"),
    (
        "toggle-scratchpad",
        Action::ToggleScratchpad,
        "afficher ou masquer le scratchpad, par-dessus tout le reste",
    ),
    (
        "move-to-scratchpad",
        Action::MoveToScratchpad,
        "ranger la fenêtre dans le scratchpad, ou l'en sortir",
    ),
    (
        "move-workspace-to-monitor-left",
        Action::MoveWorkspaceToMonitor(Left),
        "envoyer le workspace sur l'écran de gauche",
    ),
    (
        "move-workspace-to-monitor-right",
        Action::MoveWorkspaceToMonitor(Right),
        "envoyer le workspace sur l'écran de droite",
    ),
    (
        "move-workspace-to-monitor-up",
        Action::MoveWorkspaceToMonitor(Up),
        "envoyer le workspace sur l'écran du dessus",
    ),
    (
        "move-workspace-to-monitor-down",
        Action::MoveWorkspaceToMonitor(Down),
        "envoyer le workspace sur l'écran du dessous",
    ),
    ("open-config", Action::OpenConfig, "modifier la configuration"),
    ("reload-config", Action::ReloadConfig, "relire la configuration"),
    ("toggle-bar", Action::ToggleBar, "afficher ou masquer la barre de menus"),
    ("toggle-dock", Action::ToggleDock, "afficher ou masquer le Dock"),
    ("toggle-taskbar", Action::ToggleTaskbar, "afficher ou masquer la barre des tâches de Windows"),
    (
        "toggle-appearance",
        Action::ToggleAppearance,
        "passer Windows et ses applications du clair au sombre, ou l'inverse",
    ),
    ("toggle-binds", Action::ToggleBinds, "suspendre ou reprendre tous les autres raccourcis"),
    ("show-binds", Action::ShowBinds, "afficher ou fermer l'aide-mémoire des raccourcis"),
    ("show-calendar", Action::ShowCalendar, "afficher ou fermer le calendrier"),
    ("show-controls", Action::ShowControls, "régler le son, le réseau, la luminosité..."),
    ("show-launcher", Action::ShowLauncher, "chercher une application, une fenêtre ou une action"),
    ("show-launchpad", Action::ShowLaunchpad, "voir toutes les applications"),
    ("show-mixer", Action::ShowMixer, "régler le volume de chaque application"),
    ("show-overview", Action::ShowOverview, "voir toutes les fenêtres et tous les bureaux"),
    ("show-player", Action::ShowPlayer, "afficher ou fermer le lecteur de musique"),
    (
        "show-power-menu",
        Action::ShowPowerMenu,
        "verrouiller, mettre en veille, redémarrer ou éteindre",
    ),
    ("show-themes", Action::ShowThemes, "choisir un thème, en les essayant"),
    (
        "toggle-awake",
        Action::ToggleAwake,
        "empêcher l'écran de s'éteindre et l'ordinateur de se mettre en veille",
    ),
    ("volume-up", Action::VolumeUp, "monter le son"),
    ("volume-down", Action::VolumeDown, "baisser le son"),
    ("toggle-mute", Action::ToggleMute, "couper ou remettre le son"),
    ("lock", Action::Power(Power::Lock), "verrouiller la session"),
    ("sleep", Action::Power(Power::Sleep), "mettre l'ordinateur en veille"),
    ("sign-out", Action::Power(Power::SignOut), "fermer la session"),
    ("restart", Action::Power(Power::Restart), "redémarrer l'ordinateur"),
    ("shut-down", Action::Power(Power::ShutDown), "éteindre l'ordinateur"),
    ("quit", Action::Quit, "quitter Reka et remettre les fenêtres en place"),
];

/// Actions taking a parameter: usage, description.
const PARAMETRIC: &[(&str, &str)] = &[
    ("resize-width <±N%>", "élargir ou rétrécir la fenêtre"),
    ("resize-height <±N%>", "agrandir ou réduire la hauteur de la fenêtre"),
    ("set-layout <scrolling|dwindle|master>", "choisir la disposition du workspace"),
    ("focus-window <id>", "aller à une fenêtre, d'après `rekactl get windows`"),
    ("focus-workspace <1-99>", "aller à un workspace, créé au besoin"),
    ("move-to-workspace <1-99>", "envoyer la fenêtre dans un workspace et la suivre"),
    ("move-to-workspace-silent <1-99>", "envoyer la fenêtre dans un workspace sans la suivre"),
    ("set-theme <nom>", "changer de thème, y compris dans la configuration"),
    ("spawn <commande...>", "ouvrir un programme, un document ou une adresse"),
];

/// `(usage, description)` of every action, for help output. In French, like everything
/// that the user reads.
pub fn catalog() -> impl Iterator<Item = (&'static str, &'static str)> {
    SIMPLE.iter().map(|(name, _, help)| (*name, *help)).chain(PARAMETRIC.iter().copied())
}

impl Action {
    /// What it does, in a few words. Empty for the actions that take a parameter.
    pub fn description(&self) -> &'static str {
        SIMPLE.iter().find(|(_, action, _)| action == self).map_or("", |(.., help)| help)
    }

    /// Whether it lasts as long as a button of the mouse is held.
    pub fn needs_mouse(&self) -> bool {
        matches!(self, Self::MouseMove | Self::MouseResize)
    }

    /// Whether it is about the focused window.
    pub fn needs_window(&self) -> bool {
        matches!(
            self,
            Self::Move(_)
                | Self::ConsumeOrExpelLeft
                | Self::ConsumeOrExpelRight
                | Self::MoveToMonitor(_)
                | Self::CycleWidth
                | Self::MaximizeColumn
                | Self::ExpandColumn
                | Self::CenterWindow
                | Self::ResizeWidth(_)
                | Self::ResizeHeight(_)
                | Self::ToggleSplit
                | Self::ToggleFloating
                | Self::ToggleFullscreen
                | Self::MinimizeWindow
                | Self::CloseWindow
                | Self::HideApp
                | Self::HideOthers
                | Self::QuitApp
                | Self::MouseMove
                | Self::MouseResize
                | Self::MoveToWorkspace(_)
                | Self::MoveToWorkspaceSilent(_)
                | Self::MoveToScratchpad
        )
    }

    /// Whether holding the key down should repeat the action.
    pub fn repeats(&self) -> bool {
        matches!(
            self,
            Self::Focus(_)
                | Self::Move(_)
                | Self::ResizeWidth(_)
                | Self::ResizeHeight(_)
                | Self::FocusWorkspaceNext
                | Self::FocusWorkspacePrev
                | Self::SwitchApp
                | Self::SwitchAppBack
                | Self::VolumeUp
                | Self::VolumeDown
        )
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResizeWidth(d) => write!(f, "resize-width {:+}%", d * 100.0),
            Self::ResizeHeight(d) => write!(f, "resize-height {:+}%", d * 100.0),
            Self::SetLayout(kind) => write!(f, "set-layout {kind}"),
            Self::FocusWindow(id) => write!(f, "focus-window {}", id.0),
            Self::FocusWorkspace(n) => write!(f, "focus-workspace {n}"),
            Self::MoveToWorkspace(n) => write!(f, "move-to-workspace {n}"),
            Self::MoveToWorkspaceSilent(n) => write!(f, "move-to-workspace-silent {n}"),
            Self::SetTheme(theme) => write!(f, "set-theme {theme}"),
            Self::Spawn(command) => write!(f, "spawn {command}"),
            _ => {
                let entry = SIMPLE.iter().find(|(_, action, _)| action == self);
                f.write_str(entry.map_or("?", |(name, ..)| name))
            }
        }
    }
}

impl FromStr for Action {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (name, arg) = match s.split_once(char::is_whitespace) {
            Some((name, arg)) => (name, arg.trim()),
            None => (s, ""),
        };

        if let Some((_, action, _)) = SIMPLE.iter().find(|(n, ..)| *n == name) {
            return if arg.is_empty() {
                Ok(action.clone())
            } else {
                Err(format!("action `{name}` takes no argument, got `{arg}`"))
            };
        }
        match name {
            "resize-width" => Ok(Self::ResizeWidth(percent(name, arg)?)),
            "resize-height" => Ok(Self::ResizeHeight(percent(name, arg)?)),
            "set-layout" => Ok(Self::SetLayout(arg.parse()?)),
            "focus-window" => match arg.parse() {
                Ok(id) => Ok(Self::FocusWindow(WindowId(id))),
                Err(_) => Err(format!("`focus-window` needs the id of a window, got `{arg}`")),
            },
            "focus-workspace" => Ok(Self::FocusWorkspace(workspace(name, arg)?)),
            "move-to-workspace" => Ok(Self::MoveToWorkspace(workspace(name, arg)?)),
            "move-to-workspace-silent" => Ok(Self::MoveToWorkspaceSilent(workspace(name, arg)?)),
            "set-theme" => Ok(Self::SetTheme(arg.parse()?)),
            "spawn" if arg.is_empty() => Err("`spawn` needs a command".into()),
            "spawn" => Ok(Self::Spawn(arg.to_owned())),
            "" => Err("empty action".into()),
            _ => Err(format!("unknown action `{name}`")),
        }
    }
}

fn percent(name: &str, arg: &str) -> Result<f64, String> {
    arg.strip_suffix('%')
        .and_then(|n| n.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n != 0.0 && n.abs() <= 100.0)
        .map(|n| n / 100.0)
        .ok_or_else(|| format!("`{name}` needs a percentage such as `+10%` or `-10%`, got `{arg}`"))
}

fn workspace(name: &str, arg: &str) -> Result<u8, String> {
    arg.parse().ok().filter(|n| (1..=MAX_WORKSPACE).contains(n)).ok_or_else(|| {
        format!("`{name}` needs a workspace number from 1 to {MAX_WORKSPACE}, got `{arg}`")
    })
}

/// Splits a command line into the program and the untouched rest of the arguments.
/// The program may be quoted: `"C:\Program Files\app.exe" --flag`.
pub fn split_command(command: &str) -> (&str, &str) {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        if let Some((program, args)) = rest.split_once('"') {
            return (program, args.trim_start());
        }
    }
    match command.split_once(char::is_whitespace) {
        Some((program, args)) => (program, args.trim_start()),
        None => (command, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_round_trips() {
        let parametric = [
            Action::ResizeWidth(0.1),
            Action::ResizeHeight(-0.05),
            Action::SetLayout(LayoutKind::Dwindle),
            Action::FocusWindow(WindowId(65_552)),
            Action::FocusWorkspace(1),
            Action::MoveToWorkspace(99),
            Action::MoveToWorkspaceSilent(10),
            Action::SetTheme(Theme::RosePineDawn),
            Action::Spawn("wt.exe -d \"C:\\My Dir\"".into()),
        ];
        for action in SIMPLE.iter().map(|(_, a, _)| a.clone()).chain(parametric) {
            assert_eq!(action.to_string().parse(), Ok(action));
        }
    }

    #[test]
    fn names_are_unique() {
        for (i, (name, action, _)) in SIMPLE.iter().enumerate() {
            for (other, other_action, _) in &SIMPLE[i + 1..] {
                assert_ne!(name, other);
                assert_ne!(action, other_action);
            }
        }
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "",
            "nope",
            "quit now",
            "focus-workspace",
            "focus-workspace 0",
            "focus-workspace 100",
            "focus-workspace -1",
            "resize-width 10",
            "resize-width NaN%",
            "resize-width +0%",
            "set-layout grid",
            "set-theme",
            "set-theme red",
            "spawn   ",
        ] {
            assert!(bad.parse::<Action>().is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn command_splitting() {
        assert_eq!(split_command("wt.exe"), ("wt.exe", ""));
        assert_eq!(split_command("  a.exe  -x  y "), ("a.exe", "-x  y"));
        assert_eq!(
            split_command(r#""C:\Program Files\a.exe" "b c""#),
            (r"C:\Program Files\a.exe", r#""b c""#)
        );
        assert_eq!(split_command("\"unclosed"), ("\"unclosed", ""));
    }
}
