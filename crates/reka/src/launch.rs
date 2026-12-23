//! Starts programs, on their own threads because the system may take its time.

use std::mem::size_of;
use std::time::Duration;

use reka_core::launcher::Launch;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};

pub fn start(launch: Launch) {
    in_background("launch", move || {
        if let Err(e) = open(&launch) {
            log::error!("could not open `{}` {}: {e}", launch.file, launch.arguments);
        }
    });
}

/// Like the Run dialog.
fn open(launch: &Launch) -> Result<()> {
    let (file, arguments) = (HSTRING::from(&launch.file), HSTRING::from(&launch.arguments));
    let home = std::env::var_os("USERPROFILE").map(HSTRING::from).unwrap_or_default();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if launch.elevated { w!("runas") } else { PCWSTR::null() },
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        lpDirectory: PCWSTR(home.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call, which SEE_MASK_NOASYNC makes synchronous.
    // Shell extensions need COM on this thread, which ends right after.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        ShellExecuteExW(&mut info)
    }
}

fn in_background(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::error!("could not start a thread: {e}");
    }
}

// ----- Clipboard -----

/// Another program may be using it: tries again for a while.
fn with_clipboard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    const ATTEMPTS: u32 = 30;
    let mut attempt = 0;
    // SAFETY: closed right after its use.
    unsafe {
        while let Err(e) = OpenClipboard(None) {
            attempt += 1;
            if attempt == ATTEMPTS {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = f();
        let _ = CloseClipboard();
        result
    }
}

pub fn copy(text: String) {
    in_background("copy", move || {
        if let Err(e) = with_clipboard(|| set_clipboard(&text)) {
            log::error!("could not copy a text: {e}");
        }
    });
}

fn set_clipboard(text: &str) -> Result<()> {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the memory has the size of the text. The clipboard owns it afterwards,
    // unless it refuses it.
    unsafe {
        EmptyClipboard()?;
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of_val(&text[..]))?;
        std::ptr::copy_nonoverlapping(text.as_ptr(), GlobalLock(memory).cast(), text.len());
        let _ = GlobalUnlock(memory);
        let result = SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0)));
        if result.is_err() {
            let _ = GlobalFree(Some(memory));
        }
        result.map(|_| ())
    }
}

/// The text of the clipboard, if there is one.
pub fn paste() -> Option<String> {
    let read = || {
        // SAFETY: a text of the clipboard ends with a zero, and stays valid until the
        // clipboard is closed.
        unsafe {
            let data = GetClipboardData(CF_UNICODETEXT.0.into())?;
            let memory = windows::Win32::Foundation::HGLOBAL(data.0);
            let text = PCWSTR(GlobalLock(memory).cast());
            let copy = if text.is_null() { Vec::new() } else { text.as_wide().to_vec() };
            let _ = GlobalUnlock(memory);
            Ok(String::from_utf16_lossy(&copy))
        }
    };
    with_clipboard(read).ok()
}
