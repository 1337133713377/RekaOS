//! Draws what Reka displays, with made-up data, into bitmaps: `shots <directory>`. To
//! look at the result without running Reka.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use reka::ui::bar::{collect, draw, draw_levels, levels_cell, Mouse};
    use reka::ui::canvas::{Canvas, Surface};
    use reka::ui::{calendar, menu, menus, mixer, player, sheet, themes, Spot};
    use reka_core::bar::{
        content, Battery, Disk, Icon, Network, Scratchpad, Screen, Song, Space, Status, Timeline,
        Traffic, Volume, TICKS_PER_SECOND,
    };
    use reka_core::calendar::Date;
    use reka_core::config::Rgba;
    use reka_core::image::Image;
    use reka_core::mixer::{App, Mixer, Output, Row, Target};
    use reka_core::theme::Theme;
    use reka_core::tints::Tints;
    use reka_core::{Config, Rect, Size};

    let directory = std::path::PathBuf::from(std::env::args().nth(1).ok_or("which directory?")?);
    let screen = Screen {
        focused: true,
        workspaces: [(1, 2), (2, 3), (3, 7), (9, 0)]
            .map(|(number, windows)| Space {
                number,
                name: if number == 3 { "musique".into() } else { number.to_string() },
                windows: (0..windows).map(app).collect(),
            })
            .to_vec(),
        active: 2,
        scratchpad: Some(Scratchpad { open: false, windows: vec![app(5)] }),
        title: "Reka — gestionnaire de fenêtres pour Windows".into(),
        suspended: false,
        awake: true,
    };
    let song = Song {
        title: "Résumé — 夜に駆ける 🎵".into(),
        artist: "YOASOBI".into(),
        album: "THE BOOK".into(),
        playing: true,
        can_previous: false,
        can_next: true,
        can_seek: true,
        timeline: Some(Timeline {
            position: 83 * TICKS_PER_SECOND,
            length: 258 * TICKS_PER_SECOND,
            at: 0,
            rate: 1.0,
        }),
        cover: Some(1),
    };
    let cover = std::sync::Arc::new(cover());
    let picture = |icon: &Icon| match icon {
        Icon::Cover(_) => Some(cover.clone()),
        // Some are not known yet.
        Icon::Program(program) => (&**program != "1.exe").then(|| cover.clone()),
        _ => None,
    };
    let status = Status {
        cpu: Some(7),
        memory: Some(93),
        disk: Some(Disk { free: 131 << 30, total: 476 << 30 }),
        network: Some(Network::Wifi(4)),
        traffic: Some(Traffic { down: 13_500_000, up: 380_000 }),
        volume: Some(Volume { percent: 60, muted: false }),
        battery: Some(Battery { percent: 82, plugged: false }),
        clock: "mer. 23 déc.  21:07".into(),
        is_heard: true,
        custom: [("weather", "12° et pluie".to_owned())].into(),
    };
    let modules = "[bar]\nright = ['custom:weather', 'disk', 'traffic', 'network', 'clock']\n\
        [bar.custom.weather]\ncommand = 'x'\nlabel = 'Paris'";
    let solid = "[bar]\nbackground = '#11111b'\nposition = 'bottom'";
    let mut pictures: Vec<(String, String, i32, f64)> = vec![
        ("large".into(), String::new(), 1920, 1.0),
        ("scaled".into(), String::new(), 2400, 1.5),
        ("narrow".into(), String::new(), 1024, 1.0),
        ("solid".into(), solid.into(), 1600, 1.0),
        ("modules".into(), modules.into(), 1280, 1.0),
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
        let show = |module| content(module, &options, &screen, &status, Some(&song), 0);
        let content = collect(&options, show);
        let surface = Surface::new(Size { w: width, h: options.thickness(scale) })?;
        let size = (width as f32 / scale as f32, surface.size().h as f32 / scale as f32);
        canvas.draw(&surface, scale, options.colors.background, |canvas| {
            // As if the mouse was on the first workspace.
            let (mouse, scale) = (Mouse { hovered: Some((0, 0)), pinned: None }, scale as f32);
            let hits = draw(canvas, size, scale, &content, &picture, mouse, &options)?;
            if let Some(cell) = levels_cell(&content, &hits) {
                let levels = [55, 90, 70, 100, 62, 78, 40, 25];
                draw_levels(canvas, cell, scale, levels, &options);
            }
            Ok(())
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

    let plain = Song { cover: None, can_seek: false, playing: false, ..song.clone() };
    let players = [
        ("player", "catppuccin-mocha", Some(&song), Some(&*cover)),
        ("player-light", "catppuccin-latte", Some(&song), Some(&*cover)),
        ("player-plain", "gruvbox", Some(&plain), None),
        ("player-empty", "tokyo-night", None, None),
    ];
    for (name, theme, song, cover) in players {
        let config = Config::parse(&format!("theme = '{theme}'"))?;
        let surface = Surface::new(player::size(1.5))?;
        let hovered = Some(player::Part::Next);
        canvas.draw(&surface, 1.5, Rgba::default(), |canvas| {
            player::draw(canvas, song, cover, 0, hovered, &config);
            Ok(())
        })?;
        save(name, &surface)?;
    }

    for theme in ["catppuccin-mocha", "rose-pine-dawn"] {
        let config = Config::parse(&format!("theme = '{theme}'"))?;
        let menus =
            [("menu", menus::main(&config, true, true)), ("power", menus::power(&config, true))];
        for (name, items) in menus {
            let layout = menu::Layout::new(&canvas, &items, &config);
            let surface = Surface::new(layout.size(1.5))?;
            canvas.draw(&surface, 1.5, Rgba::default(), |canvas| {
                layout.draw(canvas, &items, Some(1), &config);
                Ok(())
            })?;
            save(&format!("{name}-{theme}"), &surface)?;
        }

        let names = calendar::Names::load();
        let today = Date { year: 2026, month: 12, day: 23 };
        let hovered = Some(calendar::Part::Next);
        let surface = Surface::new(calendar::size(1.5))?;
        canvas.draw(&surface, 1.5, Rgba::default(), |canvas| {
            calendar::draw(canvas, &names, today.month(), today, hovered, &config);
            Ok(())
        })?;
        save(&format!("calendar-{theme}"), &surface)?;
    }

    // The wallpaper is a beach at sunset, then a gray one.
    let spot = Spot { work: Rect::new(0, 0, 1920, 1080), scale: 1.5 };
    let volume = |percent, muted| Volume { percent, muted };
    let app = |name: &str, volume| App {
        program: format!("{name}.exe").into(),
        name: name.into(),
        volume,
    };
    let output = |name: &str, used| Output { id: name.into(), name: name.into(), used };
    let mixer = Mixer::new(
        vec![
            output("Haut-parleurs (Realtek(R) Audio)", false),
            output("Casque (WH-1000XM4)", true),
        ],
        Some(volume(64, false)),
        vec![
            app("Discord", volume(100, false)),
            app("Spotify", volume(45, false)),
            app("Firefox", volume(80, true)),
            App { program: "".into(), ..app("Sons système", volume(20, false)) },
        ],
    );
    let layout = mixer::Layout::new(&mixer, 1000.0);
    let surface = Surface::new(layout.size(1.5))?;
    canvas.draw(&surface, 1.5, Rgba::default(), |canvas| {
        let icon = |program: &str| (program != "Firefox.exe").then(|| cover.clone());
        let selected = Row::Volume(Target::App("Spotify.exe".into()));
        let config = Config::default();
        mixer::draw(canvas, &layout, &mixer, icon, Some(&selected), None, &config);
        Ok(())
    })?;
    save("mixer", &surface)?;

    let layout = themes::Layout::new(spot);
    let pixel = |x: i32, y: i32| match (x + y) % 9 {
        0..=4 => [140, 80, 30, 255],
        5..=6 => [90, 150, 245, 255],
        _ => [20, 20, 24, 255],
    };
    let pixels = (0..40).flat_map(|y| (0..40).flat_map(move |x| pixel(x, y))).collect();
    let sunset = Image::new(Size { w: 40, h: 40 }, pixels).ok_or("a bad picture")?;
    for (name, chosen, tints) in [
        ("themes", Theme::TokyoNight, Tints::of(&sunset)),
        ("themes-wallpaper", Theme::Wallpaper, Tints::of(&sunset)),
        ("themes-light", Theme::WallpaperLight, Tints::default()),
    ] {
        let look = themes::Look {
            kept: Theme::CatppuccinMocha,
            chosen,
            hovered: Some(Theme::Gruvbox),
            around: reka_core::theme::Around { tints: Some(tints), is_light: false },
        };
        let surface = Surface::new(layout.size())?;
        canvas.draw(&surface, layout.scale, Rgba::default(), |canvas| {
            themes::draw(canvas, layout, &look, &Config::default())
        })?;
        save(name, &surface)?;
    }
    Ok(())
}

/// The first one has the focus, and the third one is minimized.
#[cfg(windows)]
fn app(n: usize) -> reka_core::bar::App {
    reka_core::bar::App {
        window: reka_core::WindowId(n as i64),
        program: format!("{n}.exe").into(),
        focused: n == 0,
        minimized: n == 2,
    }
}

/// Circles on a gradient.
#[cfg(windows)]
fn cover() -> reka_core::image::Image {
    const SIDE: i32 = 400;
    let pixel = |x: i32, y: i32| {
        let part = (x + y) as f32 / (2 * SIDE) as f32;
        let ring = (f32::hypot((x - SIDE / 2) as f32, (y - SIDE) as f32) / 50.0) as i32;
        let light = if ring % 2 == 0 && ring < 6 { 40.0 } else { 0.0 };
        let mix = |from: f32, to: f32| (from + (to - from) * part + light).min(255.0) as u8;
        [mix(190.0, 90.0), mix(80.0, 60.0), mix(240.0, 40.0), 255]
    };
    let pixels = (0..SIDE * SIDE).flat_map(|i| pixel(i % SIDE, i / SIDE)).collect();
    reka_core::image::Image::new(reka_core::Size { w: SIDE, h: SIDE }, pixels).expect("a square")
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
