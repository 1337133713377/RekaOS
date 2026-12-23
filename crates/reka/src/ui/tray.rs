//! The icon in the notification area, and the menu behind it.

use std::mem::size_of;

use reka_core::bar::Command;
use reka_core::sheet::shortcut;
use reka_core::{Action, Config};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICONDATAW_0, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::menu::{Choice, Item};
use super::sheet::character;
use super::WM_TRAY;
use crate::{autostart, keyboard};

/// Same procedure as the other windows, but easy to find.
pub const CLASS: PCWSTR = w!("RekaTray");

const ICON: &[u8] = include_bytes!("../../assets/reka.ico");
const PROJECT: &str = "https://github.com/1337133713377/RekaOS";

pub struct Tray {
    /// Never shown. Also told when Explorer restarts.
    pub hwnd: HWND,
    icon: Option<HICON>,
    /// Whether the icon that is there says that the bindings are suspended.
    shown: Option<bool>,
}

impl Tray {
    /// The class must be registered.
    pub fn new() -> Result<Self> {
        // SAFETY: the class is registered. The window is destroyed on drop.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("Reka"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        Ok(Self { hwnd, icon: None, shown: None })
    }

    /// Adds, updates or removes the icon. Returns whether to try again later: Explorer
    /// may not be ready yet.
    pub fn refresh(&mut self, wanted: bool, suspended: bool) -> bool {
        if !wanted {
            self.remove();
            return false;
        }
        if self.shown == Some(suspended) {
            return false;
        }
        let icon = load_icon(suspended).inspect_err(|e| log::warn!("no icon: {e}")).ok();
        let tip = if suspended { "Reka : raccourcis suspendus" } else { "Reka" };
        let mut data = NOTIFYICONDATAW {
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon.unwrap_or_default(),
            Anonymous: NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 },
            ..self.data()
        };
        for (to, from) in data.szTip.iter_mut().zip(HSTRING::from(tip).iter()) {
            *to = *from;
        }
        // SAFETY: the structure is fully initialized, and the icon lives until it is
        // replaced below.
        let done = unsafe {
            if self.shown.is_some() {
                Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
            } else {
                Shell_NotifyIconW(NIM_ADD, &data).as_bool()
                    && Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool()
            }
        };
        self.shown = done.then_some(suspended);
        self.replace_icon(icon);
        !done
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    fn remove(&mut self) {
        if self.shown.take().is_some() {
            // SAFETY: the structure is fully initialized.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
        }
        self.replace_icon(None);
    }

    fn replace_icon(&mut self, icon: Option<HICON>) {
        if let Some(old) = std::mem::replace(&mut self.icon, icon) {
            // SAFETY: we created it, and the notification area has its own copy.
            let _ = unsafe { DestroyIcon(old) };
        }
    }

    /// The icon disappeared with the taskbar.
    pub fn forget(&mut self) {
        self.shown = None;
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        // SAFETY: created by this thread, which is also the one dropping it.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// The icon of Reka, in the size of the notification area, and in shades of gray when
/// `dimmed`.
fn load_icon(dimmed: bool) -> Result<HICON> {
    // SAFETY: no preconditions.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let mut image = image(ICON, size).to_vec();
    const HEADER: usize = 40;
    // Sizes from 256 on are stored as PNG.
    if dimmed && image.starts_with(&(HEADER as u32).to_le_bytes()) {
        let side = u32::from_le_bytes([image[4], image[5], image[6], image[7]]) as usize;
        for pixel in image[HEADER..HEADER + side * side * 4].chunks_exact_mut(4) {
            let gray = pixel[..3].iter().map(|v| u16::from(*v)).sum::<u16>() / 3;
            pixel[..3].fill(gray as u8);
        }
    }
    const VERSION: u32 = 0x0003_0000;
    // SAFETY: the data is one image of an icon file.
    unsafe { CreateIconFromResourceEx(&image, true, VERSION, size, size, LR_DEFAULTCOLOR) }
}

/// A picture file for tests.
#[cfg(test)]
pub fn largest_picture() -> &'static [u8] {
    image(ICON, i32::MAX)
}

/// The smallest image of an icon file that is at least of this size, or the largest one.
fn image(file: &[u8], size: i32) -> &[u8] {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([file[at], file[at + 1]]));
    let u32_at = |at: usize| u16_at(at) | u16_at(at + 2) << 16;
    let entries = (0..u16_at(4)).map(|i| 6 + 16 * i);
    // 256 is written 0.
    let side = |entry: usize| (i32::from(file[entry]) + 255) % 256 + 1;
    let best = entries.min_by_key(|entry| {
        let side = side(*entry);
        (side < size, (side - size).abs())
    });
    let entry = best.unwrap_or(6);
    let start = u32_at(entry + 12);
    &file[start..start + u32_at(entry + 8)]
}

/// What the menu offers.
pub fn items(config: &Config, has_bar: bool, has_taskbar: bool) -> Vec<Item> {
    let run = |icon, label: &str, action: Action| {
        let keys = shortcut(&config.binds, &action, &character);
        let command = Command::Run(action);
        Item::Choice(Choice { icon, label: label.into(), keys, checked: None, command })
    };
    let option = |label: &str, action: Action, on| {
        let keys = shortcut(&config.binds, &action, &character);
        let command = Command::Run(action);
        Item::Choice(Choice { icon: "", label: label.into(), keys, checked: Some(on), command })
    };
    let starts = autostart::is_enabled();
    vec![
        run("\u{e721}", "Lanceur", Action::ShowLauncher),
        run("\u{e7c4}", "Vue d'ensemble", Action::ShowOverview),
        run("\u{e8d6}", "Lecteur de musique", Action::ShowPlayer),
        run("\u{e765}", "Raccourcis clavier", Action::ShowBinds),
        Item::Separator,
        run("\u{e713}", "Modifier la configuration", Action::OpenConfig),
        run("\u{e72c}", "Relire la configuration", Action::ReloadConfig),
        run("\u{e774}", "Page du projet", Action::Spawn(PROJECT.into())),
        Item::Separator,
        option("Barre d'état", Action::ToggleBar, has_bar),
        option("Barre des tâches de Windows", Action::ToggleTaskbar, has_taskbar),
        option("Suspendre les raccourcis", Action::ToggleBinds, keyboard::is_suspended()),
        Item::Choice(Choice {
            icon: "",
            label: "Lancer avec Windows".into(),
            keys: None,
            checked: Some(starts),
            command: Command::SetAutostart(!starts),
        }),
        Item::Separator,
        run("\u{e7e8}", "Quitter Reka", Action::Quit),
    ]
}

/// Starts Reka with the session from now on, or not anymore.
pub fn set_autostart(on: bool) {
    let result = if on {
        std::env::current_exe().and_then(|exe| autostart::enable(&exe))
    } else {
        autostart::disable()
    };
    match result {
        Ok(()) => log::info!("starting with the session: {on}"),
        Err(e) => {
            crate::app::report(format!("Impossible de changer le lancement automatique : {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_has_a_suitable_image() {
        let side = |size| {
            let image = image(ICON, size);
            if image.starts_with(b"\x89PNG") {
                256
            } else {
                assert_eq!(image[0], 40);
                i32::from(image[4])
            }
        };
        for (size, expected) in
            [(8, 16), (16, 16), (17, 20), (24, 24), (28, 32), (48, 48), (96, 256), (500, 256)]
        {
            assert_eq!(side(size), expected, "{size}");
        }
    }

    #[test]
    fn icons_can_be_created() {
        for dimmed in [false, true] {
            let icon = load_icon(dimmed).unwrap();
            // SAFETY: created just above.
            unsafe { DestroyIcon(icon) }.unwrap();
        }
    }
}
