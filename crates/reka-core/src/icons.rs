//! Icons of programs, all of the same shape: what comes from Windows is put on a plate, and the
//! programs of Windows itself get a picture drawn here.

use crate::config::{Color, Paint, Rgba};
use crate::geometry::Size;
use crate::image::Image;
use crate::path::Path;
use crate::raster::{self, Ink};
use crate::sketch::Sketch;
use crate::symbols::Symbol;

/// Part of the side that the plate takes. The rest is for its shadow.
const PLATE: f32 = 0.86;
/// Radius of its corners, for a side of 1.
const ROUND: f32 = 0.232;

const fn rgb(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    Color { r, g, b }
}

const WHITE: Color = rgb(0xffffff);
const BLACK: Color = rgb(0x000000);

fn down(from: impl Into<Rgba>, to: impl Into<Rgba>) -> Ink {
    Ink { paint: Paint { from: from.into(), to: to.into() }, angle: 90.0, even_odd: false }
}

/// Pictures that are drawn here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Art {
    /// A symbol on a plate, whose colors go from the top to the bottom.
    Plate {
        symbol: Symbol,
        top: u32,
        bottom: u32,
        ink: u32,
    },
    Files,
    Applications,
    Terminal,
    PowerShell,
    Notes,
    Calculator,
    /// The day of the month.
    Calendar(u8),
    Downloads,
    Trash {
        full: bool,
    },
}

const fn plate(symbol: Symbol, top: u32, bottom: u32) -> Art {
    Art::Plate { symbol, top, bottom, ink: 0xffffff }
}

/// The picture of a program of Windows, from what the shell calls it.
pub fn art_of(id: &str) -> Option<Art> {
    let id = id.to_lowercase();
    if let Some(name) = id.strip_prefix("reka:") {
        return Some(match name {
            "apps" => Art::Applications,
            "downloads" => Art::Downloads,
            "trash" => Art::Trash { full: false },
            "trash-full" => Art::Trash { full: true },
            "overview" => plate(Symbol::Cascade, 0x5e6ad2, 0x3b3f9e),
            _ => return None,
        });
    }
    // Applications of the store, by the name of their package.
    let packages: [(&str, Art); 26] = [
        ("windows.immersivecontrolpanel", plate(Symbol::Gear, 0xa7a9b0, 0x64666d)),
        ("microsoft.windowsterminal", Art::Terminal),
        ("microsoft.windowsnotepad", Art::Notes),
        ("microsoft.windowscalculator", Art::Calculator),
        ("microsoft.windowsstore", plate(Symbol::Shop, 0x3fb4ff, 0x0a63f0)),
        (
            "microsoft.windows.photos",
            Art::Plate { symbol: Symbol::Picture, top: 0xffffff, bottom: 0xe6eaf2, ink: 0xf0588a },
        ),
        ("microsoft.windowscamera", plate(Symbol::Camera, 0x9b9da4, 0x55575e)),
        ("microsoft.windowsalarms", plate(Symbol::Clock, 0x3a3a3e, 0x121214)),
        ("microsoft.zunemusic", plate(Symbol::Music, 0xff6a7d, 0xf0204a)),
        ("microsoft.zunevideo", plate(Symbol::Film, 0x49b9ff, 0x1c6ae8)),
        ("microsoft.bingweather", plate(Symbol::CloudSun, 0x4fb4f7, 0x1b62d6)),
        ("microsoft.bingnews", plate(Symbol::News, 0xff6b6b, 0xe3263f)),
        (
            "microsoft.microsoftstickynotes",
            Art::Plate { symbol: Symbol::Sticky, top: 0xffe37a, bottom: 0xf7bf2a, ink: 0x6b4a00 },
        ),
        ("microsoft.paint", plate(Symbol::Palette, 0xff9f43, 0xe8468a)),
        ("microsoft.screensketch", plate(Symbol::Scissors, 0x8d8ff5, 0x4b45c9)),
        ("microsoft.windowssoundrecorder", plate(Symbol::Microphone, 0xff6161, 0xc81e3a)),
        ("microsoft.windowsmaps", plate(Symbol::Map, 0x5fd38a, 0x1f9d58)),
        ("microsoft.windowscommunicationsapps", plate(Symbol::Mail, 0x4db5ff, 0x0b62f2)),
        ("microsoft.outlookforwindows", plate(Symbol::Mail, 0x4db5ff, 0x0b62f2)),
        ("microsoft.people", plate(Symbol::Person, 0xb99a7a, 0x7c5c3f)),
        ("microsoft.todos", plate(Symbol::Check, 0x6f8dff, 0x3150e0)),
        ("microsoft.gamingapp", plate(Symbol::Game, 0x54d169, 0x0f8a2f)),
        ("microsoft.xbox", plate(Symbol::Game, 0x54d169, 0x0f8a2f)),
        ("microsoft.sechealthui", plate(Symbol::Shield, 0x4fa8ff, 0x1550c8)),
        ("microsoft.windowsfeedbackhub", plate(Symbol::Chat, 0x8f7bff, 0x5138d8)),
        ("microsoft.gethelp", plate(Symbol::Question, 0x56b7ff, 0x1f6ff0)),
    ];
    if let Some((_, art)) = packages.iter().find(|(name, _)| id.contains(name)) {
        return Some(*art);
    }
    // Then programs, by the name of their file, and what the Start menu calls them.
    let file = id.rsplit(['\\', '/']).next().unwrap_or(&id);
    Some(match file {
        "explorer.exe" | "microsoft.windows.explorer" => Art::Files,
        "systemsettings.exe" => plate(Symbol::Gear, 0xa7a9b0, 0x64666d),
        "wt.exe"
        | "windowsterminal.exe"
        | "cmd.exe"
        | "conhost.exe"
        | "command prompt.lnk"
        | "invite de commandes.lnk" => Art::Terminal,
        "powershell.exe" | "pwsh.exe" | "powershell_ise.exe" | "windows powershell.lnk" => {
            Art::PowerShell
        }
        "notepad.exe" | "wordpad.exe" | "notepad.lnk" => Art::Notes,
        "calc.exe" | "calculatorapp.exe" | "win32calc.exe" => Art::Calculator,
        "taskmgr.exe" | "perfmon.exe" | "resmon.exe" | "task manager.lnk" => {
            Art::Plate { symbol: Symbol::Activity, top: 0x3c3f44, bottom: 0x111214, ink: 0x4be37b }
        }
        "mspaint.exe" => plate(Symbol::Palette, 0xff9f43, 0xe8468a),
        "snippingtool.exe" => plate(Symbol::Scissors, 0x8d8ff5, 0x4b45c9),
        "regedit.exe" => plate(Symbol::Boxes, 0x55c3d9, 0x1b6f9c),
        "control.exe" | "control panel.lnk" => plate(Symbol::Sliders, 0x8f939c, 0x51545b),
        "mmc.exe" => plate(Symbol::Tools, 0x8f939c, 0x51545b),
        "wmplayer.exe" => plate(Symbol::Music, 0xff6a7d, 0xf0204a),
        "osk.exe" => plate(Symbol::Keyboard, 0x8f939c, 0x51545b),
        "magnify.exe" => plate(Symbol::Search, 0x4db5ff, 0x0b62f2),
        "charmap.exe" => plate(Symbol::Command, 0x8f939c, 0x51545b),
        "cleanmgr.exe" | "dfrgui.exe" => plate(Symbol::Drive, 0x8f939c, 0x51545b),
        "mstsc.exe" => plate(Symbol::Display, 0x5aa9ff, 0x2456d8),
        "reka.exe" | "rekactl.exe" => plate(Symbol::Reka, 0x5b8cff, 0x3a2fc0),
        _ => return None,
    })
}

/// Draws one of them, in a square of this side.
pub fn draw(art: Art, side: i32) -> Image {
    let mut sketch = Sketch::new(Size { w: side, h: side });
    let frame = Frame::new(side);
    match art {
        Art::Plate { symbol, top, bottom, ink } => {
            frame.plate(&mut sketch, rgb(top), rgb(bottom));
            frame.symbol(&mut sketch, symbol, 0.56, rgb(ink));
        }
        Art::Files => files(&mut sketch, &frame),
        Art::Applications => applications(&mut sketch, &frame),
        Art::Terminal => terminal(&mut sketch, &frame, 0x3a3b40, 0x0e0f11, 0xffffff),
        Art::PowerShell => terminal(&mut sketch, &frame, 0x3f7fe0, 0x14357c, 0xffffff),
        Art::Notes => notes(&mut sketch, &frame),
        Art::Calculator => calculator(&mut sketch, &frame),
        Art::Calendar(day) => calendar(&mut sketch, &frame, day),
        Art::Downloads => folder(&mut sketch, &frame),
        Art::Trash { full } => trash(&mut sketch, &frame, full),
    }
    sketch.finish()
}

/// Where the plate is.
struct Frame {
    x: f32,
    y: f32,
    side: f32,
}

impl Frame {
    fn new(side: i32) -> Self {
        let whole = side as f32;
        let plate = whole * PLATE;
        let x = (whole - plate) / 2.0;
        // A little higher, for the shadow.
        Self { x, y: x - whole * 0.008, side: plate }
    }

    /// From parts of the plate to pixels.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.side, self.y + y * self.side)
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32) -> Path {
        let ((x, y), s) = (self.at(x, y), self.side);
        Path::pebble(x, y, w * s, h * s, radius * s)
    }

    fn shape(&self) -> Path {
        Path::pebble(self.x, self.y, self.side, self.side, self.side * ROUND)
    }

    fn shadow(&self, sketch: &mut Sketch) {
        let s = self.side;
        sketch.shadow((self.x, self.y + s * 0.018), (s, s), s * ROUND, s * 0.022, 0.34);
    }

    /// The plate itself, brighter along its upper edge.
    fn plate(&self, sketch: &mut Sketch, top: Color, bottom: Color) {
        self.shadow(sketch);
        sketch.fill(&self.shape(), &down(top, bottom));
        self.finish(sketch);
    }

    /// The light on the edges.
    fn finish(&self, sketch: &mut Sketch) {
        let line = (self.side * 0.012).max(0.8);
        let inner = Path::pebble(
            self.x + line,
            self.y + line,
            self.side - 2.0 * line,
            self.side - 2.0 * line,
            self.side * ROUND - line,
        );
        let edge = Ink { even_odd: true, ..down(WHITE.alpha(110), WHITE.alpha(26)) };
        sketch.fill(&self.shape().and(inner), &edge);
    }

    fn symbol(&self, sketch: &mut Sketch, symbol: Symbol, part: f32, color: Color) {
        let side = self.side * part;
        let start = (1.0 - part) / 2.0;
        let at = self.at(start, start);
        let below = (at.0, at.1 + self.side * 0.016);
        sketch.symbol(symbol, below, side, &Ink::plain(BLACK.alpha(38)));
        sketch.symbol(symbol, at, side, &Ink::plain(color));
    }
}

fn files(sketch: &mut Sketch, frame: &Frame) {
    frame.plate(sketch, rgb(0x63c5ff), rgb(0x1470f2));
    // A folder with a sheet inside.
    let back = frame.rect(0.17, 0.25, 0.32, 0.20, 0.05);
    sketch.fill(&back, &down(rgb(0xe8f4ff), rgb(0xc9e3ff)));
    sketch.fill(&frame.rect(0.17, 0.30, 0.66, 0.30, 0.055), &down(rgb(0xd6eaff), rgb(0xb8d9ff)));
    sketch.fill(&frame.rect(0.24, 0.335, 0.52, 0.30, 0.03), &Ink::plain(WHITE));
    let (x, y) = frame.at(0.17, 0.41);
    let s = frame.side;
    sketch.shadow((x, y), (0.66 * s, 0.34 * s), 0.06 * s, s * 0.018, 0.22);
    sketch.fill(&frame.rect(0.17, 0.40, 0.66, 0.36, 0.06), &down(WHITE, rgb(0xd9ebff)));
}

fn applications(sketch: &mut Sketch, frame: &Frame) {
    frame.plate(sketch, rgb(0xf4f5f8), rgb(0xcfd2da));
    const COLORS: [[u32; 2]; 9] = [
        [0xff7a6b, 0xf0403c],
        [0xffb340, 0xff8a00],
        [0xffd84d, 0xf5b800],
        [0x6ee07f, 0x25b84a],
        [0x55d8ea, 0x12a3c4],
        [0x5cb0ff, 0x1672f0],
        [0x8b8cff, 0x5452e0],
        [0xd07bff, 0x9a38e0],
        [0xff7ab8, 0xea3a86],
    ];
    for (i, [top, bottom]) in COLORS.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        let place = |n: f32| 0.17 + n * 0.235;
        let tile = frame.rect(place(column), place(row), 0.19, 0.19, 0.048);
        sketch.fill(&tile, &down(rgb(top), rgb(bottom)));
    }
}

fn terminal(sketch: &mut Sketch, frame: &Frame, top: u32, bottom: u32, ink: u32) {
    frame.plate(sketch, rgb(top), rgb(bottom));
    let s = frame.side;
    let point = |x: f32, y: f32| frame.at(x, y);
    // An arrow, made of two thick lines.
    let bar = |from: (f32, f32), to: (f32, f32)| {
        thick(point(from.0, from.1), point(to.0, to.1), 0.062 * s)
    };
    let arrow = bar((0.23, 0.29), (0.42, 0.44)).and(bar((0.42, 0.44), (0.23, 0.59)));
    sketch.fill(&arrow, &Ink::plain(rgb(ink)));
    sketch.fill(&bar((0.50, 0.61), (0.74, 0.61)), &Ink::plain(rgb(ink)));
}

/// A line with round ends.
fn thick(from: (f32, f32), to: (f32, f32), width: f32) -> Path {
    let angle = (to.1 - from.1).atan2(to.0 - from.0).to_degrees();
    let first = Path::arc(from, width / 2.0, angle + 90.0, angle + 270.0);
    let second = Path::arc(to, width / 2.0, angle - 90.0, angle + 90.0);
    first.joined(second)
}

fn notes(sketch: &mut Sketch, frame: &Frame) {
    frame.shadow(sketch);
    sketch.fill(&frame.shape(), &down(WHITE, rgb(0xf1f1f4)));
    // The binding, cut by the shape of the plate.
    let mut binding = Sketch::new(Size { w: whole(frame), h: whole(frame) });
    binding.fill(&frame.rect(-0.1, -0.1, 1.2, 0.36, 0.0), &down(rgb(0xffd64f), rgb(0xf7b500)));
    if let Some(mask) = raster::draw(&frame.shape(), (1.0, 1.0), (0.0, 0.0), &Ink::plain(WHITE)) {
        sketch.picture(&binding.finish().masked(&mask), 0, 0);
    }
    for i in 0..3 {
        let y = 0.42 + 0.155 * i as f32;
        sketch.fill(&frame.rect(0.17, y, 0.66, 0.022, 0.011), &Ink::plain(rgb(0xc4c6cd)));
    }
    frame.finish(sketch);
}

fn whole(frame: &Frame) -> i32 {
    (frame.side / PLATE).round() as i32
}

fn calculator(sketch: &mut Sketch, frame: &Frame) {
    frame.plate(sketch, rgb(0x4a4b50), rgb(0x1a1a1d));
    sketch.fill(&frame.rect(0.17, 0.15, 0.66, 0.17, 0.04), &down(rgb(0x2a2b2f), rgb(0x3a3b40)));
    sketch.fill(&frame.rect(0.63, 0.205, 0.14, 0.06, 0.02), &Ink::plain(WHITE));
    for row in 0..3 {
        for column in 0..4 {
            let (x, y) = (0.17 + 0.18 * column as f32, 0.39 + 0.165 * row as f32);
            let color = if column == 3 {
                down(rgb(0xffb03a), rgb(0xf58a00))
            } else {
                down(rgb(0xb9bbc2), rgb(0x8c8e96))
            };
            sketch.fill(&frame.rect(x, y, 0.12, 0.12, 0.06), &color);
        }
    }
}

fn calendar(sketch: &mut Sketch, frame: &Frame, day: u8) {
    frame.plate(sketch, WHITE, rgb(0xf0f0f3));
    sketch.fill(&frame.rect(0.34, 0.15, 0.32, 0.065, 0.03), &Ink::plain(rgb(0xf5403b)));
    // A figure per letter, in the middle of what is left.
    let figures: Vec<_> = day
        .to_string()
        .bytes()
        .map(|digit| &FIGURES[usize::from(digit.wrapping_sub(b'0') % 10)])
        .collect();
    let height = 0.44;
    let width: f32 = figures.iter().map(|(width, _)| width * height).sum();
    let mut x = 0.5 - width / 2.0;
    let zoom = height * frame.side;
    for (width, outline) in figures {
        if let Ok(path) = Path::parse(outline) {
            let ink = Ink::plain(rgb(0x2b2b2e));
            sketch.fill_with(&path, (zoom, zoom), frame.at(x, 0.32), &ink);
        }
        x += width * height;
    }
}

/// The outlines of the figures of Inter, for a height of 1, with the room that each one takes.
const FIGURES: [(f32, &str); 10] = [
    (
        0.86,
        "M0.43 1.016Q0.314 1.016 0.23 0.953Q0.146 0.89 0.1 0.774Q0.054 0.659 0.054 0.501\
         Q0.054 0.342 0.1 0.226Q0.146 0.111 0.23 0.047Q0.314 -0.016 0.43 -0.016\
         Q0.546 -0.016 0.63 0.047Q0.715 0.11 0.76 0.226Q0.805 0.342 0.805 0.501\
         Q0.805 0.659 0.76 0.774Q0.715 0.89 0.63 0.953Q0.546 1.016 0.43 1.016ZM0.43 0.889\
         Q0.503 0.889 0.555 0.842Q0.608 0.795 0.636 0.708Q0.664 0.621 0.664 0.501\
         Q0.664 0.379 0.636 0.292Q0.608 0.205 0.555 0.158Q0.503 0.111 0.43 0.111\
         Q0.357 0.111 0.304 0.158Q0.252 0.205 0.223 0.292Q0.195 0.379 0.195 0.501\
         Q0.195 0.621 0.223 0.708Q0.252 0.795 0.304 0.842Q0.357 0.889 0.43 0.889Z",
    ),
    (0.511, "M0.419 0V1H0.275V0.146H0.274L0.03 0.306V0.164L0.279 0Z"),
    (
        0.789,
        "M0.056 1V0.882L0.415 0.561Q0.472 0.509 0.511 0.468Q0.549 0.427 0.568 0.386\
         Q0.587 0.346 0.587 0.296Q0.587 0.239 0.564 0.197Q0.541 0.156 0.498 0.133\
         Q0.456 0.111 0.397 0.111Q0.334 0.111 0.289 0.138Q0.244 0.164 0.22 0.213\
         Q0.196 0.262 0.196 0.33H0.057Q0.057 0.228 0.099 0.149Q0.141 0.071 0.217 0.028\
         Q0.294 -0.016 0.397 -0.016Q0.493 -0.016 0.568 0.022Q0.642 0.061 0.685 0.13\
         Q0.728 0.199 0.728 0.289Q0.728 0.356 0.703 0.413Q0.679 0.47 0.63 0.526\
         Q0.582 0.582 0.509 0.646L0.258 0.872V0.873H0.733V1Z",
    ),
    (
        0.832,
        "M0.42 1.016Q0.31 1.016 0.229 0.972Q0.148 0.929 0.103 0.853Q0.059 0.777 0.059 0.681\
         H0.206Q0.206 0.747 0.231 0.794Q0.256 0.842 0.304 0.867Q0.352 0.892 0.417 0.892\
         Q0.481 0.892 0.529 0.87Q0.577 0.848 0.604 0.808Q0.632 0.768 0.632 0.714\
         Q0.632 0.664 0.603 0.628Q0.574 0.591 0.522 0.57Q0.47 0.549 0.401 0.549H0.318V0.428\
         H0.401Q0.462 0.428 0.508 0.409Q0.554 0.39 0.579 0.356Q0.605 0.321 0.605 0.275\
         Q0.605 0.223 0.581 0.186Q0.557 0.148 0.514 0.128Q0.472 0.107 0.414 0.107\
         Q0.355 0.107 0.312 0.13Q0.269 0.152 0.246 0.194Q0.223 0.236 0.223 0.294H0.08\
         Q0.08 0.203 0.122 0.133Q0.164 0.063 0.24 0.023Q0.315 -0.016 0.415 -0.016\
         Q0.51 -0.016 0.585 0.02Q0.66 0.056 0.704 0.119Q0.747 0.182 0.747 0.264\
         Q0.747 0.342 0.697 0.401Q0.648 0.459 0.564 0.482V0.484Q0.63 0.494 0.678 0.527\
         Q0.726 0.56 0.752 0.61Q0.778 0.659 0.778 0.718Q0.778 0.805 0.732 0.872\
         Q0.685 0.94 0.604 0.978Q0.523 1.016 0.42 1.016Z",
    ),
    (
        0.867,
        "M0.036 0.767V0.648L0.502 0H0.685V0.642H0.83V0.767H0.685V1H0.543V0.767ZM0.543 0.642\
         V0.156H0.542L0.194 0.641V0.642Z",
    ),
    (
        0.803,
        "M0.403 1.014Q0.303 1.014 0.225 0.974Q0.146 0.934 0.1 0.864Q0.054 0.794 0.049 0.704\
         H0.195Q0.199 0.758 0.227 0.799Q0.254 0.841 0.3 0.865Q0.346 0.889 0.403 0.889\
         Q0.464 0.889 0.509 0.861Q0.555 0.833 0.581 0.784Q0.606 0.734 0.606 0.671\
         Q0.606 0.607 0.582 0.558Q0.557 0.509 0.513 0.482Q0.468 0.454 0.41 0.454\
         Q0.333 0.454 0.278 0.485Q0.223 0.516 0.202 0.575H0.062L0.095 0H0.693V0.128H0.228\
         L0.206 0.422H0.207Q0.252 0.375 0.308 0.352Q0.364 0.329 0.432 0.329\
         Q0.501 0.329 0.559 0.354Q0.617 0.379 0.659 0.425Q0.702 0.47 0.726 0.533\
         Q0.749 0.595 0.749 0.668Q0.749 0.77 0.706 0.848Q0.662 0.926 0.585 0.97\
         Q0.507 1.014 0.403 1.014Z",
    ),
    (
        0.818,
        "M0.417 1.016Q0.331 1.016 0.263 0.984Q0.196 0.952 0.149 0.891Q0.103 0.829 0.079 0.74\
         Q0.054 0.651 0.054 0.537Q0.054 0.411 0.077 0.31Q0.1 0.208 0.147 0.135\
         Q0.194 0.062 0.265 0.023Q0.336 -0.016 0.431 -0.016Q0.522 -0.016 0.592 0.018\
         Q0.661 0.053 0.703 0.115Q0.746 0.177 0.754 0.257H0.611Q0.599 0.189 0.553 0.149\
         Q0.507 0.109 0.435 0.109Q0.354 0.109 0.3 0.155Q0.247 0.201 0.221 0.282\
         Q0.195 0.364 0.195 0.47H0.196Q0.219 0.431 0.257 0.403Q0.295 0.375 0.342 0.36\
         Q0.39 0.346 0.443 0.346Q0.536 0.346 0.608 0.389Q0.68 0.432 0.722 0.507\
         Q0.764 0.582 0.764 0.678Q0.764 0.778 0.719 0.854Q0.675 0.93 0.597 0.973\
         Q0.519 1.016 0.417 1.016ZM0.417 0.891Q0.474 0.891 0.52 0.862Q0.566 0.834 0.593 0.785\
         Q0.62 0.737 0.62 0.678Q0.62 0.619 0.594 0.571Q0.568 0.524 0.522 0.496\
         Q0.477 0.468 0.42 0.468Q0.377 0.468 0.34 0.485Q0.303 0.501 0.275 0.53\
         Q0.247 0.558 0.231 0.597Q0.215 0.635 0.215 0.679Q0.215 0.738 0.242 0.786\
         Q0.269 0.834 0.315 0.862Q0.361 0.891 0.417 0.891Z",
    ),
    (0.724, "M0.101 1 0.542 0.13V0.129H0.032V0H0.692V0.133L0.256 1Z"),
    (
        0.815,
        "M0.407 1.016Q0.303 1.016 0.224 0.98Q0.144 0.944 0.099 0.88Q0.054 0.816 0.054 0.734\
         Q0.054 0.666 0.084 0.611Q0.113 0.556 0.163 0.521Q0.213 0.487 0.276 0.479\
         Q0.194 0.464 0.142 0.403Q0.09 0.343 0.09 0.253Q0.09 0.175 0.131 0.114\
         Q0.172 0.054 0.244 0.019Q0.315 -0.016 0.407 -0.016Q0.499 -0.016 0.571 0.018\
         Q0.642 0.053 0.683 0.114Q0.724 0.175 0.724 0.253Q0.724 0.342 0.672 0.403\
         Q0.62 0.464 0.539 0.479Q0.602 0.487 0.652 0.521Q0.702 0.557 0.731 0.612\
         Q0.76 0.666 0.76 0.734Q0.76 0.816 0.715 0.88Q0.67 0.944 0.591 0.98\
         Q0.511 1.016 0.407 1.016ZM0.407 0.895Q0.469 0.895 0.515 0.873\
         Q0.561 0.852 0.586 0.814Q0.611 0.776 0.611 0.725Q0.611 0.672 0.585 0.632\
         Q0.559 0.591 0.513 0.568Q0.467 0.545 0.407 0.545Q0.348 0.545 0.301 0.568\
         Q0.255 0.591 0.229 0.632Q0.202 0.672 0.202 0.725Q0.202 0.776 0.228 0.814\
         Q0.253 0.852 0.299 0.873Q0.346 0.895 0.407 0.895ZM0.407 0.425\
         Q0.459 0.425 0.498 0.405Q0.537 0.385 0.559 0.349Q0.581 0.312 0.581 0.264\
         Q0.581 0.217 0.559 0.181Q0.537 0.146 0.498 0.126Q0.46 0.106 0.407 0.106\
         Q0.355 0.106 0.316 0.126Q0.277 0.146 0.255 0.181Q0.234 0.217 0.234 0.264\
         Q0.234 0.312 0.255 0.348Q0.277 0.385 0.316 0.405Q0.356 0.425 0.407 0.425Z",
    ),
    (
        0.818,
        "M0.385 1.016Q0.294 1.016 0.224 0.982Q0.154 0.947 0.111 0.885Q0.068 0.823 0.059 0.743\
         H0.202Q0.215 0.811 0.261 0.851Q0.307 0.891 0.38 0.891Q0.462 0.891 0.515 0.845\
         Q0.568 0.799 0.595 0.717Q0.621 0.636 0.621 0.53H0.619Q0.596 0.568 0.559 0.595\
         Q0.522 0.622 0.475 0.636Q0.428 0.65 0.375 0.65Q0.283 0.65 0.21 0.607\
         Q0.138 0.564 0.096 0.49Q0.054 0.415 0.054 0.32Q0.054 0.22 0.099 0.144\
         Q0.143 0.068 0.221 0.026Q0.299 -0.016 0.401 -0.016Q0.487 -0.016 0.554 0.016\
         Q0.621 0.048 0.668 0.109Q0.715 0.171 0.739 0.26Q0.764 0.349 0.764 0.463\
         Q0.764 0.589 0.74 0.69Q0.717 0.792 0.67 0.865Q0.623 0.938 0.551 0.977\
         Q0.48 1.016 0.385 1.016ZM0.397 0.527Q0.44 0.527 0.478 0.511Q0.515 0.495 0.543 0.467\
         Q0.571 0.438 0.587 0.401Q0.603 0.363 0.603 0.319Q0.603 0.26 0.576 0.212\
         Q0.549 0.165 0.503 0.137Q0.457 0.109 0.401 0.109Q0.344 0.109 0.298 0.137\
         Q0.252 0.165 0.224 0.213Q0.197 0.26 0.197 0.32Q0.197 0.379 0.224 0.426\
         Q0.25 0.472 0.296 0.5Q0.342 0.527 0.397 0.527Z",
    ),
];

/// Without a plate: folders have their own shape.
fn folder(sketch: &mut Sketch, frame: &Frame) {
    let s = frame.side;
    let (x, y) = frame.at(0.01, 0.17);
    sketch.shadow((x, y), (0.98 * s, 0.70 * s), 0.08 * s, s * 0.02, 0.30);
    let back = down(rgb(0x4fb0ef), rgb(0x2f8fdc));
    sketch.fill(&frame.rect(0.01, 0.11, 0.42, 0.24, 0.06), &back);
    sketch.fill(&frame.rect(0.01, 0.175, 0.98, 0.40, 0.07), &back);
    sketch.fill(&frame.rect(0.01, 0.255, 0.98, 0.625, 0.075), &down(rgb(0x8fd3fb), rgb(0x52b1ee)));
    sketch.fill(&frame.rect(0.03, 0.258, 0.94, 0.012, 0.006), &Ink::plain(WHITE.alpha(120)));
    let side = 0.36;
    let at = frame.at(0.5 - side / 2.0, 0.565 - side / 2.0);
    sketch.symbol(Symbol::Inbox, at, side * s, &Ink::plain(rgb(0x2a7fc4).alpha(210)));
}

fn trash(sketch: &mut Sketch, frame: &Frame, full: bool) {
    let s = frame.side;
    let p = |x: f32, y: f32| frame.at(x, y);
    // Narrower at the bottom.
    let sides = |inset: f32| {
        let steps = [
            (0.17 + inset, 0.16 + inset),
            (0.83 - inset, 0.16 + inset),
            (0.755 - inset, 0.90 - inset),
            (0.70 - inset, 0.95 - inset),
            (0.30 + inset, 0.95 - inset),
            (0.245 + inset, 0.90 - inset),
        ];
        Path::polygon(&steps.map(|(x, y)| p(x, y)))
    };
    let (x, y) = p(0.27, 0.45);
    sketch.shadow((x, y), (0.46 * s, 0.47 * s), 0.05 * s, s * 0.035, 0.30);
    if full {
        // Crumpled paper.
        let ball = |x: f32, y: f32, r: f32, tint: u32| {
            let (cx, cy) = p(x, y);
            let corners: Vec<(f32, f32)> = (0..9)
                .map(|i| {
                    let angle = i as f32 * 40.0 + 11.0;
                    let r = r * s * if i % 2 == 0 { 1.0 } else { 0.84 };
                    let (sin, cos) = angle.to_radians().sin_cos();
                    (cx + r * cos, cy + r * sin)
                })
                .collect();
            (Path::polygon(&corners), tint)
        };
        for (path, tint) in [
            ball(0.36, 0.17, 0.115, 0xe4e6ec),
            ball(0.62, 0.15, 0.13, 0xf4f5f8),
            ball(0.49, 0.11, 0.12, 0xffffff),
        ] {
            sketch.fill(&path, &down(rgb(tint), rgb(0xc3c7d1)));
        }
    }
    sketch.fill(&sides(0.0), &down(rgb(0xf7f8fb).alpha(222), rgb(0xb8bdc9).alpha(214)));
    for i in 0..5 {
        let part = i as f32 / 4.0;
        let (top, bottom) = (0.265 + 0.47 * part, 0.325 + 0.35 * part);
        let line = thick(p(top, 0.29), p(bottom, 0.86), 0.024 * s);
        sketch.fill(&line, &Ink::plain(rgb(0x7d8493).alpha(120)));
    }
    // Its rim, seen from above.
    let ring = frame.rect(0.145, 0.13, 0.71, 0.085, 0.0425);
    sketch.fill(&ring, &down(WHITE, rgb(0xccd0da)));
    let hole = frame.rect(0.185, 0.15, 0.63, 0.045, 0.0225);
    if !full {
        sketch.fill(&hole, &down(rgb(0x8a909d), rgb(0xaab0bc)));
    }
}

// ----- Icons that come from programs -----

/// Gives an icon the shape of the others: it fills the plate if it is already like one, and is
/// put on it otherwise.
pub fn dress(icon: &Image, side: i32) -> Image {
    let mut sketch = Sketch::new(Size { w: side, h: side });
    let frame = Frame::new(side);
    let bare = without_frame(icon);
    let icon = bare.as_ref().unwrap_or(icon);
    let look = Look::of(icon);
    let content = icon.crop(look.x, look.y, look.w, look.h);
    if look.is_plate() {
        frame.shadow(&mut sketch);
        // A little larger: its own corners must not be seen.
        let grown = if look.has_corners { 1.04 } else { 1.0 };
        let size = (frame.side * grown).round() as i32;
        let place = |start: f32| (start - (size as f32 - frame.side) / 2.0).round() as i32;
        let mut layer = Sketch::new(Size { w: side, h: side });
        layer.picture(
            &content.stretched(Size { w: size, h: size }),
            place(frame.x),
            place(frame.y),
        );
        let white = Ink::plain(WHITE);
        if let Some(mask) = raster::draw(&frame.shape(), (1.0, 1.0), (0.0, 0.0), &white) {
            sketch.picture(&layer.finish().masked(&mask), 0, 0);
        }
        frame.finish(&mut sketch);
        return sketch.finish();
    }
    if look.brightness > 0.82 {
        // White symbols would vanish.
        frame.plate(&mut sketch, rgb(0x5a5c63), rgb(0x26272b));
    } else {
        frame.plate(&mut sketch, rgb(0xffffff), rgb(0xe3e5eb));
    }
    // Round ones can be larger than those that go into the corners.
    let part = if look.filled < 0.82 { 0.74 } else { 0.66 };
    let largest = look.w.max(look.h).max(1) as f32;
    let scale = frame.side * part / largest;
    let size = Size {
        w: (look.w as f32 * scale).round() as i32,
        h: (look.h as f32 * scale).round() as i32,
    };
    let content = content.stretched(size);
    let center = |start: f32, length: i32| (start + (frame.side - length as f32) / 2.0).round();
    let Size { w, h } = content.size();
    sketch.picture(&content, center(frame.x, w) as i32, center(frame.y, h) as i32);
    sketch.finish()
}

/// The shell draws a thin frame around the icons that only exist in small. What is inside, if
/// this is one of them.
fn without_frame(icon: &Image) -> Option<Image> {
    /// Thickness of the frame, at most, and empty room inside it, at least, as parts of the side.
    const THICK: f32 = 0.035;
    const FREE: f32 = 0.12;
    let Look { x, y, w, h, .. } = Look::of(icon);
    if w < 24 || h < 24 {
        return None;
    }
    let width = icon.size().w;
    let is_there = |x: i32, y: i32| icon.pixels()[((y * width + x) * 4 + 3) as usize] > 40;
    // How much of the outline of a smaller rectangle is covered, between its corners.
    let outline = |by: i32| {
        let (left, right, top, bottom) = (x + by, x + w - 1 - by, y + by, y + h - 1 - by);
        let skip = (w.min(h) / 8).max(2);
        let columns = (left + skip..=right - skip).flat_map(|x| [(x, top), (x, bottom)]);
        let lines = (top + skip..=bottom - skip).flat_map(|y| [(left, y), (right, y)]);
        let (mut count, mut covered) = (0u32, 0u32);
        for (x, y) in columns.chain(lines) {
            count += 1;
            covered += u32::from(is_there(x, y));
        }
        covered as f32 / count.max(1) as f32
    };
    let side = w.min(h) as f32;
    let (thick, free) = ((side * THICK).ceil() as i32 + 1, (side * FREE) as i32);
    let is_framed = outline(0) > 0.9 && (thick..=free).all(|by| outline(by) < 0.02);
    let inner = is_framed
        .then(|| icon.crop(x + thick, y + thick, (w - 2 * thick).max(1), (h - 2 * thick).max(1)))?;
    // Maybe there is nothing else.
    (Look::of(&inner).filled > 0.0).then_some(inner)
}

/// What an icon looks like.
#[derive(Clone, Copy, Debug)]
struct Look {
    /// The part where there is something.
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// How much of this part is covered.
    filled: f32,
    has_corners: bool,
    /// Average, from 0 to 1.
    brightness: f32,
}

impl Look {
    fn of(icon: &Image) -> Self {
        let Size { w, h } = icon.size();
        let pixels = icon.pixels();
        let alpha = |x: i32, y: i32| pixels[((y * w + x) * 4 + 3) as usize];
        let is_there = |x: i32, y: i32| alpha(x, y) > 40;
        let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
        for y in 0..h {
            for x in (0..w).filter(|x| is_there(*x, y)) {
                (left, top) = (left.min(x), top.min(y));
                (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
            }
        }
        if left >= right || top >= bottom {
            let nothing =
                Self { x: 0, y: 0, w, h, filled: 0.0, has_corners: true, brightness: 0.0 };
            return nothing;
        }
        let (mut covered, mut light, mut seen) = (0.0f32, 0.0f32, 0.0f32);
        for y in top..bottom {
            for x in left..right {
                let at = ((y * w + x) * 4) as usize;
                let part = f32::from(pixels[at + 3]) / 255.0;
                covered += part;
                if part > 0.5 {
                    let value = |i: usize| f32::from(pixels[at + i]) / 255.0 / part;
                    light += value(0) * 0.07 + value(1) * 0.72 + value(2) * 0.21;
                    seen += 1.0;
                }
            }
        }
        let (width, height) = (right - left, bottom - top);
        let corner = |x: i32, y: i32| !is_there(x.clamp(0, w - 1), y.clamp(0, h - 1));
        Self {
            x: left,
            y: top,
            w: width,
            h: height,
            filled: covered / (width * height) as f32,
            has_corners: corner(left, top)
                || corner(right - 1, top)
                || corner(left, bottom - 1)
                || corner(right - 1, bottom - 1),
            brightness: if seen > 0.0 { light / seen } else { 0.0 },
        }
    }

    /// Whether it is a square, maybe with round corners.
    fn is_plate(&self) -> bool {
        let is_square = self.w.abs_diff(self.h) as f32 <= self.w.max(self.h) as f32 * 0.04;
        is_square && self.filled > 0.90
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(side: i32, pixel: impl Fn(f32, f32) -> [u8; 4]) -> Image {
        let part = |v: i32| (v as f32 + 0.5) / side as f32 - 0.5;
        let pixels = (0..side * side).flat_map(|i| pixel(part(i % side), part(i / side)));
        Image::new(Size { w: side, h: side }, pixels.collect()).unwrap()
    }

    fn pixel(image: &Image, x: f32, y: f32) -> [u8; 4] {
        let side = image.size().w;
        let (x, y) = ((x * side as f32) as i32, (y * side as f32) as i32);
        let at = ((y * side + x) * 4) as usize;
        image.pixels()[at..at + 4].try_into().unwrap()
    }

    const RED: [u8; 4] = [30, 30, 220, 255];

    #[test]
    fn frames_are_removed() {
        let line = |x: f32, y: f32| x.abs().max(y.abs()) > 0.475;
        let framed = image(104, |x, y| match (line(x, y), x.abs().max(y.abs()) < 0.15) {
            (true, _) => [230, 230, 230, 255],
            (_, true) => RED,
            _ => [0; 4],
        });
        let bare = without_frame(&framed).unwrap();
        assert!(Look::of(&bare).w.abs_diff(31) <= 2, "{:?}", Look::of(&bare));
        // Large enough on its plate, which has no trace of the frame.
        let icon = dress(&framed, 200);
        assert_eq!(pixel(&icon, 0.5, 0.5), RED);
        assert_eq!(pixel(&icon, 0.32, 0.5), RED);
        // What has a border of its own, or nothing else, stays as it is.
        let button = image(104, |x, y| if line(x, y) { [9, 9, 9, 255] } else { RED });
        assert!(without_frame(&button).is_none());
        let empty = image(104, |x, y| if line(x, y) { [9, 9, 9, 255] } else { [0; 4] });
        assert!(without_frame(&empty).is_none());
        let disc = image(104, |x, y| if x.hypot(y) < 0.5 { RED } else { [0; 4] });
        assert!(without_frame(&disc).is_none());
    }

    #[test]
    fn squares_fill_the_plate() {
        let dressed = dress(&image(64, |_, _| RED), 100);
        assert_eq!(dressed.size(), Size { w: 100, h: 100 });
        assert_eq!(pixel(&dressed, 0.5, 0.5), RED);
        // Up to its edge, but not in its corners.
        assert_eq!(pixel(&dressed, 0.12, 0.5)[3], 255);
        assert!(pixel(&dressed, 0.09, 0.08)[3] < 120);
        assert_eq!(pixel(&dressed, 0.0, 0.0)[3], 0);
    }

    #[test]
    fn other_shapes_are_put_on_a_plate() {
        let circle = image(64, |x, y| if x.hypot(y) < 0.5 { RED } else { [0; 4] });
        let dressed = dress(&circle, 100);
        assert_eq!(pixel(&dressed, 0.5, 0.5), RED);
        let plate = pixel(&dressed, 0.5, 0.12);
        assert!(plate[0] > 230 && plate[3] == 255, "{plate:?}");
        // White on white would be invisible.
        let white =
            image(64, |x, y| if x.abs() < 0.1 || y.abs() < 0.1 { [255; 4] } else { [0; 4] });
        let plate = pixel(&dress(&white, 100), 0.2, 0.3);
        assert!(plate[0] < 100 && plate[3] == 255, "{plate:?}");
        // There may be nothing at all.
        assert_eq!(dress(&image(8, |_, _| [0; 4]), 40).size(), Size { w: 40, h: 40 });
    }

    #[test]
    fn programs_of_windows_are_known() {
        for (id, expected) in [
            (r"C:\Windows\explorer.exe", Art::Files),
            (r"C:\WINDOWS\System32\Notepad.exe", Art::Notes),
            (r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Art::Terminal),
            (r"shell:AppsFolder\Microsoft.Windows.Explorer", Art::Files),
            ("reka:trash-full", Art::Trash { full: true }),
        ] {
            assert_eq!(art_of(id), Some(expected), "{id}");
        }
        for id in [r"C:\Program Files\Google\Chrome\Application\chrome.exe", "", "reka:nothing"] {
            assert_eq!(art_of(id), None, "{id}");
        }
    }

    #[test]
    fn every_picture_can_be_drawn() {
        let arts = [
            plate(Symbol::Gear, 0xa7a9b0, 0x64666d),
            Art::Files,
            Art::Applications,
            Art::Terminal,
            Art::PowerShell,
            Art::Notes,
            Art::Calculator,
            Art::Calendar(7),
            Art::Calendar(28),
            Art::Downloads,
            Art::Trash { full: false },
            Art::Trash { full: true },
        ];
        for art in arts {
            for side in [16, 48, 129] {
                let image = draw(art, side);
                assert_eq!(image.size(), Size { w: side, h: side });
                assert!(pixel(&image, 0.5, 0.5)[3] > 180, "{art:?} {side}");
                assert!(pixel(&image, 0.0, 0.0)[3] < 40, "{art:?} {side}");
            }
        }
    }
}
