//! Starting with the Windows session, through the current user's `Run` key.

use std::io;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Reka");

pub fn enable(exe: &std::path::Path) -> io::Result<()> {
    let command = HSTRING::from(format!("\"{}\"", exe.display()));
    let size = (command.len() + 1) * size_of::<u16>();
    // SAFETY: the data is a null-terminated wide string of `size` bytes, alive for
    // the duration of the call.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            NAME,
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            size as u32,
        )
    };
    Ok(status.ok()?)
}

pub fn is_enabled() -> bool {
    // SAFETY: both strings are null-terminated constants. Only asks whether there is
    // a value.
    let status =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, NAME, RRF_RT_REG_SZ, None, None, None) };
    status.is_ok()
}

pub fn disable() -> io::Result<()> {
    // SAFETY: both strings are null-terminated constants.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Ok(status.ok()?)
}
