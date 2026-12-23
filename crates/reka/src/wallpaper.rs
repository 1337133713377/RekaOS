//! The wallpaper, whose colors make a theme.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use reka_core::config::Color;
use reka_core::tints::Tints;
use windows::core::Result;
use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_DESKTOP};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::files::{stamp, Stamp};
use crate::ui::decode::decode;
use crate::{send, Event};

/// Large enough for the details that have a color of their own.
const LONGEST: u32 = 200;

/// What the wallpaper is made of. It is different as soon as the wallpaper is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The one that was chosen, then the copy that the system makes of it.
    files: Vec<(PathBuf, Stamp)>,
    /// Around the picture, or everywhere without one.
    color: u32,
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
    // SAFETY: no preconditions.
    Source { files, color: unsafe { GetSysColor(COLOR_DESKTOP) } }
}

/// Reads the picture. The thread must have initialized COM.
fn read(source: &Source) -> Tints {
    for (path, _) in &source.files {
        let image = std::fs::read(path).map_err(Into::into).and_then(|file| decode(&file, LONGEST));
        match image as Result<_> {
            Ok(image) => return Tints::of(&image),
            Err(e) => log::info!("could not read the wallpaper: {e}"),
        }
    }
    let [r, g, b, _] = source.color.to_le_bytes();
    Tints::plain(Color { r, g, b })
}

/// Reads the colors in another thread, since pictures can be large. They come with
/// [`Event::Wallpaper`], and to the one who waits for them.
pub fn look(source: Source) -> Receiver<Tints> {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new().name("wallpaper".into()).spawn(move || {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let tints = read(&source);
        log::debug!("wallpaper: {source:?}, {tints:?}");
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
            color: 0x00_20_80_f0,
        };
        let plain = Tints::plain(Color { r: 0xf0, g: 0x80, b: 0x20 });
        assert_eq!(read(&source(&[])), plain);
        assert_eq!(read(&source(&[&missing, &broken])), plain);
        let found = read(&source(&[&missing, &broken, &good]));
        assert_ne!(found, plain);
        assert_ne!(found, Tints::default());
        assert_eq!(current(), current());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
