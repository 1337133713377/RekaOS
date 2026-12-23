//! Runs the commands of the modules of the user, each one in its own thread.

use std::collections::BTreeMap;
use std::io::Read;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

use reka_core::bar::{BarOptions, Custom, Module};
use windows::core::Result;
use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW};

/// Longest time that a command can take.
const PATIENCE: Duration = Duration::from_secs(20);
/// Enough for one line. What comes after is not read.
const LONGEST: u64 = 16 * 1024;

/// The threads. A thread ends when its sender is dropped.
#[derive(Default)]
pub struct Commands {
    running: BTreeMap<&'static str, (Custom, Sender<()>)>,
}

impl Commands {
    /// Runs the commands that the bar shows, and only them. Tells `publish` what they say.
    pub fn watch(&mut self, options: Option<&BarOptions>, publish: fn(&'static str, String)) {
        let wanted: BTreeMap<&'static str, &Custom> = options
            .into_iter()
            .flat_map(|options| {
                options.modules().filter_map(|module| match module {
                    Module::Custom(name) => Some((name, options.custom.get(name)?)),
                    _ => None,
                })
            })
            .collect();
        self.running.retain(|name, (custom, _)| wanted.get(name) == Some(&&*custom));
        for (name, custom) in wanted {
            if self.running.contains_key(name) {
                continue;
            }
            match start(name, custom.clone(), publish) {
                Ok(sender) => {
                    self.running.insert(name, (custom.clone(), sender));
                }
                Err(e) => log::error!("could not start a thread: {e}"),
            }
        }
    }

    /// Runs a command right now.
    pub fn refresh(&self, name: &str) {
        if let Some((_, sender)) = self.running.get(name) {
            let _ = sender.send(());
        }
    }
}

fn start(
    name: &'static str,
    custom: Custom,
    publish: fn(&'static str, String),
) -> std::io::Result<Sender<()>> {
    let (sender, asked) = mpsc::channel();
    let interval = Duration::from_secs(custom.interval.into());
    std::thread::Builder::new().name(format!("command {name}")).spawn(move || {
        let mut last_error = String::new();
        loop {
            let text = run(&custom.command, PATIENCE).unwrap_or_else(|e| {
                // Once: this may happen every second.
                if e != last_error {
                    log::warn!("bar.custom.{name}: {e}");
                    last_error = e;
                }
                String::new()
            });
            // Impatient people click more than once.
            let is_wanted = loop {
                match asked.try_recv() {
                    Ok(()) => {}
                    Err(TryRecvError::Empty) => break true,
                    Err(TryRecvError::Disconnected) => break false,
                }
            };
            if !is_wanted {
                return;
            }
            publish(name, text);
            if asked.recv_timeout(interval) == Err(RecvTimeoutError::Disconnected) {
                return;
            }
        }
    })?;
    Ok(sender)
}

/// The first line that a command writes. It is stopped, with everything that it started, once
/// it has taken too long.
fn run(command: &str, patience: Duration) -> std::result::Result<String, String> {
    let shell = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
    // With these options, the command is what is between the first and the last quotes.
    let mut child = Command::new(shell)
        .raw_arg(format!("/d /s /c \"{command}\""))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| e.to_string())?;
    let job = Job::new(&child).map_err(|e| {
        let _ = child.kill();
        e.to_string()
    })?;
    let process = child.as_handle().try_clone_to_owned().map_err(|e| e.to_string())?;
    let watch = std::thread::spawn(move || {
        // SAFETY: the handle is open for as long as this thread needs it.
        let result = unsafe {
            WaitForSingleObject(HANDLE(process.as_raw_handle()), patience.as_millis() as u32)
        };
        // Also ends what outlives the command, and would keep its output open.
        job.stop();
        result == WAIT_TIMEOUT
    });
    let mut output = Vec::new();
    let read = child.stdout.take().map(|stdout| stdout.take(LONGEST).read_to_end(&mut output));
    let status = child.wait().map_err(|e| e.to_string())?;
    if watch.join().unwrap_or(false) {
        return Err(format!("stopped after {} seconds", patience.as_secs()));
    }
    if let Some(Err(e)) = read {
        return Err(e.to_string());
    }
    if !status.success() {
        return Err(format!("failed: {status}"));
    }
    let text = decode(&output);
    Ok(text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().to_owned())
}

/// Most programs write in the code page of terminals, and modern ones in UTF-8.
fn decode(output: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(output) {
        return text.trim_start_matches('\u{feff}').to_owned();
    }
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let mut units = vec![0u16; output.len()];
    // SAFETY: both lengths are passed along. There is at most one unit per byte.
    let length = unsafe { MultiByteToWideChar(CP_OEMCP, flags, output, Some(&mut units)) };
    String::from_utf16_lossy(&units[..usize::try_from(length).unwrap_or(0)])
}

/// Holds a process and those that it starts. They all end with it, even if Reka crashes.
struct Job(OwnedHandle);

impl Job {
    fn new(child: &std::process::Child) -> Result<Self> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the new handle is ours. The structure is the one that goes with the class,
        // and its size is passed along. The process is open for as long as `child`.
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let owned = Self(OwnedHandle::from_raw_handle(job.0));
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;
            AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()))?;
            Ok(owned)
        }
    }

    fn stop(&self) {
        // SAFETY: the handle is open for as long as `self`.
        let _ = unsafe { TerminateJobObject(HANDLE(self.0.as_raw_handle()), 1) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn commands_are_read() {
        let run = |command: &str| run(command, Duration::from_secs(10));
        assert_eq!(run("echo hello"), Ok("hello".into()));
        assert_eq!(run("echo.&& echo   second line&& echo third"), Ok("second line".into()));
        assert_eq!(run("echo \"with quotes\""), Ok("\"with quotes\"".into()));
        assert_eq!(run("rem"), Ok(String::new()));
        assert!(run("exit 3").unwrap_err().contains('3'));
        assert!(run("this-does-not-exist").is_err());
    }

    #[test]
    fn slow_commands_are_stopped() {
        let start = Instant::now();
        let error = run("ping -n 30 127.0.0.1 > nul", Duration::from_millis(300)).unwrap_err();
        assert!(error.contains("stopped"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn output_is_decoded() {
        assert_eq!(decode("12 °C".as_bytes()), "12 °C");
        assert_eq!(decode(b"\xef\xbb\xbfok"), "ok");
        // Not UTF-8: whatever it means here, it is one character.
        assert_eq!(decode(b"caf\x82").chars().count(), 4);
    }
}
