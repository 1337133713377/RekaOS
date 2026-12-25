//! Writes the wallpapers: `scenery <directory> <width> <height>`.

use reka_core::scenery::scenery;
use reka_core::Size;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [directory, w, h] = &arguments[..] else { return Err("three arguments".into()) };
    let size = Size { w: w.parse()?, h: h.parse()? };
    for (name, is_light) in [("night", false), ("day", true)] {
        let picture = scenery(size, is_light);
        let mut file = format!("P6 {} {} 255\n", size.w, size.h).into_bytes();
        file.extend(picture.pixels().chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
        std::fs::write(std::path::Path::new(directory).join(format!("{name}.ppm")), file)?;
    }
    Ok(())
}
