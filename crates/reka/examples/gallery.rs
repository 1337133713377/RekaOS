//! Draws the interface over the wallpaper, with made-up data: `gallery <directory>`. To look at
//! the result without running Reka.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = std::path::PathBuf::from(std::env::args().nth(1).ok_or("which directory?")?);
    scenes::draw(&directory)
}

#[cfg(windows)]
mod scenes {
    use std::path::Path;
    use std::sync::Arc;

    use reka::ui::bar::{collect, draw as draw_bar, draw_levels, levels_cell, Mouse, Style};
    use reka::ui::canvas::{Area, Canvas, Surface};
    use reka::ui::pane::{Behind, Matter, Pane};
    use reka::ui::{calendar, kit, menu, mixer, player};
    use reka_core::apps::OpenWindow;
    use reka_core::bar::{
        content, Battery, Icon, Network, Screen, Song, Status, Timeline, Volume, TICKS_PER_SECOND,
    };
    use reka_core::calendar::Date;
    use reka_core::config::Rgba;
    use reka_core::image::Image;
    use reka_core::menus::{items, Context, Front, MenuKind, State};
    use reka_core::mixer::{App, Mixer, Output, Row, Target};
    use reka_core::scenery::scenery;
    use reka_core::wallpaper::{Backing, Fit};
    use reka_core::{icons, Config, Rect, Size, WindowId};

    type Failure = Box<dyn std::error::Error>;

    /// A desktop where things can be put.
    struct Scene<'a> {
        canvas: &'a Canvas,
        surface: Surface,
        behind: Behind,
        backing: Backing,
        config: Config,
        size: Size,
        scale: f64,
    }

    impl<'a> Scene<'a> {
        fn new(
            canvas: &'a Canvas,
            size: Size,
            scale: f64,
            is_light: bool,
        ) -> Result<Self, Failure> {
            let name = if is_light { "macos-light" } else { "macos-dark" };
            let config = Config::parse(&format!("version = 4\ntheme = '{name}'"))?;
            let wallpaper = scenery(size, is_light);
            let surface = Surface::new(size)?;
            let whole = Area::new(0.0, 0.0, size.w as f32, size.h as f32);
            canvas.draw(&surface, 1.0, Rgba::default(), |canvas| {
                canvas.image(&wallpaper, whole, 0.0);
                Ok(())
            })?;
            let backing =
                Backing { image: Some(wallpaper), size, fit: Fit::Fill, color: Default::default() };
            Ok(Self { canvas, surface, behind: Behind::default(), backing, config, size, scale })
        }

        fn rect(&self, x: f32, y: f32, size: Size) -> Rect {
            let pixels = |v: f32| (f64::from(v) * self.scale).round() as i32;
            Rect::new(pixels(x), pixels(y), size.w, size.h)
        }

        /// Draws something on a piece of glass, over what is there.
        fn put(&mut self, pane: &Pane, rect: Rect, draw: impl FnOnce(&Canvas)) {
            let (scale, small) = (self.scale, self.scale as f32);
            let pixels = self.surface.pixels().to_vec();
            let seen = Image::new(self.size, pixels).expect("the right size");
            self.behind.show(Rect::new(0, 0, self.size.w, self.size.h), &seen, pane.blur(scale));
            let cut = self.behind.through(rect, pane, scale);
            let area = Area::from_pixels(rect, small);
            // The rest of the drawing must stay: it is copied from the surface itself.
            let result = self.canvas.draw(&self.surface, scale, Rgba::default(), |canvas| {
                canvas.image(&seen, Area::from_pixels(whole(self.size), small), 0.0);
                pane.draw(canvas, area, cut, small);
                canvas.moved(area.x, area.y, || draw(canvas));
                Ok(())
            });
            result.expect("a drawing");
        }

        fn save(&self, directory: &Path, name: &str) -> Result<(), Failure> {
            let file = directory.join(format!("gallery-{name}.bmp"));
            Ok(std::fs::write(file, bitmap(self.size, self.surface.pixels()))?)
        }
    }

    fn whole(size: Size) -> Rect {
        Rect::new(0, 0, size.w, size.h)
    }

    fn window(id: i64, title: &str, focused: bool) -> OpenWindow {
        OpenWindow {
            id: WindowId(id),
            title: title.into(),
            workspace: 1,
            focused,
            minimized: false,
            rank: 0,
        }
    }

    fn song() -> Song {
        Song {
            title: "Nightcall".into(),
            artist: "Kavinsky".into(),
            album: "OutRun".into(),
            playing: true,
            can_previous: true,
            can_next: true,
            can_seek: true,
            timeline: Some(Timeline {
                position: 83 * TICKS_PER_SECOND,
                length: 258 * TICKS_PER_SECOND,
                at: 0,
                rate: 1.0,
            }),
            cover: Some(1),
        }
    }

    fn bar(scene: &mut Scene, cover: &Arc<Image>) {
        let screen = Screen { focused: true, app: "Finder".into(), ..Screen::default() };
        let status = Status {
            network: Some(Network::Wifi(3)),
            volume: Some(Volume { percent: 60, muted: false }),
            battery: Some(Battery { percent: 82, plugged: false }),
            clock: "ven. 25 déc.  12:34".into(),
            is_heard: true,
            ..Status::default()
        };
        let song = song();
        let options = &scene.config.bar;
        let show = |module| content(module, options, &screen, &status, Some(&song), 0);
        let content = collect(options, show);
        let height = options.thickness(scene.scale);
        let rect = Rect::new(0, 0, scene.size.w, height);
        let behind = scene.backing.color(rect, whole(scene.size), whole(scene.size));
        let colors = options.colors_over(Some(behind));
        let style = Style { options, colors, scale: scene.scale as f32 };
        let small = scene.scale as f32;
        let size = (scene.size.w as f32 / small, height as f32 / small);
        let mouse = Mouse { open: Some((1, 1)), pinned: None };
        let seen = Image::new(scene.size, scene.surface.pixels().to_vec()).expect("a picture");
        let area = Area::from_pixels(whole(scene.size), small);
        let result = scene.canvas.draw(&scene.surface, scene.scale, Rgba::default(), |canvas| {
            canvas.image(&seen, area, 0.0);
            let picture = |icon: &Icon| matches!(icon, Icon::Cover(_)).then(|| cover.clone());
            let hits = draw_bar(canvas, size, &content, &picture, mouse, style)?;
            if let Some(cell) = levels_cell(&content, &hits) {
                draw_levels(canvas, cell, [55, 90, 70, 100, 62, 78, 40, 25], style);
            }
            Ok(())
        });
        result.expect("a drawing");
    }

    fn menu_of(scene: &mut Scene, kind: MenuKind, at: (f32, f32), selected: Option<usize>) {
        let config = scene.config.clone();
        let front = Front {
            name: "Finder".into(),
            program: r"C:\Windows\explorer.exe".into(),
            windows: vec![window(1, "Documents", true), window(2, "Images", false)],
            workspace: 1,
            ..Front::default()
        };
        let state = State { bar: true, dock: true, ..State::default() };
        let context = Context { binds: &config.binds, character: &|_| None, front: &front, state };
        let items = items(kind, &context);
        let layout = menu::Layout::new(scene.canvas, &items, &config);
        let rect = scene.rect(at.0, at.1, layout.size(scene.scale));
        let pane = Pane::new(Matter::Menu, menu::RADIUS, &config.theme);
        scene.put(&pane, rect, |canvas| layout.draw(canvas, &items, selected, &config.theme));
    }

    fn panels(scene: &mut Scene, cover: &Arc<Image>) {
        let config = scene.config.clone();
        let pane = kit::pane(&config.theme);
        let scale = scene.scale;
        let width = (f64::from(scene.size.w) / scale) as f32;

        let rect = scene.rect(width - 350.0, 44.0, player::size(scale));
        let song = song();
        scene.put(&pane, rect, |canvas| {
            let hovered = Some(player::Part::Next);
            player::draw(canvas, Some(&song), Some(cover), 0, hovered, &config);
        });

        let volume = |percent, muted| Volume { percent, muted };
        let app = |name: &str, volume| App {
            program: format!("{name}.exe").into(),
            name: name.into(),
            volume,
        };
        let output = |name: &str, used| Output { id: name.into(), name: name.into(), used };
        let mixer = Mixer::new(
            vec![output("Haut-parleurs (Realtek)", false), output("Casque (WH-1000XM4)", true)],
            Some(volume(64, false)),
            vec![app("Spotify", volume(45, false)), app("Firefox", volume(80, true))],
        );
        let layout = mixer::Layout::new(&mixer, 900.0);
        let rect = scene.rect(width - 334.0, 240.0, layout.size(scale));
        let icon = Arc::new(icons::dress(cover, 104));
        scene.put(&pane, rect, |canvas| {
            let icon = |_: &str| Some(icon.clone());
            let selected = Row::Volume(Target::App("Spotify.exe".into()));
            mixer::draw(canvas, &layout, &mixer, icon, Some(&selected), None, &config);
        });

        let rect = scene.rect(width - 690.0, 44.0, calendar::size(scale));
        let names = calendar::Names::load();
        let today = Date { year: 2026, month: 12, day: 25 };
        scene.put(&pane, rect, |canvas| {
            let hovered = Some(calendar::Part::Next);
            calendar::draw(canvas, &names, today.month(), today, hovered, &config);
        });
    }

    pub fn draw(directory: &Path) -> Result<(), Failure> {
        let canvas = Canvas::new()?;
        let cover = Arc::new(cover());
        for (name, size, scale, is_light) in [
            ("dark", Size { w: 1440, h: 900 }, 1.0, false),
            ("light", Size { w: 1440, h: 900 }, 1.0, true),
        ] {
            let mut scene = Scene::new(&canvas, size, scale, is_light)?;
            bar(&mut scene, &cover);
            menu_of(&mut scene, MenuKind::File, (105.0, 32.0), Some(2));
            menu_of(&mut scene, MenuKind::System, (20.0, 330.0), None);
            menu_of(&mut scene, MenuKind::View, (400.0, 330.0), Some(5));
            panels(&mut scene, &cover);
            scene.save(directory, name)?;
        }
        Ok(())
    }

    /// Circles on a gradient.
    fn cover() -> Image {
        const SIDE: i32 = 400;
        let pixel = |x: i32, y: i32| {
            let part = (x + y) as f32 / (2 * SIDE) as f32;
            let ring = (f32::hypot((x - SIDE / 2) as f32, (y - SIDE) as f32) / 50.0) as i32;
            let light = if ring % 2 == 0 && ring < 6 { 40.0 } else { 0.0 };
            let mix = |from: f32, to: f32| (from + (to - from) * part + light).min(255.0) as u8;
            [mix(190.0, 90.0), mix(80.0, 60.0), mix(240.0, 40.0), 255]
        };
        let pixels = (0..SIDE * SIDE).flat_map(|i| pixel(i % SIDE, i / SIDE)).collect();
        Image::new(Size { w: SIDE, h: SIDE }, pixels).expect("a square")
    }

    /// A BMP file, without transparency.
    fn bitmap(size: Size, pixels: &[u8]) -> Vec<u8> {
        const HEADERS: u32 = 54;
        let mut file = b"BM".to_vec();
        file.extend((HEADERS + pixels.len() as u32).to_le_bytes());
        file.extend([0; 4]);
        for value in [HEADERS, 40, size.w as u32, size.h.wrapping_neg() as u32, 32 << 16 | 1] {
            file.extend(value.to_le_bytes());
        }
        file.extend([0; 24]);
        file.extend(pixels);
        file
    }
}
