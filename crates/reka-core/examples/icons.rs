//! Writes every icon that Reka draws, over its wallpaper: `icons <file> <side>`.

use reka_core::icons::{art_of, draw, dress, Art};
use reka_core::image::Image;
use reka_core::scenery::scenery;
use reka_core::sketch::Sketch;
use reka_core::Size;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [file, side] = &arguments[..] else { return Err("two arguments".into()) };
    let side: i32 = side.parse()?;
    let names = [
        "explorer.exe",
        "reka:apps",
        "wt.exe",
        "powershell.exe",
        "notepad.exe",
        "calc.exe",
        "systemsettings.exe",
        "taskmgr.exe",
        "microsoft.windowsstore",
        "microsoft.windows.photos",
        "microsoft.windowscamera",
        "microsoft.windowsalarms",
        "microsoft.zunemusic",
        "microsoft.zunevideo",
        "microsoft.bingweather",
        "microsoft.bingnews",
        "microsoft.microsoftstickynotes",
        "mspaint.exe",
        "snippingtool.exe",
        "microsoft.windowssoundrecorder",
        "microsoft.windowsmaps",
        "microsoft.outlookforwindows",
        "microsoft.gamingapp",
        "microsoft.sechealthui",
        "regedit.exe",
        "control.exe",
        "mmc.exe",
        "reka.exe",
        "reka:downloads",
        "reka:trash",
        "reka:trash-full",
        "reka:overview",
    ];
    let mut icons: Vec<Image> =
        names.iter().filter_map(|name| Some(draw(art_of(name)?, side))).collect();
    icons.push(draw(Art::Calendar(25), side));
    // As programs have them: a disk, a square, a white cross, and something wide.
    let picture = |pixel: &dyn Fn(f32, f32) -> [u8; 4]| {
        let part = |v: i32| (v as f32 + 0.5) / 64.0 - 0.5;
        let pixels = (0..64 * 64).flat_map(|i| pixel(part(i % 64), part(i / 64))).collect();
        Image::new(Size { w: 64, h: 64 }, pixels).expect("a square")
    };
    let raw = [
        picture(&|x, y| match x.hypot(y) {
            r if r < 0.12 => [240, 140, 30, 255],
            r if r < 0.17 => [255; 4],
            r if r < 0.5 && y < 0.0 => [60, 60, 230, 255],
            r if r < 0.5 && x < 0.0 => [80, 170, 50, 255],
            r if r < 0.5 => [40, 200, 250, 255],
            _ => [0; 4],
        }),
        picture(&|x, y| {
            if (x * y * 40.0).sin() > 0.0 {
                [90, 60, 30, 255]
            } else {
                [200, 90, 60, 255]
            }
        }),
        picture(&|x, y| {
            if x.abs().min(y.abs()) < 0.08 && x.abs().max(y.abs()) < 0.4 {
                [255; 4]
            } else {
                [0; 4]
            }
        }),
        picture(&|_, y| if y.abs() < 0.2 { [30, 30, 220, 255] } else { [0; 4] }),
    ];
    icons.extend(raw.iter().map(|icon| dress(icon, side)));
    let columns = 10;
    let step = side + side / 8;
    let rows = (icons.len() as i32 + columns - 1) / columns;
    let size = Size { w: columns * step + 40, h: rows * step + 40 };
    let mut sketch = Sketch::new(size);
    sketch.picture(&scenery(size, false), 0, 0);
    for (i, icon) in icons.iter().enumerate() {
        let i = i as i32;
        sketch.picture(icon, 20 + i % columns * step, 20 + i / columns * step);
    }
    let picture = sketch.finish();
    let mut data = format!("P6 {} {} 255\n", size.w, size.h).into_bytes();
    data.extend(picture.pixels().chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
    std::fs::write(file, data)?;
    Ok(())
}
