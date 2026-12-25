//! The wallpaper, whose colors make a theme, and which is behind the bar and the Dock.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use reka_core::config::Color;
use reka_core::tints::Tints;
use reka_core::wallpaper::{Backing, Fit};
use reka_core::Size;
use windows::core::{w, PCWSTR};
use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_DESKTOP};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::files::{stamp, Stamp};
use crate::ui::decode::decode_with_size;
use crate::{send, ui, Event};

/// Large enough to look sharp through glass.
const LONGEST: u32 = 1920;
/// Large enough for the details that have a color of their own.
const DETAILED: Size = Size { w: 200, h: 200 };

/// What the wallpaper is made of. It is different as soon as the wallpaper is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The one that was chosen, then the copy that the system makes of it.
    files: Vec<(PathBuf, Stamp)>,
    fit: Fit,
    /// Around the picture, or everywhere without one.
    color: u32,
}

/// What it looks like.
pub struct Look {
    pub tints: Tints,
    pub backing: Backing,
}

/// One of the settings of the desktop, or nothing.
fn setting(name: PCWSTR) -> String {
    let mut buffer = [0u16; 16];
    let mut size = size_of_val(&buffer) as u32;
    let into = Some(buffer.as_mut_ptr().cast());
    // SAFETY: the names are null-terminated, and the size of the buffer is given.
    let result = unsafe {
        let key = w!(r"Control Panel\Desktop");
        RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, into, Some(&mut size))
    };
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    if result.is_ok() {
        String::from_utf16_lossy(&buffer[..length])
    } else {
        String::new()
    }
}

/// Asks the system. This takes no time.
pub fn current() -> Source {
    let mut buffer = [0u16; 1024];
    // SAFETY: the length of the buffer is passed along.
    let found = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buffer.len() as u32,
            Some(buffer.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    let mut files = Vec::new();
    // Without a picture, the copy may still be there.
    if found.is_ok() && length > 0 {
        files.push(PathBuf::from(String::from_utf16_lossy(&buffer[..length])));
        if let Some(dir) = std::env::var_os("APPDATA") {
            files.push(PathBuf::from(dir).join(r"Microsoft\Windows\Themes\TranscodedWallpaper"));
        }
    }
    let files = files.into_iter().map(|path| (stamp(&path), path)).map(|(s, p)| (p, s)).collect();
    let fit = Fit::from_settings(&setting(w!("WallpaperStyle")), &setting(w!("TileWallpaper")));
    // SAFETY: no preconditions.
    Source { files, fit, color: unsafe { GetSysColor(COLOR_DESKTOP) } }
}

/// Reads the picture. The thread must have initialized COM.
fn read(source: &Source) -> Look {
    let [r, g, b, _] = source.color.to_le_bytes();
    let (color, fit) = (Color { r, g, b }, source.fit);
    for (path, _) in &source.files {
        let file = std::fs::read(path).map_err(windows::core::Error::from);
        match file.and_then(|file| decode_with_size(&file, LONGEST)) {
            Ok((image, size)) => {
                let tints = Tints::of(&image.shrunk(DETAILED));
                let backing = Backing { image: Some(image), size, fit, color };
                return Look { tints, backing };
            }
            Err(e) => log::info!("could not read the wallpaper: {e}"),
        }
    }
    Look { tints: Tints::plain(color), backing: Backing::plain(color) }
}

/// Reads it in another thread, since pictures can be large. Its colors come with
/// [`Event::Wallpaper`], and to the one who waits for them. The interface gets the rest.
pub fn look(source: Source) -> Receiver<Tints> {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new().name("wallpaper".into()).spawn(move || {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Look { tints, backing } = read(&source);
        log::debug!("wallpaper: {source:?}, {tints:?}");
        ui::set_backing(backing);
        let _ = sender.send(tints);
        send(Event::Wallpaper(tints));
    });
    if let Err(e) = thread {
        log::error!("could not start a thread: {e}");
    }
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_come_from_the_first_picture_that_can_be_read() {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let dir = std::env::temp_dir().join(format!("reka-wallpaper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (missing, broken, good) = (dir.join("a"), dir.join("b.jpg"), dir.join("c"));
        std::fs::write(&broken, "not a picture").unwrap();
        std::fs::write(&good, crate::ui::tray::largest_picture()).unwrap();
        let source = |paths: &[&PathBuf]| Source {
            files: paths.iter().map(|path| ((*path).clone(), stamp(path))).collect(),
            fit: Fit::Fill,
            color: 0x00_20_80_f0,
        };
        let plain = Tints::plain(Color { r: 0xf0, g: 0x80, b: 0x20 });
        assert_eq!(read(&source(&[])).tints, plain);
        let look = read(&source(&[&missing, &broken]));
        assert_eq!((look.tints, look.backing.image), (plain, None));
        let found = read(&source(&[&missing, &broken, &good]));
        assert_ne!(found.tints, plain);
        assert_ne!(found.tints, Tints::default());
        assert_eq!(found.backing.size, Size { w: 256, h: 256 });
        assert_eq!(current(), current());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
