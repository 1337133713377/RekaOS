//! Locking, sleeping, shutting down, and staying awake.

use std::io;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use reka_core::action::Power;
use windows::core::Error;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Power::{
    GetPwrCapabilities, SetSuspendState, SetThreadExecutionState, ES_CONTINUOUS,
    ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SYSTEM_POWER_CAPABILITIES,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND,
};

use crate::ui::tray;

static AWAKE: AtomicBool = AtomicBool::new(false);

/// Whether we keep the screen on and the computer awake.
pub fn is_awake() -> bool {
    AWAKE.load(Ordering::Acquire)
}

/// Lasts as long as the thread that calls this, or until it changes its mind.
pub fn toggle_awake() {
    let awake = !is_awake();
    let needs = if awake { ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { Default::default() };
    // SAFETY: no preconditions.
    let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | needs) };
    // That is how it fails.
    if previous.0 == 0 {
        log::error!("could not change when the computer sleeps");
        return;
    }
    log::info!("staying awake: {awake}");
    AWAKE.store(awake, Ordering::Release);
}

/// Does it from another thread: sleeping only returns once the computer wakes up.
pub fn run(power: Power) {
    log::info!("{power:?}");
    std::thread::spawn(move || {
        if let Err(e) = try_to(power) {
            crate::app::report(format!("Windows a refusé : {e}"));
        }
    });
}

fn try_to(power: Power) -> io::Result<()> {
    match power {
        // SAFETY: no preconditions.
        Power::Lock => Ok(unsafe { LockWorkStation() }?),
        Power::Sleep => Ok(sleep()?),
        Power::SignOut => shutdown(&["/l"]),
        Power::Restart => shutdown(&["/r", "/t", "0"]),
        // As the Start menu does. Applications can still ask to save what was not.
        Power::ShutDown => shutdown(&["/s", "/hybrid", "/t", "0"]),
    }
}

/// The program of Windows, which asks for the rights that this takes.
fn shutdown(arguments: &[&str]) -> io::Result<()> {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let program = std::path::Path::new(&windows).join(r"System32\shutdown.exe");
    let output =
        Command::new(program).args(arguments).creation_flags(CREATE_NO_WINDOW.0).output()?;
    if output.status.success() {
        Ok(())
    } else {
        // In the code page of the console: only good for the log.
        log::error!("shutdown: {}", String::from_utf8_lossy(&output.stderr));
        Err(io::Error::other(output.status.to_string()))
    }
}

fn sleep() -> windows::core::Result<()> {
    let mut can = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: the output is writable.
    let known = unsafe { GetPwrCapabilities(&mut can) } != 0;
    if known && can.AoAc != 0 && can.SystemS3 == 0 {
        // Recent laptops sleep when the screen is off, and have no other way.
        const OFF: isize = 2;
        // SAFETY: the name is null-terminated, and the message has no pointers.
        return unsafe {
            let window = FindWindowW(tray::CLASS, None)?;
            let command = WPARAM(SC_MONITORPOWER as usize);
            PostMessageW(Some(window), WM_SYSCOMMAND, command, LPARAM(OFF))
        };
    }
    // SAFETY: no preconditions.
    if unsafe { SetSuspendState(0, 0, 0) } != 0 {
        Ok(())
    } else {
        Err(Error::from_thread())
    }
}
