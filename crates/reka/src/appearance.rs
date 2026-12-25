//! Whether applications are light or dark, which is a setting of Windows.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const APPLICATIONS: PCWSTR = w!("AppsUseLightTheme");
/// The taskbar and the Start menu have their own setting.
const SYSTEM: PCWSTR = w!("SystemUsesLightTheme");

/// Light, unless the user said otherwise.
pub fn is_light() -> bool {
    let (mut value, mut size) = (1u32, size_of::<u32>() as u32);
    let into = Some((&raw mut value).cast());
    // SAFETY: the names are null-terminated, and the value has the size that is given.
    let result = unsafe {
        let kind = RRF_RT_REG_DWORD;
        RegGetValueW(HKEY_CURRENT_USER, KEY, APPLICATIONS, kind, None, into, Some(&mut size))
    };
    result.is_err() || value != 0
}

/// Changes it for every program, as the settings of Windows do.
pub fn set_light(light: bool) {
    let value = u32::from(light);
    let set = |name: PCWSTR| -> Result<()> {
        let data = Some((&raw const value).cast());
        // SAFETY: the names are null-terminated, and the value has the size that is given.
        let result = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                KEY,
                name,
                REG_DWORD.0,
                data,
                size_of::<u32>() as u32,
            )
        };
        result.ok()
    };
    if let Err(e) = set(APPLICATIONS).and_then(|()| set(SYSTEM)) {
        return log::warn!("could not change the appearance of applications: {e}");
    }
    // Some of them may be busy.
    std::thread::spawn(|| {
        let what = w!("ImmersiveColorSet");
        // SAFETY: the text never goes away.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(what.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                None,
            )
        };
    });
}
