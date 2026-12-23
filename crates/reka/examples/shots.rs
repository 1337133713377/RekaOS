//! Draws what Reka displays, with made-up data, into bitmaps: `shots <directory>`. To
//! look at the result without running Reka.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use reka::ui::bar::{collect, draw};
    use reka::ui::canvas::{Canvas, Surface};
    use reka::ui::{menu, sheet, tray, Spot};
    use reka_core::bar::{content, Battery, Network, Screen, Song, Status, Volume};
    use reka_core::config::Rgba;
    use reka_core::theme::Theme;
    use reka_core::{Config, Rect, Size};

    let directory = std::path::PathBuf::from(std::env::args().nth(1).ok_or("which directory?")?);
    let screen = Screen {
        focused: true,
        workspaces: vec![1, 2, 3, 9],
        active: 2,
        title: "Reka — gestionnaire de fenêtres pour Windows".into(),
        suspended: false,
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
    let canvas = Canvas::new()?;
    let save = |name: &str, surface: &Surface| {
        let file = directory.join(format!("{name}.bmp"));
        std::fs::write(file, bitmap(surface.size(), surface.pixels()))
    };
    for (name, text, width, scale) in pictures {
        let options = Config::parse(&text)?.bar;
        let show = |module| content(module, &screen, &status, Some(&song));
        let content = collect(&options, show);
        let surface = Surface::new(Size { w: width, h: options.thickness(scale) })?;
        let size = (width as f32 / scale as f32, surface.size().h as f32 / scale as f32);
        canvas.draw(&surface, scale, options.colors.background, |canvas| {
            // As if the mouse was on the first workspace.
            draw(canvas, size, scale as f32, &content, Some((0, 0)), &options)
        })?;
        save(&name, &surface)?;
    }

    for (name, width, height, scale) in [
        ("sheet", 1920, 1040, 1.0),
        ("sheet-small", 1024, 700, 1.0),
        ("sheet-tall", 900, 1600, 1.5),
    ] {
        let config = Config::default();
        let spot = Spot { work: Rect::new(0, 0, width, height), scale };
        let sections = reka_core::sheet::sheet(&config.binds, &|_| None);
        let layout = sheet::Layout::new(&canvas, &sections, &config, spot).ok_or("no layout")?;
        let surface = Surface::new(layout.size())?;
        canvas.draw(&surface, layout.scale, Rgba::default(), |c| layout.draw(c, &config))?;
        save(name, &surface)?;
    }

    for theme in ["catppuccin-mocha", "rose-pine-dawn"] {
        let config = Config::parse(&format!("theme = '{theme}'"))?;
        let items = tray::items(&config, true);
        let layout = menu::Layout::new(&canvas, &items, &config);
        let surface = Surface::new(layout.size(1.5))?;
        canvas.draw(&surface, 1.5, Rgba::default(), |canvas| {
            layout.draw(canvas, &items, Some(1), &config);
            Ok(())
        })?;
        save(&format!("menu-{theme}"), &surface)?;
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
