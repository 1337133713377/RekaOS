//! How loud each application is, and where sound goes.

use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::action::Action;
use reka_core::bar::{Command, Icon};
use reka_core::image::Image;
use reka_core::mixer::{Eager, Mixer, Row, Target};
use reka_core::theme::readable;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_M, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};

use super::bar::glyph;
use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::catalog::{Catalog, Message};
use super::launcher::icon_side;
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const WIDTH: f32 = 350.0;
const PADDING: f32 = 8.0;
/// Of the lines with a volume, when there is enough room for all of them, and at least.
const HIGH: f32 = 52.0;
const LOW: f32 = 36.0;
const LINE: f32 = 34.0;
const SEPARATOR: f32 = 9.0;
/// Room for the icon, which mutes.
const ICON_WIDTH: f32 = 46.0;
const ICON: f32 = 24.0;
/// Room for the volume in figures.
const PERCENT_WIDTH: f32 = 52.0;
const RADIUS: f32 = 10.0;
/// Between the panel and what it belongs to.
const DISTANCE: f64 = 6.0;
/// How long to stay invisible without knowing what to show.
const PATIENCE: Duration = Duration::from_millis(300);
/// Percentage points, for a key and for a notch of the wheel.
const STEP: i8 = 5;
const WHEEL_STEP: i32 = 2;
const NOTCH: i32 = 120;

const SPEAKERS: &str = "\u{e7f5}";
const HEADPHONES: &str = "\u{e7f6}";
const SETTINGS: &str = "\u{e713}";
const CHECK: &str = "\u{e73e}";

/// What a point of a line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Icon,
    Slider,
    Rest,
}

/// Where everything is, in logical pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    lines: Vec<(Row, Area)>,
    separators: Vec<f32>,
    height: f32,
}

impl Layout {
    /// `room` is the height of the screen. If it is not enough, the last applications are left
    /// out: that takes twenty of them.
    pub fn new(mixer: &Mixer, room: f32) -> Self {
        let mut rows = mixer.rows();
        let kind = |row: &Row| match row {
            Row::Volume(Target::Master) => 0,
            Row::Volume(Target::App(_)) => 1,
            Row::Output(_) => 2,
            Row::Settings => 3,
        };
        let volumes = rows.iter().filter(|row| kind(row) < 2).count();
        let others = rows.len() - volumes;
        // With the message that takes the place of the volumes.
        let rest = 2.0 * PADDING + 3.0 * SEPARATOR + (others.max(1) + 1) as f32 * LINE;
        let left = (room - rest).max(LOW);
        let high = (left / volumes.max(1) as f32).clamp(LOW, HIGH);
        let most = (left / high) as usize;
        let mut place = 0;
        rows.retain(|row| {
            place += usize::from(kind(row) < 2);
            kind(row) >= 2 || place <= most
        });

        let mut layout = Self::default();
        let mut y = PADDING;
        if volumes == 0 {
            y += LINE;
        }
        let mut last = if volumes == 0 { 0 } else { kind(&rows[0]) };
        for row in rows {
            if kind(&row) != last {
                layout.separators.push(y + SEPARATOR / 2.0);
                y += SEPARATOR;
                last = kind(&row);
            }
            let h = if kind(&row) < 2 { high } else { LINE };
            layout.lines.push((row, Area::new(PADDING, y, WIDTH - 2.0 * PADDING, h)));
            y += h;
        }
        layout.height = y + PADDING;
        layout
    }

    pub fn size(&self, scale: f64) -> Size {
        let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
        Size { w: pixels(WIDTH), h: pixels(self.height) }
    }
}

/// Where the volume of a line can be changed. It is thinner than that.
fn slider(line: Area) -> Area {
    let y = line.y + line.h * 0.46;
    Area::new(line.x + ICON_WIDTH, y, line.w - ICON_WIDTH - PERCENT_WIDTH, line.bottom() - y)
}

pub struct MixerPanel {
    panel: Panel,
    config: Arc<Config>,
    catalog: Arc<Catalog>,
    messages: Sender<Message>,
    spot: Spot,
    anchor: Rect,
    rect: Rect,
    eager: Eager,
    shown: Mixer,
    layout: Layout,
    selected: Option<Row>,
    /// Whose volume follows the mouse.
    held: Option<Target>,
    /// Smaller than a step.
    turned: i32,
    opened: Instant,
    is_known: bool,
    drawn: Option<Look>,
}

/// What the drawing depends on.
#[derive(Clone, PartialEq)]
struct Look {
    mixer: Mixer,
    selected: Option<Row>,
    held: Option<Target>,
    icons: Vec<Option<u64>>,
}

impl MixerPanel {
    /// `anchor` is what was clicked.
    pub(super) fn open(
        canvas: &Canvas,
        spot: Spot,
        anchor: Rect,
        programs: &(Arc<Catalog>, Sender<Message>),
        live: &Live,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let (catalog, messages) = programs;
        let mut mixer = Self {
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            catalog: catalog.clone(),
            messages: messages.clone(),
            spot,
            anchor,
            rect: Rect::default(),
            eager: Eager::default(),
            shown: Mixer::default(),
            layout: Layout::default(),
            selected: Some(Row::Volume(Target::Master)),
            held: None,
            turned: 0,
            opened: Instant::now(),
            is_known: false,
            drawn: None,
        };
        // A window without a drawing has no size, and could not be shown.
        mixer.refresh(canvas, live)?;
        Ok(mixer)
    }

    fn icon(&self, program: &str) -> Option<Arc<Image>> {
        self.catalog.icon(program)
    }

    fn at(&self, p: Point) -> Option<(&Row, Part)> {
        let scale = self.spot.scale as f32;
        let is_in = |area: Area| area.to_pixels(scale).contains(p);
        let (row, area) = self.layout.lines.iter().find(|(_, area)| is_in(*area))?;
        let part = match row {
            Row::Volume(_) if is_in(Area { w: ICON_WIDTH, ..*area }) => Part::Icon,
            Row::Volume(_) if is_in(slider(*area).inset(-6.0)) => Part::Slider,
            _ => Part::Rest,
        };
        Some((row, part))
    }

    /// The volume that a point stands for.
    fn follow(&mut self, target: &Target, p: Point) -> Option<Command> {
        let row = Row::Volume(target.clone());
        let (_, area) = self.layout.lines.iter().find(|(known, _)| *known == row)?;
        let track = slider(*area).to_pixels(self.spot.scale as f32);
        let part = f64::from(p.x - track.x) / f64::from(track.w.max(1));
        self.eager.set_percent(
            target,
            (part * 100.0).round().clamp(0.0, 100.0) as u8,
            Instant::now(),
        )
    }

    fn change(&mut self, row: Option<&Row>, by: i8) -> Option<Command> {
        let target = match row {
            Some(Row::Volume(target)) => target.clone(),
            _ => Target::Master,
        };
        self.eager.change_percent(&target, by, Instant::now())
    }

    fn turn(&mut self, delta: i32, at: Point) -> Option<Command> {
        // Touchpads turn it little by little.
        self.turned += delta * WHEEL_STEP;
        let steps = self.turned / NOTCH;
        self.turned -= steps * NOTCH;
        let row = self.at(at).map(|(row, _)| row.clone());
        let by = steps.clamp(-100, 100) as i8;
        (by != 0).then(|| self.change(row.as_ref(), by)).flatten()
    }

    fn activate(&mut self, row: &Row) -> Reaction {
        match row {
            Row::Volume(target) => {
                let run = self.eager.toggle_mute(target, Instant::now());
                Reaction { close: false, run }
            }
            Row::Output(id) => Reaction { close: false, run: Some(Command::SetOutput(id.clone())) },
            Row::Settings => {
                let action = Action::Spawn("ms-settings:sound".into());
                Reaction { close: true, run: Some(Command::Run(action)) }
            }
        }
    }

    fn step(&mut self, forward: bool) {
        let rows: Vec<&Row> = self.layout.lines.iter().map(|(row, _)| row).collect();
        let current = rows.iter().position(|row| Some(*row) == self.selected.as_ref());
        let next = match (current, forward) {
            (Some(row), true) => (row + 1) % rows.len(),
            (Some(row), false) => (row + rows.len() - 1) % rows.len(),
            (None, true) => 0,
            (None, false) => rows.len().saturating_sub(1),
        };
        self.selected = rows.get(next).map(|row| (*row).clone());
    }
}

impl View for MixerPanel {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn is_ready(&self) -> bool {
        self.is_known || self.opened.elapsed() > PATIENCE
    }

    fn refresh(&mut self, canvas: &Canvas, live: &Live) -> Result<()> {
        if let Some(mixer) = live.mixer {
            self.eager.update(mixer);
            self.is_known = true;
        }
        self.shown = self.eager.mixer(Instant::now());
        let missing = self.shown.apps.iter().map(|app| &app.program);
        let missing: Vec<String> = missing
            .filter(|program| !program.is_empty() && self.icon(program).is_none())
            .map(ToString::to_string)
            .collect();
        let is_new = self.drawn.as_ref().is_none_or(|drawn| drawn.mixer.apps != self.shown.apps);
        if is_new && !missing.is_empty() {
            let _ = self.messages.send(Message::Need(icon_side(self.spot.scale), missing));
        }

        let scale = self.spot.scale;
        self.layout = Layout::new(&self.shown, (f64::from(self.spot.work.h) / scale) as f32);
        let look = Some(Look {
            icons: self.shown.apps.iter().map(|app| Some(self.icon(&app.program)?.id())).collect(),
            mixer: self.shown.clone(),
            selected: self.selected.clone(),
            held: self.held.clone(),
        });
        if look != self.drawn {
            let distance = (DISTANCE * scale).round() as i32;
            self.rect = self.spot.work.popup(self.anchor, self.layout.size(scale), distance);
            let background = Default::default();
            let (layout, mixer, selected) = (&self.layout, &self.shown, self.selected.as_ref());
            let (held, config) = (self.held.as_ref(), &self.config);
            let catalog = &self.catalog;
            self.panel.paint(canvas, self.rect, scale, background, |canvas| {
                let icon = |program: &str| catalog.icon(program);
                draw(canvas, layout, mixer, icon, selected, held, config);
                Ok(())
            })?;
            self.drawn = look;
        }
        Ok(())
    }

    fn is_moving(&self) -> bool {
        self.eager.is_waiting(Instant::now())
    }

    fn handle(&mut self, input: Input) -> Reaction {
        let run = match input {
            Input::Hover(at) => {
                self.selected = self.at(at).map(|(row, _)| row.clone());
                None
            }
            Input::Leave if self.held.is_none() => {
                self.selected = None;
                None
            }
            Input::Press(at) => match self.at(at) {
                Some((Row::Volume(target), Part::Slider)) => {
                    let target = target.clone();
                    self.held = Some(target.clone());
                    self.follow(&target, at)
                }
                _ => None,
            },
            Input::Drag(at) => self.held.clone().and_then(|target| self.follow(&target, at)),
            Input::Click(at) => match (self.held.take(), self.at(at)) {
                (None, Some((row, part))) if part != Part::Slider => {
                    let row = row.clone();
                    return match (&row, part) {
                        (Row::Volume(_), Part::Rest) => Reaction::default(),
                        _ => self.activate(&row),
                    };
                }
                _ => None,
            },
            Input::MiddleClick(at) | Input::RightClick(at) => match self.at(at) {
                Some((Row::Volume(target), _)) => {
                    let target = target.clone();
                    self.eager.toggle_mute(&target, Instant::now())
                }
                _ => None,
            },
            Input::Wheel(delta, at) => self.turn(delta, at),
            Input::Key(vk, _) => match key(vk) {
                VK_ESCAPE => return Reaction::CLOSE,
                VK_DOWN => {
                    self.step(true);
                    None
                }
                VK_UP => {
                    self.step(false);
                    None
                }
                VK_HOME | VK_END => {
                    self.selected = None;
                    self.step(key(vk) == VK_HOME);
                    None
                }
                VK_LEFT => self.change(self.selected.clone().as_ref(), -STEP),
                VK_RIGHT => self.change(self.selected.clone().as_ref(), STEP),
                VK_M => match &self.selected {
                    Some(Row::Volume(target)) => {
                        self.eager.toggle_mute(&target.clone(), Instant::now())
                    }
                    _ => self.eager.toggle_mute(&Target::Master, Instant::now()),
                },
                VK_RETURN | VK_SPACE => {
                    return match self.selected.clone() {
                        Some(row) => self.activate(&row),
                        None => Reaction::default(),
                    }
                }
                _ => None,
            },
            _ => None,
        };
        Reaction { close: false, run }
    }

    fn is_clickable(&self, at: Point) -> bool {
        self.held.is_some()
            || self
                .at(at)
                .is_some_and(|(row, part)| !matches!((row, part), (Row::Volume(_), Part::Rest)))
    }

    fn describe(&self) -> Value {
        let scale = self.spot.scale as f32;
        let on_screen = |area: Area| {
            let r = area.to_pixels(scale);
            Rect { x: self.rect.x + r.x, y: self.rect.y + r.y, ..r }
        };
        let line = |(row, area): &(Row, Area)| {
            let mut value = json!({
                "rect": on_screen(*area),
                "selected": self.selected.as_ref() == Some(row),
            });
            match row {
                Row::Volume(target) => {
                    let volume = self.shown.volume(target);
                    value["name"] = name(&self.shown, target).into();
                    value["percent"] = volume.map(|volume| volume.percent).into();
                    value["muted"] = volume.map(|volume| volume.muted).into();
                    value["slider"] = json!(on_screen(slider(*area)));
                    value["program"] = match target {
                        Target::Master => Value::Null,
                        Target::App(program) => program.to_string().into(),
                    };
                }
                Row::Output(id) => {
                    let output = self.shown.outputs.iter().find(|output| output.id == *id);
                    value["output"] = output.map(|output| output.name.clone()).into();
                    value["used"] = output.is_some_and(|output| output.used).into();
                }
                Row::Settings => value["settings"] = true.into(),
            }
            value
        };
        let rows: Vec<Value> = self.layout.lines.iter().map(line).collect();
        json!({ "panel": "mixer", "rect": self.rect, "rows": rows })
    }
}

fn name(mixer: &Mixer, target: &Target) -> String {
    match target {
        Target::Master => mixer.output().map(|output| output.name.clone()).unwrap_or_default(),
        Target::App(program) => {
            let app = mixer.apps.iter().find(|app| app.program == *program);
            app.map(|app| app.name.clone()).unwrap_or_default()
        }
    }
}

/// What an output looks like, from its name: nothing else is certain.
fn output_glyph(name: &str) -> &'static str {
    const WORN: [&str; 7] =
        ["casque", "écouteurs", "headphone", "headset", "earphone", "airpods", "buds"];
    let name = name.to_lowercase();
    if WORN.iter().any(|word| name.contains(word)) {
        HEADPHONES
    } else {
        SPEAKERS
    }
}

/// Draws the whole panel, in logical pixels.
pub fn draw(
    canvas: &Canvas,
    layout: &Layout,
    mixer: &Mixer,
    icon: impl Fn(&str) -> Option<Arc<Image>>,
    selected: Option<&Row>,
    held: Option<&Target>,
    config: &Config,
) {
    let theme = &config.theme;
    let (family, size) = (config.bar.font.as_str(), config.bar.font_size);
    let font = |size, weight| Font { family, size, weight };
    let whole = Area::new(0.0, 0.0, WIDTH, layout.height);
    canvas.fill(whole, RADIUS, theme.surface.alpha(0xfc));
    canvas.outline(whole, RADIUS, 1.0, theme.overlay);
    for y in &layout.separators {
        let line = Area::new(PADDING + 6.0, y - 0.5, WIDTH - 2.0 * (PADDING + 6.0), 1.0);
        canvas.fill(line, 0.0, theme.overlay);
    }
    if mixer.master.is_none() {
        let line = Area::new(PADDING, PADDING, WIDTH - 2.0 * PADDING, LINE);
        if let Some(text) = canvas.text("Aucune sortie audio", font(size, Weight::Normal)) {
            canvas.write(&text, line, Align::Center, theme.muted);
        }
    }

    for (row, area) in &layout.lines {
        let area = *area;
        let is_selected = selected == Some(row);
        let Row::Volume(target) = row else {
            let (glyph, label, is_used) = match row {
                Row::Output(id) => {
                    let output = mixer.outputs.iter().find(|output| output.id == *id);
                    let name = output.map_or("", |output| output.name.as_str());
                    (output_glyph(name), name, output.is_some_and(|output| output.used))
                }
                _ => (SETTINGS, "Paramètres du son", false),
            };
            let mut color = if is_used { theme.accent } else { theme.text };
            if is_selected {
                canvas.fill(area, RADIUS - 4.0, theme.accent);
                color = readable(theme.accent, theme.surface, theme.text);
            }
            if let Some(icon) = canvas.icon(glyph, size * 1.15) {
                canvas.write(&icon, Area { w: ICON_WIDTH, ..area }, Align::Center, color);
            }
            let end = if is_used { 34.0 } else { 12.0 };
            let inner = Area { x: area.x + ICON_WIDTH, w: area.w - ICON_WIDTH - end, ..area };
            if let Some(text) = canvas.text(label, font(size, Weight::Normal)) {
                canvas.write(&text, inner, Align::Left, color);
            }
            if let Some(check) = canvas.icon(CHECK, size).filter(|_| is_used) {
                let right = Area { x: area.right() - 34.0, w: 34.0, ..area };
                canvas.write(&check, right, Align::Center, color);
            }
            continue;
        };

        let Some(volume) = mixer.volume(target) else { continue };
        if is_selected {
            canvas.fill(area, RADIUS - 4.0, theme.overlay.alpha(0x55));
        }
        let faded = if volume.muted { 0.4 } else { 1.0 };
        let left = Area { w: ICON_WIDTH, ..area };
        let square = Area::new(
            left.x + (ICON_WIDTH - ICON) / 2.0,
            left.y + (left.h - ICON) / 2.0,
            ICON,
            ICON,
        );
        let color = if volume.muted { theme.muted } else { theme.text };
        let level = volume.percent.min(100).div_ceil(34);
        let picture = match target {
            Target::Master => {
                Err(glyph(&if volume.muted { Icon::Mute } else { Icon::Volume(level) }))
            }
            Target::App(program) if program.is_empty() => Err(SPEAKERS),
            Target::App(program) => icon(program).ok_or(glyph(&Icon::Program(program.clone()))),
        };
        match picture {
            Ok(image) => canvas.faded_image(&image, square, 0.0, faded),
            Err(glyph) => {
                if let Some(glyph) = canvas.icon(glyph, 19.0) {
                    canvas.write(&glyph, left, Align::Center, color);
                }
            }
        }

        let track = slider(area);
        let title = Area::new(track.x, area.y + area.h * 0.1, track.w, track.y - area.y);
        let weight = if *target == Target::Master { Weight::Bold } else { Weight::Normal };
        if let Some(text) = canvas.text(&name(mixer, target), font(size * 0.96, weight)) {
            canvas.write(&text, title, Align::Left, color);
        }
        let middle = track.y + track.h * 0.46;
        let thickness = 6.0;
        let line = Area::new(track.x, middle - thickness / 2.0, track.w, thickness);
        canvas.fill(line, thickness / 2.0, theme.overlay);
        let done = line.w * f32::from(volume.percent.min(100)) / 100.0;
        let tint = if volume.muted { theme.muted } else { theme.accent };
        canvas.fill(Area { w: done.max(thickness), ..line }, thickness / 2.0, tint);
        let radius = if held == Some(target) {
            8.0
        } else if is_selected {
            7.0
        } else {
            0.0
        };
        let x = (line.x + done).clamp(line.x + thickness / 2.0, line.right());
        canvas.fill(
            Area::new(x - radius, middle - radius, 2.0 * radius, 2.0 * radius),
            radius,
            tint,
        );

        let x = area.right() - PERCENT_WIDTH;
        let right = Area::new(x, middle - 10.0, PERCENT_WIDTH, 20.0);
        let text = if volume.muted {
            canvas.icon(glyph(&Icon::Mute), size * 1.1)
        } else {
            canvas.text(&format!("{}%", volume.percent), font(size * 0.96, Weight::Normal))
        };
        if let Some(text) = text {
            canvas.write(&text, right, Align::Center, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use reka_core::bar::Volume;
    use reka_core::mixer::{App, Output};

    use super::*;

    fn mixer(apps: usize, outputs: usize) -> Mixer {
        let volume = Volume { percent: 50, muted: false };
        let app =
            |n: usize| App { program: format!("{n:02}.exe").into(), name: n.to_string(), volume };
        let output =
            |n: usize| Output { id: n.to_string().into(), name: n.to_string(), used: n == 0 };
        let outputs: Vec<Output> = (0..outputs).map(output).collect();
        let master = (!outputs.is_empty()).then_some(volume);
        Mixer::new(outputs, master, (0..apps).map(app).collect())
    }

    #[test]
    fn everything_fits() {
        for apps in 0..40 {
            for outputs in 0..5 {
                for room in [500.0, 700.0, 1400.0] {
                    let layout = Layout::new(&mixer(apps, outputs), room);
                    let what = format!("{apps} {outputs} {room} {layout:?}");
                    assert!(layout.height <= room, "{what}");
                    let mut y = PADDING;
                    for (_, area) in &layout.lines {
                        assert!(area.y >= y, "{what}");
                        y = area.bottom();
                    }
                    assert_eq!(y + PADDING, layout.height, "{what}");
                    assert_eq!(layout.lines.last().unwrap().0, Row::Settings);
                    // The outputs are never left out.
                    let chosen =
                        layout.lines.iter().filter(|(row, _)| matches!(row, Row::Output(_)));
                    assert_eq!(chosen.count(), if outputs > 1 { outputs } else { 0 }, "{what}");
                }
            }
        }
        let layout = Layout::new(&mixer(3, 1), 1000.0);
        assert_eq!((layout.lines.len(), layout.separators.len()), (5, 2));
        assert_eq!(layout.lines[1].1.h, HIGH);
    }

    #[test]
    fn outputs_look_like_what_they_are() {
        assert_eq!(output_glyph("Casque (WH-1000XM4)"), HEADPHONES);
        assert_eq!(output_glyph("Haut-parleurs (Realtek(R) Audio)"), SPEAKERS);
    }
}
