//! What makes sound, how loud it is, and where it goes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::bar::{Command, Volume};

/// What can be louder or quieter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Everything.
    Master,
    /// An application, designated by its program. Empty for the sounds of the system.
    App(Arc<str>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mixer {
    /// Where sound can go.
    pub outputs: Vec<Output>,
    /// `None` when it goes nowhere.
    pub master: Option<Volume>,
    pub apps: Vec<App>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// For the system.
    pub id: Arc<str>,
    pub name: String,
    /// Sound goes there.
    pub used: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// It has the icon too.
    pub program: Arc<str>,
    pub name: String,
    pub volume: Volume,
}

/// A line that does something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Volume(Target),
    Output(Arc<str>),
    /// Those of the system.
    Settings,
}

impl Mixer {
    /// Sorts everything, and shows each application once.
    pub fn new(mut outputs: Vec<Output>, master: Option<Volume>, mut apps: Vec<App>) -> Self {
        outputs.sort_by_cached_key(|output| (output.name.to_lowercase(), output.id.clone()));
        // The sounds of the system come last.
        apps.sort_by_cached_key(|app| {
            (app.program.is_empty(), app.name.to_lowercase(), app.program.clone())
        });
        apps.dedup_by(|a, b| a.program == b.program);
        Self { outputs, master, apps }
    }

    /// In the order of the panel. The choice of the output is only there when there is one.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.master.is_some() {
            rows.push(Row::Volume(Target::Master));
            rows.extend(self.apps.iter().map(|app| Row::Volume(Target::App(app.program.clone()))));
        }
        if self.outputs.len() > 1 {
            rows.extend(self.outputs.iter().map(|output| Row::Output(output.id.clone())));
        }
        rows.push(Row::Settings);
        rows
    }

    pub fn volume(&self, target: &Target) -> Option<Volume> {
        match target {
            Target::Master => self.master,
            Target::App(program) => {
                self.apps.iter().find(|app| app.program == *program).map(|app| app.volume)
            }
        }
    }

    /// Where sound goes.
    pub fn output(&self) -> Option<&Output> {
        self.outputs.iter().find(|output| output.used)
    }

    fn set(&mut self, target: &Target, volume: Volume) {
        let known = match target {
            Target::Master => self.master.as_mut(),
            Target::App(program) => {
                self.apps.iter_mut().find(|app| app.program == *program).map(|app| &mut app.volume)
            }
        };
        if let Some(known) = known {
            *known = volume;
        }
    }
}

/// How long the system may take to say what it did.
const PATIENCE: Duration = Duration::from_millis(600);

/// The mixer as it will be once the system has done what was asked: what the mouse drags must
/// not wait for it, nor come back.
#[derive(Clone, Debug, Default)]
pub struct Eager {
    known: Mixer,
    asked: Option<(Target, Volume, Instant)>,
}

impl Eager {
    pub fn update(&mut self, mixer: &Mixer) {
        self.known.clone_from(mixer);
    }

    pub fn mixer(&self, now: Instant) -> Mixer {
        let mut mixer = self.known.clone();
        if let Some((target, volume, _)) = self.asked.as_ref().filter(|(.., until)| now < *until) {
            mixer.set(target, *volume);
        }
        mixer
    }

    /// Whether [`mixer`](Self::mixer) will change without an update.
    pub fn is_waiting(&self, now: Instant) -> bool {
        self.asked.as_ref().is_some_and(|(.., until)| now < *until)
    }

    fn set(&mut self, target: &Target, volume: Volume, now: Instant) -> Option<Command> {
        let before = self.mixer(now).volume(target)?;
        (volume != before).then(|| {
            self.asked = Some((target.clone(), volume, now + PATIENCE));
            Command::SetVolume(target.clone(), volume)
        })
    }

    pub fn set_percent(&mut self, target: &Target, percent: u8, now: Instant) -> Option<Command> {
        let percent = percent.min(100);
        let before = self.mixer(now).volume(target)?;
        // As the keys of keyboards do.
        let muted = before.muted && percent <= before.percent;
        self.set(target, Volume { percent, muted }, now)
    }

    pub fn change_percent(&mut self, target: &Target, by: i8, now: Instant) -> Option<Command> {
        let percent = self.mixer(now).volume(target)?.percent;
        self.set_percent(target, percent.saturating_add_signed(by), now)
    }

    pub fn toggle_mute(&mut self, target: &Target, now: Instant) -> Option<Command> {
        let before = self.mixer(now).volume(target)?;
        self.set(target, Volume { muted: !before.muted, ..before }, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(percent: u8, muted: bool) -> Volume {
        Volume { percent, muted }
    }

    fn app(name: &str, percent: u8) -> App {
        let program = if name == "System" { String::new() } else { format!("{name}.exe") };
        App { program: program.into(), name: name.into(), volume: volume(percent, false) }
    }

    fn output(name: &str, used: bool) -> Output {
        Output { id: format!("id of {name}").into(), name: name.into(), used }
    }

    fn mixer() -> Mixer {
        let apps = vec![app("System", 100), app("spotify", 80), app("Discord", 50)];
        Mixer::new(vec![output("Speakers", true)], Some(volume(40, false)), apps)
    }

    #[test]
    fn rows_are_sorted() {
        let names = |mixer: &Mixer| {
            let name = |row: Row| match row {
                Row::Volume(Target::Master) => "master".to_owned(),
                Row::Volume(Target::App(program)) => program.to_string(),
                Row::Output(id) => id.to_string(),
                Row::Settings => "settings".to_owned(),
            };
            mixer.rows().into_iter().map(name).collect::<Vec<_>>()
        };
        let mut mixer = mixer();
        assert_eq!(names(&mixer), ["master", "Discord.exe", "spotify.exe", "", "settings"]);
        // A second output can be chosen.
        mixer.outputs.push(output("Headphones", false));
        let mixer = Mixer::new(mixer.outputs, None, Vec::new());
        assert_eq!(names(&mixer), ["id of Headphones", "id of Speakers", "settings"]);
        assert_eq!(mixer.output().unwrap().name, "Speakers");
        assert_eq!(names(&Mixer::default()), ["settings"]);
    }

    #[test]
    fn applications_are_there_once() {
        let mixer = Mixer::new(Vec::new(), None, vec![app("a", 10), app("b", 20), app("a", 30)]);
        assert_eq!(mixer.apps, [app("a", 10), app("b", 20)]);
    }

    #[test]
    fn what_was_asked_is_shown_at_once() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let discord = Target::App("Discord.exe".into());
        let mut eager = Eager::default();
        eager.update(&mixer());
        let percent = |eager: &Eager, at| eager.mixer(at).volume(&discord).unwrap().percent;

        let command = eager.set_percent(&discord, 65, start);
        assert_eq!(command, Some(Command::SetVolume(discord.clone(), volume(65, false))));
        assert_eq!(percent(&eager, start), 65);
        // Not twice.
        assert_eq!(eager.set_percent(&discord, 65, start), None);
        // What the system said before knowing about it does not matter.
        eager.update(&mixer());
        assert_eq!(percent(&eager, later(100)), 65);
        assert!(eager.is_waiting(later(100)));
        // It did not want to.
        assert_eq!(percent(&eager, later(1000)), 50);
        assert!(!eager.is_waiting(later(1000)));

        assert_eq!(
            eager.change_percent(&discord, -60, later(1000)),
            Some(Command::SetVolume(discord.clone(), volume(0, false)))
        );
        assert_eq!(eager.change_percent(&discord, -5, later(1000)), None);
        assert_eq!(eager.set_percent(&Target::App("gone.exe".into()), 5, start), None);
    }

    #[test]
    fn louder_means_not_muted() {
        let now = Instant::now();
        let master = Target::Master;
        let mut eager = Eager::default();
        eager.update(&mixer());
        let shown = |eager: &Eager| eager.mixer(now).volume(&Target::Master).unwrap();
        let muted = Command::SetVolume(Target::Master, volume(40, true));
        assert_eq!(eager.toggle_mute(&master, now), Some(muted));
        assert_eq!(shown(&eager), volume(40, true));
        eager.change_percent(&master, -5, now);
        assert_eq!(shown(&eager), volume(35, true));
        eager.change_percent(&master, 5, now);
        assert_eq!(shown(&eager), volume(40, false));
    }
}
