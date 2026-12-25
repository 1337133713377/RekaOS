//! Control channel used by `rekactl`: a named pipe, private to the session, carrying
//! one JSON line each way per connection.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

use crate::{send, window, Event};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    /// Same text as in key bindings.
    Action(String),
    Get(Topic),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Topic {
    Windows,
    Workspaces,
    Monitors,
    Bar,
    Dock,
    /// The panel that is open over the rest.
    Panel,
    /// The current theme and its colors, for other programs to use the same.
    Theme,
    Version,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Response {
    Ok(serde_json::Value),
    Error(String),
}

/// Far more than any request needs.
const MAX_REQUEST: u64 = 64 * 1024;
const BUFFER: u32 = 64 * 1024;

fn pipe_name() -> String {
    let mut session = 0;
    // SAFETY: `session` is writable. It stays 0 on failure, consistently for the
    // client and the server.
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    format!(r"\\.\pipe\reka-{session}")
}

/// Starts answering clients in the background.
pub fn serve() -> io::Result<()> {
    // Creating the first instance here reports name conflicts to the caller.
    let first = create_pipe(true)?;
    std::thread::Builder::new().name("ipc".into()).spawn(move || accept(first)).map(drop)
}

fn create_pipe(first: bool) -> io::Result<File> {
    let mut access = PIPE_ACCESS_DUPLEX;
    if first {
        access |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: the name is null-terminated. The default security only lets this user
    // and administrators write. On success, we own the handle and give it to `File`.
    unsafe {
        let handle = CreateNamedPipeW(
            &HSTRING::from(pipe_name()),
            access,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            None,
        );
        if handle.is_invalid() {
            return Err(window::last_error().into());
        }
        Ok(File::from_raw_handle(handle.0))
    }
}

fn accept(first: File) {
    use std::os::windows::io::AsRawHandle;
    let mut pipe = first;
    loop {
        // SAFETY: the handle is a pipe we own, opened for synchronous use.
        let connected = unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) };
        let connected = match connected {
            // The client was faster than us.
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(()),
            other => other,
        };
        // Have the next instance ready before answering this one.
        let next = loop {
            match create_pipe(false) {
                Ok(next) => break next,
                Err(e) => {
                    log::error!("could not create a pipe: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        };
        let client = std::mem::replace(&mut pipe, next);
        if connected.is_ok() {
            // One thread each, so that a stuck client does not block the others.
            let answer = move || {
                if let Err(e) = answer(client) {
                    log::debug!("client error: {e}");
                }
            };
            if let Err(e) = std::thread::Builder::new().name("ipc-client".into()).spawn(answer) {
                log::error!("could not answer a client: {e}");
            }
        }
    }
}

fn answer(client: File) -> io::Result<()> {
    let mut line = String::new();
    BufReader::new((&client).take(MAX_REQUEST)).read_line(&mut line)?;
    let response = match serde_json::from_str(&line) {
        Ok(request) => forward(request),
        Err(e) => Response::Error(format!("invalid request: {e}")),
    };
    let mut text = serde_json::to_string(&response)?;
    text.push('\n');
    (&client).write_all(text.as_bytes())?;
    // Waits until the client has read everything: closing the pipe discards the rest.
    client.sync_all()
}

fn forward(request: Request) -> Response {
    let (sender, receiver) = mpsc::channel();
    send(Event::Request(request, sender));
    receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|_| Response::Error("the window manager did not answer".into()))
}

/// Sends a request to the running window manager.
pub fn request(request: &Request) -> io::Result<Response> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(pipe_name()) {
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => break other?,
        }
    };
    let mut text = serde_json::to_string(request)?;
    text.push('\n');
    pipe.write_all(text.as_bytes())?;
    let mut line = String::new();
    BufReader::new(pipe).read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}
