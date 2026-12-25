//! Draws what Reka is made of over its wallpaper: `gallery <directory>`. To look at the result
//! without running it.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use reka::ui::canvas::{Align, Area, Canvas, Font, Surface, Weight, OWN_FONT};
    use reka::ui::pane::{Behind, Matter, Pane};
    use reka_core::config::Rgba;
    use reka_core::scenery::scenery;
    use reka_core::symbols::Symbol;
    use reka_core::theme::Theme;
    use reka_core::{Rect, Size};

    let directory = std::path::PathBuf::from(std::env::args().nth(1).ok_or("which directory?")?);
    let canvas = Canvas::new()?;
    let size = Size { w: 1280, h: 800 };
    for (name, theme) in [("dark", Theme::MacosDark), ("light", Theme::MacosLight)] {
        let theme = theme.palette();
        let wallpaper = scenery(size, theme.is_light());
        let surface = Surface::new(size)?;
        let whole = Area::new(0.0, 0.0, size.w as f32, size.h as f32);
        let panes = [
            (Matter::Panel, 18.0, Rect::new(40, 60, 560, 420)),
            (Matter::Menu, 9.0, Rect::new(660, 60, 260, 300)),
            (Matter::Dock, 24.0, Rect::new(300, 680, 680, 84)),
            (Matter::Tile, 16.0, Rect::new(980, 60, 240, 120)),
        ];
        canvas.draw(&surface, 1.0, Rgba::default(), |canvas| {
            canvas.image(&wallpaper, whole, 0.0);
            for (matter, radius, rect) in panes {
                let pane = Pane::new(matter, radius, &theme);
                let mut behind = Behind::default();
                behind.show(Rect::new(0, 0, size.w, size.h), &wallpaper, pane.blur(1.0));
                let area = Area::from_pixels(rect, 1.0);
                pane.draw(canvas, area, behind.through(rect, &pane, 1.0), 1.0);
            }
            for (i, symbol) in Symbol::ALL.into_iter().enumerate() {
                let (x, y) = ((i % 16) as f32 * 33.0 + 58.0, (i / 16) as f32 * 33.0 + 78.0);
                canvas.symbol(symbol, Area::new(x, y, 18.0, 18.0), theme.text);
            }
            let mut y = 362.0;
            for (size, weight, text) in [
                (30.0, Weight::Light, "Recherche Spotlight"),
                (22.0, Weight::Bold, "Vendredi 25 décembre"),
                (13.0, Weight::Bold, "Finder  Fichier  Édition  Présentation"),
                (13.0, Weight::Normal, "Le vif renard brun saute par-dessus le chien. ⌘C ⌥⇧⌃ ⎋"),
            ] {
                let font = Font { family: OWN_FONT, size, weight };
                if let Some(text) = canvas.text(text, font) {
                    canvas.write(
                        &text,
                        Area::new(60.0, y, 520.0, size * 1.5),
                        Align::Left,
                        theme.text,
                    );
                }
                y += size * 1.5;
            }
            for (i, label) in
                ["À propos de ce PC", "Réglages…", "Suspendre", "Éteindre…"].iter().enumerate()
            {
                let row = Area::new(665.0, 70.0 + 24.0 * i as f32, 250.0, 24.0);
                let color = if i == 1 {
                    canvas.pebble(row, 5.0, theme.accent);
                    reka_core::config::Color { r: 255, g: 255, b: 255 }
                } else {
                    theme.text
                };
                let font = Font { family: OWN_FONT, size: 13.0, weight: Weight::Normal };
                if let Some(text) = canvas.text(label, font) {
                    canvas.write(&text, row.inset(0.0).offset(12.0, 0.0), Align::Left, color);
                }
            }
            Ok(())
        })?;
        std::fs::write(
            directory.join(format!("gallery-{name}.bmp")),
            bitmap(size, surface.pixels()),
        )?;
    }
    Ok(())
}

/// A BMP file, without transparency.
#[cfg(windows)]
fn bitmap(size: reka_core::Size, pixels: &[u8]) -> Vec<u8> {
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
