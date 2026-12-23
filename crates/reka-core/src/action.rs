//! User actions, with the textual form shared by key bindings and `rekactl`.

use std::fmt;
use std::str::FromStr;

use crate::geometry::Direction::{self, Down, Left, Right, Up};
use crate::layout::LayoutKind;

/// Workspaces are numbered from 1 to this.
pub const MAX_WORKSPACE: u8 = 99;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    // Focus
    Focus(Direction),
    FocusColumnFirst,
    FocusColumnLast,
    FocusMonitor(Direction),
    SwitchFocusFloating,
    // Moving windows
    Move(Direction),
    ConsumeOrExpelLeft,
    ConsumeOrExpelRight,
    MoveToMonitor(Direction),
    // Sizes and layout
    CycleWidth,
    MaximizeColumn,
    ResizeWidth(f64),
    ResizeHeight(f64),
    ToggleSplit,
    ToggleLayout,
    SetLayout(LayoutKind),
    // Window state
    ToggleFloating,
    ToggleFullscreen,
    CloseWindow,
    // Workspaces
    FocusWorkspace(u8),
    FocusWorkspaceNext,
    FocusWorkspacePrev,
    FocusWorkspaceLast,
    MoveToWorkspace(u8),
    MoveToWorkspaceSilent(u8),
    MoveWorkspaceToMonitor(Direction),
    // Session
    Spawn(String),
    ReloadConfig,
    ToggleBar,
    ToggleBinds,
    Quit,
}

/// Every action without a free parameter: name, value, description.
const SIMPLE: &[(&str, Action, &str)] = &[
    ("focus-left", Action::Focus(Left), "focus the window (or monitor) on the left"),
    ("focus-right", Action::Focus(Right), "focus the window (or monitor) on the right"),
    ("focus-up", Action::Focus(Up), "focus the window (or monitor) above"),
    ("focus-down", Action::Focus(Down), "focus the window (or monitor) below"),
    ("focus-column-first", Action::FocusColumnFirst, "focus the first column (scrolling)"),
    ("focus-column-last", Action::FocusColumnLast, "focus the last column (scrolling)"),
    ("focus-monitor-left", Action::FocusMonitor(Left), "focus the monitor on the left"),
    ("focus-monitor-right", Action::FocusMonitor(Right), "focus the monitor on the right"),
    ("focus-monitor-up", Action::FocusMonitor(Up), "focus the monitor above"),
    ("focus-monitor-down", Action::FocusMonitor(Down), "focus the monitor below"),
    (
        "switch-focus-floating",
        Action::SwitchFocusFloating,
        "switch focus between tiled and floating windows",
    ),
    ("move-left", Action::Move(Left), "move the column (scrolling) or window (dwindle) left"),
    ("move-right", Action::Move(Right), "move the column (scrolling) or window (dwindle) right"),
    ("move-up", Action::Move(Up), "move the window up"),
    ("move-down", Action::Move(Down), "move the window down"),
    (
        "consume-or-expel-left",
        Action::ConsumeOrExpelLeft,
        "stack into the left column, or leave the stack to the left (scrolling)",
    ),
    (
        "consume-or-expel-right",
        Action::ConsumeOrExpelRight,
        "stack into the right column, or leave the stack to the right (scrolling)",
    ),
    (
        "move-to-monitor-left",
        Action::MoveToMonitor(Left),
        "send the window to the monitor on the left",
    ),
    (
        "move-to-monitor-right",
        Action::MoveToMonitor(Right),
        "send the window to the monitor on the right",
    ),
    ("move-to-monitor-up", Action::MoveToMonitor(Up), "send the window to the monitor above"),
    ("move-to-monitor-down", Action::MoveToMonitor(Down), "send the window to the monitor below"),
    ("cycle-width", Action::CycleWidth, "cycle the column through the preset widths (scrolling)"),
    ("maximize-column", Action::MaximizeColumn, "toggle full width for the column (scrolling)"),
    (
        "toggle-split",
        Action::ToggleSplit,
        "switch the split between side by side and stacked (dwindle)",
    ),
    ("toggle-layout", Action::ToggleLayout, "switch the workspace between scrolling and dwindle"),
    ("toggle-floating", Action::ToggleFloating, "toggle floating for the focused window"),
    ("toggle-fullscreen", Action::ToggleFullscreen, "toggle fullscreen for the focused window"),
    ("close-window", Action::CloseWindow, "ask the focused window to close"),
    (
        "focus-workspace-next",
        Action::FocusWorkspaceNext,
        "go to the next workspace of this monitor",
    ),
    (
        "focus-workspace-prev",
        Action::FocusWorkspacePrev,
        "go to the previous workspace of this monitor",
    ),
    ("focus-workspace-last", Action::FocusWorkspaceLast, "go back to the last focused workspace"),
    (
        "move-workspace-to-monitor-left",
        Action::MoveWorkspaceToMonitor(Left),
        "send the workspace to the monitor on the left",
    ),
    (
        "move-workspace-to-monitor-right",
        Action::MoveWorkspaceToMonitor(Right),
        "send the workspace to the monitor on the right",
    ),
    (
        "move-workspace-to-monitor-up",
        Action::MoveWorkspaceToMonitor(Up),
        "send the workspace to the monitor above",
    ),
    (
        "move-workspace-to-monitor-down",
        Action::MoveWorkspaceToMonitor(Down),
        "send the workspace to the monitor below",
    ),
    ("reload-config", Action::ReloadConfig, "reload the configuration file"),
    ("toggle-bar", Action::ToggleBar, "show or hide the status bar"),
    ("toggle-binds", Action::ToggleBinds, "suspend or resume every other key binding"),
    ("quit", Action::Quit, "restore every window and exit"),
];

/// Actions taking a parameter: usage, description.
const PARAMETRIC: &[(&str, &str)] = &[
    ("resize-width <±N%>", "grow or shrink the window horizontally"),
    ("resize-height <±N%>", "grow or shrink the window vertically"),
    ("set-layout <scrolling|dwindle>", "set the layout of the workspace"),
    ("focus-workspace <1-99>", "go to a workspace, creating it if needed"),
    ("move-to-workspace <1-99>", "send the window to a workspace and follow it"),
    ("move-to-workspace-silent <1-99>", "send the window to a workspace without following"),
    ("spawn <command...>", "launch a program, a document or a URL"),
];

/// `(usage, description)` of every action, for help output.
pub fn catalog() -> impl Iterator<Item = (&'static str, &'static str)> {
    SIMPLE.iter().map(|(name, _, help)| (*name, *help)).chain(PARAMETRIC.iter().copied())
}

impl Action {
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
        )
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResizeWidth(d) => write!(f, "resize-width {:+}%", d * 100.0),
            Self::ResizeHeight(d) => write!(f, "resize-height {:+}%", d * 100.0),
            Self::SetLayout(kind) => write!(f, "set-layout {kind}"),
            Self::FocusWorkspace(n) => write!(f, "focus-workspace {n}"),
            Self::MoveToWorkspace(n) => write!(f, "move-to-workspace {n}"),
            Self::MoveToWorkspaceSilent(n) => write!(f, "move-to-workspace-silent {n}"),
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
            "focus-workspace" => Ok(Self::FocusWorkspace(workspace(name, arg)?)),
            "move-to-workspace" => Ok(Self::MoveToWorkspace(workspace(name, arg)?)),
            "move-to-workspace-silent" => Ok(Self::MoveToWorkspaceSilent(workspace(name, arg)?)),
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
            Action::FocusWorkspace(1),
            Action::MoveToWorkspace(99),
            Action::MoveToWorkspaceSilent(10),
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
