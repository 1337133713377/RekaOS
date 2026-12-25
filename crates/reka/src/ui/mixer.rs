//! How loud each application is, and where sound goes.

use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::action::Action;
use reka_core::bar::{Command, Volume};
use reka_core::image::Image;
use reka_core::mixer::{Eager, Mixer, Row, Target};
use reka_core::symbols::Symbol;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_M, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};

use super::canvas::{Align, Area, Canvas, Weight};
use super::catalog::{Catalog, Message};
use super::kit::{self, Kit};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const WIDTH: f32 = 316.0;
const PADDING: f32 = 12.0;
/// Of the title, and of the names of the parts.
const TITLE: f32 = 26.0;
const HEADING: f32 = 24.0;
/// Of the line of the whole computer.
const MASTER: f32 = 34.0;
/// Of the lines of the applications, when there is enough room for all of them, and at least.
const HIGH: f32 = 46.0;
const LOW: f32 = 34.0;
/// Of the other lines.
const LINE: f32 = 34.0;
const SEPARATOR: f32 = 13.0;
/// Room for the icon, which mutes.
const ICON_WIDTH: f32 = 42.0;
const ICON: f32 = 30.0;
/// Of the lines that show a volume.
const THICK: f32 = 22.0;
const THIN: f32 = 16.0;

/// How long to stay invisible without knowing what to show.
const PATIENCE: Duration = Duration::from_millis(300);
/// Percentage points, for a key and for a notch of the wheel.
const STEP: i8 = 5;
const WHEEL_STEP: i32 = 2;
const NOTCH: i32 = 120;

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
    /// Names of the parts.
    headings: Vec<(&'static str, Area)>,
    separators: Vec<f32>,
    height: f32,
}

impl Layout {
    /// `room` is the height of the screen. If it is not enough, the last applications are left
    /// out: that takes twenty of them.
    pub fn new(mixer: &Mixer, room: f32) -> Self {
        const NAMES: [&str; 4] = ["", "Applications", "Sortie", ""];
        let mut rows = mixer.rows();
        let kind = |row: &Row| match row {
            Row::Volume(Target::Master) => 0,
            Row::Volume(Target::App(_)) => 1,
            Row::Output(_) => 2,
            Row::Settings => 3,
        };
        let count = |wanted: usize| rows.iter().filter(|row| kind(row) == wanted).count();
        let (apps, others) = (count(1), count(2) + count(3));
        let rest =
            2.0 * PADDING + TITLE + MASTER + 2.0 * HEADING + 3.0 * SEPARATOR + others as f32 * LINE;
        let left = (room - rest).max(LOW);
        let high = (left / apps.max(1) as f32).floor().clamp(LOW, HIGH);
        let most = (left / high) as usize;
        let mut place = 0;
        rows.retain(|row| {
            place += usize::from(kind(row) == 1);
            kind(row) != 1 || place <= most
        });

        let mut layout = Self::default();
        let width = WIDTH - 2.0 * PADDING;
        let mut y = PADDING + TITLE;
        if mixer.master.is_none() {
            y += MASTER;
        }
        let mut last = 0;
        for row in rows {
            let kind = kind(&row);
            if kind != last {
                layout.separators.push(y + SEPARATOR / 2.0);
                y += SEPARATOR;
                last = kind;
                if !NAMES[kind].is_empty() {
                    layout.headings.push((NAMES[kind], Area::new(PADDING, y, width, HEADING)));
                    y += HEADING;
                }
            }
            let h = [MASTER, high, LINE, LINE][kind];
            layout.lines.push((row, Area::new(PADDING, y, width, h)));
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

/// Where the volume of a line can be changed.
fn slider(row: &Row, line: Area) -> Area {
    if *row == Row::Volume(Target::Master) {
        return Area::new(line.x, line.y + (line.h - THICK) / 2.0, line.w, THICK);
    }
    let y = line.bottom() - THIN - (line.h - LOW) * 0.35;
    Area::new(line.x + ICON_WIDTH, y, line.w - ICON_WIDTH, THIN)
}

/// From 0 to 100: the knob is under the mouse, and does not go past the ends.
fn track(slider: Area) -> Area {
    Area { x: slider.x + slider.h / 2.0, w: slider.w - slider.h, ..slider }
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
        // Its symbol is inside the slider.
        let icon = if *row == Row::Volume(Target::Master) { THICK } else { ICON_WIDTH };
        let part = match row {
            Row::Volume(_) if is_in(Area { w: icon, ..*area }) => Part::Icon,
            Row::Volume(_) if is_in(slider(row, *area).inset(-5.0)) => Part::Slider,
            _ => Part::Rest,
        };
        Some((row, part))
    }

    /// The volume that a point stands for.
    fn follow(&mut self, target: &Target, p: Point) -> Option<Command> {
        let row = Row::Volume(target.clone());
        let (_, area) = self.layout.lines.iter().find(|(known, _)| *known == row)?;
        let track = track(slider(&row, *area)).to_pixels(self.spot.scale as f32);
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
            let _ =
                self.messages.send(Message::Need(super::catalog::side(self.spot.scale), missing));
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
            let distance = (kit::DISTANCE * scale).round() as i32;
            self.rect = self.spot.work.popup(self.anchor, self.layout.size(scale), distance);
            let pane = kit::pane(&self.config.theme);
            if self.drawn.is_none() {
                // It grows as soon as the applications are known.
                let size = Size { h: self.spot.work.h, ..self.layout.size(scale) };
                let most = self.spot.work.popup(self.anchor, size, distance);
                self.panel.expect(most, &pane, scale);
            }
            let (layout, mixer, selected) = (&self.layout, &self.shown, self.selected.as_ref());
            let (held, config) = (self.held.as_ref(), &self.config);
            let catalog = &self.catalog;
            self.panel.paint_glass(canvas, self.rect, scale, &pane, |canvas| {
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
                    value["slider"] = json!(on_screen(track(slider(row, *area))));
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
fn output_symbol(name: &str) -> Symbol {
    const WORN: [&str; 7] =
        ["casque", "écouteurs", "headphone", "headset", "earphone", "airpods", "buds"];
    const SCREENS: [&str; 5] = ["hdmi", "displayport", "écran", "monitor", "nvidia"];
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&WORN) {
        Symbol::Headphones
    } else if has(&SCREENS) {
        Symbol::Display
    } else {
        Symbol::Speaker
    }
}

/// How loud it is.
pub fn volume_symbol(volume: Volume) -> Symbol {
    match (volume.muted, volume.percent) {
        (true, _) => Symbol::SpeakerMute,
        (_, 0) => Symbol::SpeakerOff,
        (_, 1..=33) => Symbol::SpeakerLow,
        _ => Symbol::SpeakerHigh,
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
    let kit = Kit::new(canvas, config);
    let title = Area::new(PADDING + 4.0, PADDING - 2.0, WIDTH - 2.0 * PADDING, TITLE - 4.0);
    kit.title("Son", title);
    for (name, area) in &layout.headings {
        kit.heading(name, Area { x: area.x + 4.0, h: area.h - 4.0, ..*area });
    }
    for y in &layout.separators {
        kit.separator(PADDING + 4.0, *y, WIDTH - 2.0 * PADDING - 8.0);
    }
    if mixer.master.is_none() {
        let line = Area::new(PADDING, PADDING + TITLE, WIDTH - 2.0 * PADDING, MASTER);
        let text = "Aucune sortie audio";
        kit.write(text, (13.0, Weight::Normal), line, Align::Center, kit.ink(0.55));
    }

    for (row, area) in &layout.lines {
        let area = *area;
        let is_selected = selected == Some(row);
        let around = Area { x: area.x - 4.0, w: area.w + 8.0, ..area };
        let middle = |side: f32| Area::new(area.x + 2.0, area.y, side, area.h).square(side);
        let Row::Volume(target) = row else {
            if is_selected {
                kit.hover(around, 9.0);
            }
            let inner = Area { x: area.x + 36.0, w: area.w - 40.0, ..area };
            if let Row::Output(id) = row {
                let output = mixer.outputs.iter().find(|output| output.id == *id);
                let name = output.map_or("", |output| output.name.as_str());
                kit.disc(
                    middle(26.0),
                    output_symbol(name),
                    output.is_some_and(|output| output.used),
                );
                kit.write(name, (13.0, Weight::Normal), inner, Align::Left, kit.ink(1.0));
            } else {
                let text = Area { x: area.x + 4.0, ..area };
                let label = "Réglages Son…";
                kit.write(label, (13.0, Weight::Normal), text, Align::Left, kit.ink(1.0));
            }
            continue;
        };

        let Some(volume) = mixer.volume(target) else { continue };
        let part = f32::from(volume.percent.min(100)) / 100.0;
        let track = slider(row, area);
        let is_held = held == Some(target);
        let Target::App(program) = target else {
            kit.slider(track, part, Some(volume_symbol(volume)), !volume.muted);
            continue;
        };
        if is_selected {
            kit.hover(around, 11.0);
        }
        let faded = if volume.muted { 0.4 } else { 1.0 };
        match icon(program) {
            Some(image) => canvas.faded_image(&image, middle(ICON), 0.0, faded),
            None => kit.disc(middle(26.0), Symbol::Bell, false),
        }
        if volume.muted {
            let corner = middle(ICON);
            let badge = Area::new(corner.right() - 12.0, corner.bottom() - 13.0, 14.0, 14.0);
            canvas.symbol(Symbol::SpeakerMute, badge, kit.ink(1.0));
        }
        let title = Area::new(track.x + 2.0, area.y, track.w - 4.0, track.y - area.y);
        let percent = kit.measure(&format!("{}\u{a0}%", volume.percent), 11.0, Weight::Normal);
        let right = percent.as_ref().map_or(0.0, |text| text.width + 8.0);
        let ink = kit.ink(if volume.muted { 0.5 } else { 1.0 });
        let label = Area { w: title.w - right, ..title };
        kit.write(&name(mixer, target), (11.5, Weight::Medium), label, Align::Left, ink);
        if let Some(percent) = percent.filter(|_| is_selected || is_held) {
            canvas.write(&percent, title, Align::Right, kit.ink(0.55));
        }
        kit.slider(track, part, None, !volume.muted);
    }
}

#[cfg(test)]
mod tests {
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
                    for (row, area) in &layout.lines {
                        assert!(area.y >= y, "{what}");
                        y = area.bottom();
                        let slider = slider(row, *area);
                        assert!(slider.y >= area.y && slider.bottom() <= y, "{what}");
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
        assert_eq!((layout.lines[1].1.h, layout.headings.len()), (HIGH, 1));
    }

    #[test]
    fn outputs_look_like_what_they_are() {
        assert_eq!(output_symbol("Casque (WH-1000XM4)"), Symbol::Headphones);
        assert_eq!(output_symbol("Haut-parleurs (Realtek(R) Audio)"), Symbol::Speaker);
        assert_eq!(output_symbol("DELL (NVIDIA High Definition Audio)"), Symbol::Display);
    }
}
