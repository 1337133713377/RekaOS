//! `rekactl.exe`: command line of Reka.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows_main::main()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Reka only runs on Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
mod windows_main {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, ExitCode, Stdio};
    use std::time::{Duration, Instant};

    use reka::ipc::{self, Request, Response, Topic};
    use reka::shell::Shell;
    use reka::{autostart, files, session};
    use reka_core::{action, Action, Config};
    use windows::Win32::System::Threading::DETACHED_PROCESS;

    const HELP: &str = "\
Contrôle le gestionnaire de fenêtres Reka.

  rekactl start               lance Reka
  rekactl <action>            exécute une action, par exemple « focus-workspace 3 »
  rekactl actions             liste les actions
  rekactl get <sujet>         affiche l'état en JSON : windows, workspaces, monitors, bar, dock,
                              panel, theme, version
  rekactl check [fichier]     vérifie la configuration
  rekactl autostart <on|off>  lance ou non Reka à l'ouverture de session
  rekactl restore             remet en place les fenêtres perdues après un plantage
  rekactl --version";

    pub fn main() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("rekactl: {e}");
                ExitCode::FAILURE
            }
        }
    }

    fn run(args: &[&str]) -> Result<(), String> {
        match args {
            [] | ["help" | "--help" | "-h"] => println!("{HELP}"),
            ["--version" | "-V"] => println!("rekactl {}", env!("CARGO_PKG_VERSION")),
            ["actions"] => {
                for (usage, help) in action::catalog() {
                    println!("{usage:<36}{help}");
                }
            }
            ["start"] => start()?,
            ["check"] => check(files::config_path().map_err(|e| e.to_string())?)?,
            ["check", path] => check(path.into())?,
            ["autostart", "on"] => {
                autostart::enable(&reka_exe()?).map_err(|e| e.to_string())?;
                println!("Reka se lancera à l'ouverture de session.");
            }
            ["autostart", "off"] => {
                autostart::disable().map_err(|e| e.to_string())?;
                println!("Reka ne se lancera plus à l'ouverture de session.");
            }
            ["restore"] => restore()?,
            ["get", topic] => {
                let topic: Topic = serde_json::from_value((*topic).into()).map_err(|_| {
                    format!(
                        "sujet inconnu « {topic} » : windows, workspaces, monitors, bar, dock, panel, theme ou version"
                    )
                })?;
                let value = ask(&Request::Get(topic))?;
                println!("{}", serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?);
            }
            _ => {
                let text = args.join(" ");
                // Check here too, for a better error when Reka is not running.
                text.parse::<Action>().map_err(|e| format!("{e} (voir « rekactl --help »)"))?;
                ask(&Request::Action(text))?;
            }
        }
        Ok(())
    }

    fn ask(request: &Request) -> Result<serde_json::Value, String> {
        match ipc::request(request) {
            Ok(Response::Ok(value)) => Ok(value),
            Ok(Response::Error(e)) => Err(e),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err("Reka n'est pas lancé (rekactl start)".into())
            }
            Err(e) => Err(format!("Reka ne répond pas : {e}")),
        }
    }

    /// `reka.exe`, next to this program.
    fn reka_exe() -> Result<PathBuf, String> {
        let path = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("reka.exe");
        if path.exists() {
            Ok(path)
        } else {
            Err(format!("{} est introuvable", path.display()))
        }
    }

    fn start() -> Result<(), String> {
        let is_up = || ask(&Request::Get(Topic::Version)).is_ok();
        if is_up() {
            return Err("Reka est déjà lancé".into());
        }
        // Without our console, which would otherwise wait for it.
        let mut reka = Command::new(reka_exe()?)
            .creation_flags(DETACHED_PROCESS.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if is_up() {
                println!("Reka est lancé.");
                return Ok(());
            }
            if let Ok(Some(status)) = reka.try_wait() {
                return Err(format!(
                    "Reka s'est arrêté ({status}), voir %LOCALAPPDATA%\\reka\\reka.log"
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("Reka met trop de temps à démarrer, voir %LOCALAPPDATA%\\reka\\reka.log".into())
    }

    fn check(path: PathBuf) -> Result<(), String> {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        Config::parse(text).map_err(|e| format!("{}:\n{e}", path.display()))?;
        println!("{} : configuration valide.", path.display());
        Ok(())
    }

    fn restore() -> Result<(), String> {
        if ask(&Request::Get(Topic::Version)).is_ok() {
            return Err("Reka est lancé : « rekactl quit » remet déjà tout en place".into());
        }
        match session::recover(&Shell::connect()) {
            0 => println!("Rien à remettre en place."),
            n => println!("Fenêtres remises en place : {n}."),
        }
        Ok(())
    }
}
