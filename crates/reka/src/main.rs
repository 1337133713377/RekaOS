//! `reka.exe`: the window manager. See `rekactl.exe` for its command line.

#![cfg_attr(windows, windows_subsystem = "windows")]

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
    use std::process::ExitCode;
    use std::sync::mpsc;

    use reka::app::{show_error, App};
    use reka::shell::Shell;
    use reka::{files, ipc, keyboard, listener, logger, mouse, programs, session, ui};
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };

    pub fn main() -> ExitCode {
        // SAFETY: first call of the program, before any window exists. Fails before
        // Windows 10 1703, where coordinates would just be virtualized.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [] => {}
            ["--watchdog", pid] => {
                if let Ok(pid) = pid.parse() {
                    session::watch(pid);
                }
                return ExitCode::SUCCESS;
            }
            [programs::ARGUMENT] => {
                // Fails when the one that asks is gone.
                return programs::serve().map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS);
            }
            _ => {
                show_error("reka.exe ne prend pas d'argument. Utilisez rekactl.exe.");
                return ExitCode::FAILURE;
            }
        }
        if !claim_session() {
            show_error("Reka est déjà lancé.");
            return ExitCode::FAILURE;
        }
        match run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log::error!("{e}");
                show_error(&format!("Reka n'a pas pu démarrer :\n{e}"));
                ExitCode::FAILURE
            }
        }
    }

    /// Only one instance may run per Windows session.
    fn claim_session() -> bool {
        // SAFETY: the name is a null-terminated constant. The handle is deliberately
        // never closed: the system releases it when the process ends.
        unsafe {
            CreateMutexW(None, false, w!(r"Local\RekaWindowManager")).is_ok()
                && GetLastError() != ERROR_ALREADY_EXISTS
        }
    }

    fn run() -> Result<(), String> {
        let data = files::data_dir().map_err(|e| e.to_string())?;
        // A window manager without a log is still useful.
        let _ = logger::init(&data);
        log::info!("Reka {}", env!("CARGO_PKG_VERSION"));

        let config_path = files::config_path().map_err(|e| e.to_string())?;
        let (sender, events) = mpsc::channel();
        reka::set_event_sink(sender);
        // Before looking at the open windows, so that none is missed.
        listener::listen().map_err(|e| format!("cannot listen to window events: {e}"))?;
        if let Err(e) = session::spawn_watchdog() {
            log::warn!("no crash recovery, the watchdog did not start: {e}");
        }

        let manager = std::thread::Builder::new()
            .name("manager".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| {
                    let app = App::new(events, config_path)?;
                    // Only accept input once there is someone to handle it.
                    if let Err(e) = ipc::serve() {
                        log::error!("rekactl will not work: {e}");
                    }
                    for start in [keyboard::start, mouse::start] {
                        start().map_err(|e| format!("cannot start a thread: {e}"))?;
                    }
                    if let Err(e) = ui::start() {
                        log::error!("no status bar: {e}");
                    }
                    app.run();
                    Ok(())
                });
                ui::stop();
                listener::stop();
                result.unwrap_or_else(|_| {
                    let restored = session::recover(&Shell::connect());
                    Err(format!(
                        "erreur interne. {restored} fenêtres ont été remises en place ; \
                         le détail est dans reka.log."
                    ))
                })
            })
            .map_err(|e| e.to_string())?;

        listener::pump_messages();
        manager.join().unwrap_or_else(|_| Err("the manager thread crashed".into()))
    }
}
