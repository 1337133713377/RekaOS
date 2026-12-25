//! What applications are called, and which windows belong to each of them.

use std::sync::Arc;

use crate::wm::WindowId;

/// A window that is open, wherever it is.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenWindow {
    pub id: WindowId,
    pub title: String,
    pub workspace: u8,
    pub focused: bool,
    pub minimized: bool,
    /// How many windows had the focus since it had it.
    pub rank: usize,
}

/// An application with windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    /// What has its icon, for the shell of the system.
    pub program: Arc<str>,
    /// In the order in which they appeared.
    pub windows: Vec<OpenWindow>,
}

impl Running {
    /// The window that someone who wants this application would like to see: the last one that
    /// had the focus, or the next one if it still has it.
    pub fn wanted(&self) -> Option<WindowId> {
        let shown: Vec<&OpenWindow> = self.windows.iter().filter(|w| !w.minimized).collect();
        if let Some(n) = shown.iter().position(|w| w.focused) {
            return Some(shown[(n + 1) % shown.len()].id);
        }
        let last = shown.into_iter().min_by_key(|w| w.rank);
        last.or_else(|| self.windows.iter().min_by_key(|w| w.rank)).map(|w| w.id)
    }

    /// When it was used, among the others: the lowest is the last one.
    pub fn rank(&self) -> usize {
        self.windows.iter().map(|w| w.rank).min().unwrap_or(usize::MAX)
    }
}

/// Puts the windows of each program together. Applications stay in the order in which their
/// first window appeared.
pub fn group(windows: impl IntoIterator<Item = (Arc<str>, OpenWindow)>) -> Vec<Running> {
    let mut all: Vec<Running> = Vec::new();
    for (program, window) in windows {
        match all.iter_mut().find(|app| is_same(&app.program, &program)) {
            Some(app) => app.windows.push(window),
            None => all.push(Running { program, windows: vec![window] }),
        }
    }
    all
}

/// Whether both are the same program: the system does not care about capital letters.
pub fn is_same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.to_lowercase() == b.to_lowercase()
}

/// The end of what the shell calls a program, in lower case.
fn file_of(id: &str) -> String {
    id.rsplit(['\\', '/']).next().unwrap_or(id).to_lowercase()
}

/// What a program of Windows would be called on another desktop, if it has a counterpart there.
pub fn known_name(id: &str) -> Option<&'static str> {
    let file = file_of(id);
    let packages = [
        ("microsoft.windows.explorer", "Finder"),
        ("windows.immersivecontrolpanel", "Réglages Système"),
        ("microsoft.windowsterminal", "Terminal"),
        ("microsoft.windowscalculator", "Calculette"),
        ("microsoft.windowsalarms", "Horloge"),
        ("microsoft.windowsmaps", "Plans"),
        ("microsoft.bingweather", "Météo"),
        ("microsoft.microsoftstickynotes", "Aide-mémoire"),
        ("microsoft.windowssoundrecorder", "Dictaphone"),
        ("microsoft.screensketch", "Capture d’écran"),
        ("microsoft.zunemusic", "Musique"),
    ];
    if let Some((_, name)) = packages.iter().find(|(package, _)| file.starts_with(package)) {
        return Some(name);
    }
    Some(match file.as_str() {
        "explorer.exe" => "Finder",
        "systemsettings.exe" => "Réglages Système",
        "windowsterminal.exe" | "wt.exe" | "cmd.exe" | "conhost.exe" => "Terminal",
        "powershell.exe" | "pwsh.exe" => "PowerShell",
        "calc.exe" | "calculatorapp.exe" | "win32calc.exe" => "Calculette",
        "taskmgr.exe" => "Moniteur d’activité",
        "snippingtool.exe" => "Capture d’écran",
        "reka:apps" => "Launchpad",
        "reka:overview" => "Mission Control",
        "reka:downloads" => "Téléchargements",
        "reka:trash" | "reka:trash-full" => "Corbeille",
        "reka.exe" => "Reka",
        _ => return None,
    })
}

/// What to call a program until it says its name: its file, with a capital letter.
pub fn guessed_name(id: &str) -> String {
    let last = id.rsplit(['\\', '/']).next().unwrap_or(id);
    let stem = match last.split_once('_') {
        // `Publisher.Name_hash!Application`
        Some((package, _)) if last.contains('!') => {
            package.rsplit_once('.').map_or(package, |(_, name)| name)
        }
        _ => last.rsplit_once('.').map_or(last, |(stem, _)| stem),
    };
    let mut letters = stem.chars();
    letters.next().map_or_else(String::new, |c| c.to_uppercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Used in the order of their numbers, the largest one last.
    fn window(id: i64, focused: bool, minimized: bool) -> OpenWindow {
        let rank = 100 - id as usize;
        let title = id.to_string();
        OpenWindow { id: WindowId(id), title, workspace: 1, focused, minimized, rank }
    }

    #[test]
    fn windows_go_together() {
        let a: Arc<str> = r"C:\A.exe".into();
        let same: Arc<str> = r"c:\a.EXE".into();
        let b: Arc<str> = r"C:\b.exe".into();
        let apps = group([
            (a.clone(), window(1, false, false)),
            (b, window(2, false, false)),
            (same, window(3, true, false)),
        ]);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].windows.iter().map(|w| w.id.0).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(apps[0].program, a);
    }

    #[test]
    fn the_window_that_is_wanted() {
        let app = |windows| Running { program: "a".into(), windows };
        assert_eq!(app(vec![]).wanted(), None);
        let (one, two) = (window(1, false, false), window(2, false, false));
        assert_eq!(app(vec![one.clone(), two.clone()]).wanted(), Some(WindowId(2)));
        assert_eq!(app(vec![one.clone(), two.clone()]).rank(), 98);
        // The next one, then the first one again.
        let focused = window(3, true, false);
        let wanted = app(vec![one.clone(), focused.clone(), two.clone()]).wanted();
        assert_eq!(wanted, Some(WindowId(2)));
        assert_eq!(app(vec![one, two, focused]).wanted(), Some(WindowId(1)));
        // Minimized ones only when there is nothing else.
        let (hidden, last) = (window(4, false, true), window(5, false, true));
        assert_eq!(app(vec![hidden.clone(), last.clone()]).wanted(), Some(WindowId(5)));
        assert_eq!(app(vec![hidden, window(6, true, false), last]).wanted(), Some(WindowId(6)));
    }

    #[test]
    fn names() {
        assert_eq!(known_name(r"C:\WINDOWS\Explorer.EXE"), Some("Finder"));
        let calculator = r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(known_name(calculator), Some("Calculette"));
        assert_eq!(guessed_name(calculator), "WindowsCalculator");
        assert_eq!(known_name(r"C:\Program Files\Vendor\app.exe"), None);
        assert_eq!(guessed_name(r"C:\Program Files\Vendor\élan.exe"), "Élan");
        assert_eq!((guessed_name("x"), guessed_name("")), ("X".into(), String::new()));
    }
}
