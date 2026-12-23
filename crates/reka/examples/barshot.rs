//! Draws the bar with made-up data into bitmaps, to look at the result without running
//! Reka: `barshot <directory>`.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use reka::bar::paint::{collect, Painter, Surface};
    use reka_core::bar::{content, Battery, Network, Screen, Song, Status, Volume};
    use reka_core::theme::Theme;
    use reka_core::{Config, Size};

    let directory = std::path::PathBuf::from(std::env::args().nth(1).ok_or("which directory?")?);
    let screen = Screen {
        focused: true,
        workspaces: vec![1, 2, 3, 9],
        active: 2,
        title: "Reka — gestionnaire de fenêtres pour Windows".into(),
    };
    let song = Song {
        title: "Résumé — 夜に駆ける 🎵".into(),
        artist: "YOASOBI".into(),
        playing: true,
        can_previous: false,
        can_next: true,
    };
    let status = Status {
        cpu: Some(7),
        memory: Some(93),
        network: Some(Network::Wifi(4)),
        volume: Some(Volume { percent: 60, muted: false }),
        battery: Some(Battery { percent: 82, plugged: false }),
        clock: "mer. 23 déc.  21:07".into(),
    };
    let solid = "[bar]\nbackground = '#11111b'\nposition = 'bottom'";
    let mut pictures: Vec<(String, String, i32, f64)> = vec![
        ("large".into(), String::new(), 1920, 1.0),
        ("scaled".into(), String::new(), 2400, 1.5),
        ("narrow".into(), String::new(), 1024, 1.0),
        ("solid".into(), solid.into(), 1600, 1.0),
    ];
    for theme in Theme::ALL {
        pictures.push((format!("theme-{theme}"), format!("theme = '{theme}'"), 1280, 1.0));
    }
    let mut painter = Painter::new()?;
    for (name, text, width, scale) in pictures {
        let options = Config::parse(&text)?.bar;
        let show = |module| content(module, &screen, &status, Some(&song));
        let size = Size { w: width, h: options.thickness(scale) };
        let surface = Surface::new(size)?;
        let content = collect(&options, show);
        // As if the mouse was on the first workspace.
        painter.draw(&surface, scale, &content, Some((0, 0)), &options)?;
        std::fs::write(directory.join(format!("{name}.bmp")), bitmap(size, surface.pixels()))?;
    }
    Ok(())
}

/// A BMP file, over a plain wallpaper.
#[cfg(windows)]
fn bitmap(size: reka_core::Size, pixels: &[u8]) -> Vec<u8> {
    const WALLPAPER: [u32; 3] = [0x6a, 0x4a, 0x3a];
    const HEADERS: u32 = 54;
    let mut file = b"BM".to_vec();
    file.extend((HEADERS + pixels.len() as u32).to_le_bytes());
    file.extend([0; 4]);
    for value in [HEADERS, 40, size.w as u32, size.h.wrapping_neg() as u32, 32 << 16 | 1] {
        file.extend(value.to_le_bytes());
    }
    file.extend([0; 24]);
    for pixel in pixels.chunks_exact(4) {
        let behind = 255 - u32::from(pixel[3]);
        for (value, wallpaper) in pixel.iter().zip(WALLPAPER) {
            file.push((u32::from(*value) + wallpaper * behind / 255).min(255) as u8);
        }
        file.push(255);
    }
    file
}
