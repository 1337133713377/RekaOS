//! A question before something that cannot be undone.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::action::Power;
use reka_core::bar::Command;
use reka_core::icons::{draw as draw_art, Art};
use reka_core::image::Image;
use reka_core::symbols::Symbol;
use reka_core::{Action, Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
};

use super::canvas::{Align, Area, Canvas, Weight};
use super::kit::{self, Kit};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const WIDTH: f32 = 292.0;
const PADDING: f32 = 16.0;
const ICON: f32 = 62.0;
const LINE: f32 = 16.0;
const BUTTON: f32 = 30.0;
/// The session ends by itself after this, as on a Mac.
const PATIENCE: Duration = Duration::from_secs(60);

/// What to ask.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub icon: Art,
    pub title: &'static str,
    /// Lines of text. `{}` stands for the seconds that are left.
    pub text: Vec<&'static str>,
    pub answer: &'static str,
    pub command: Command,
    /// Whether it happens without an answer.
    pub is_urgent: bool,
}

const fn plate(symbol: Symbol) -> Art {
    Art::Plate { symbol, top: 0x8f939c, bottom: 0x51545b, ink: 0xffffff }
}

impl Question {
    pub fn power(what: Power) -> Self {
        let command = Command::Run(Action::Power(what));
        let ask = |symbol, title, text, answer| Self {
            icon: plate(symbol),
            title,
            text,
            answer,
            command,
            is_urgent: true,
        };
        match what {
            Power::ShutDown => ask(
                Symbol::Power,
                "Éteindre l’ordinateur maintenant ?",
                vec!["Sans réponse, l’ordinateur s’éteindra", "dans {} secondes."],
                "Éteindre",
            ),
            Power::Restart => ask(
                Symbol::Reload,
                "Redémarrer l’ordinateur maintenant ?",
                vec!["Sans réponse, l’ordinateur redémarrera", "dans {} secondes."],
                "Redémarrer",
            ),
            _ => ask(
                Symbol::Leave,
                "Quitter toutes les applications et fermer la session ?",
                vec!["Sans réponse, la session se fermera", "dans {} secondes."],
                "Fermer la session",
            ),
        }
    }

    pub fn trash() -> Self {
        Self {
            icon: Art::Trash { full: true },
            title: "Vider la corbeille ?",
            text: vec![
                "Ses éléments seront effacés pour de bon.",
                "Vous ne pourrez pas les récupérer.",
            ],
            answer: "Vider la corbeille",
            command: Command::EmptyTrash,
            is_urgent: false,
        }
    }
}

pub struct Dialog {
    panel: Panel,
    config: Arc<Config>,
    scale: f64,
    rect: Rect,
    question: Question,
    icon: Image,
    lines: Vec<String>,
    since: Instant,
    /// Whether the answer is yes, for the keyboard.
    is_yes: bool,
    hovered: Option<bool>,
    drawn: Option<(u64, bool, Option<bool>)>,
}

/// Where the answers are, in logical pixels.
fn button(yes: bool, height: f32) -> Area {
    let w = (WIDTH - 2.0 * PADDING - 8.0) / 2.0;
    let x = PADDING + if yes { w + 8.0 } else { 0.0 };
    Area::new(x, height - PADDING - BUTTON, w, BUTTON)
}

/// Cuts a title into lines that fit.
fn lines(canvas: &Canvas, config: &Config, text: &str) -> Vec<String> {
    let kit = Kit::new(canvas, config);
    let width = |text: &str| kit.measure(text, 13.5, Weight::Bold).map_or(0.0, |text| text.width);
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(line) if width(&format!("{line} {word}")) <= WIDTH - 2.0 * PADDING => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

fn height(question: &Question, lines: usize) -> f32 {
    let text = 18.0 * lines as f32 + 6.0 + LINE * question.text.len() as f32;
    PADDING + 6.0 + ICON + 12.0 + text + 16.0 + BUTTON + PADDING
}

impl Dialog {
    pub(super) fn open(
        canvas: &Canvas,
        spot: Spot,
        question: Question,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let lines = lines(canvas, config, question.title);
        let pixels = |v: f32| (f64::from(v) * spot.scale).round() as i32;
        let size = Size { w: pixels(WIDTH), h: pixels(height(&question, lines.len())) };
        let mut rect = spot.work.centered(size);
        // A little higher than the middle.
        rect.y -= (rect.y - spot.work.y) / 4;
        let mut dialog = Self {
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            scale: spot.scale,
            rect,
            icon: draw_art(question.icon, pixels(ICON)),
            question,
            lines,
            since: Instant::now(),
            is_yes: true,
            hovered: None,
            drawn: None,
        };
        dialog.draw(canvas)?;
        Ok(dialog)
    }

    fn left(&self) -> u64 {
        PATIENCE.saturating_sub(self.since.elapsed()).as_secs()
    }

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        let left = if self.question.is_urgent { self.left() } else { 0 };
        let look = (left, self.is_yes, self.hovered);
        if self.drawn == Some(look) {
            return Ok(());
        }
        let pane = kit::pane(&self.config.theme);
        self.panel.paint_glass(canvas, self.rect, self.scale, &pane, |canvas| {
            draw(canvas, &self.question, &self.icon, &self.lines, look, &self.config);
            Ok(())
        })?;
        self.drawn = Some(look);
        Ok(())
    }

    fn at(&self, p: Point) -> Option<bool> {
        let height = height(&self.question, self.lines.len());
        let is_in = |yes: &bool| button(*yes, height).to_pixels(self.scale as f32).contains(p);
        [true, false].into_iter().find(is_in)
    }

    fn answer(&self, yes: bool) -> Reaction {
        Reaction { close: true, run: yes.then(|| self.question.command.clone()) }
    }
}

/// Draws the whole panel, in logical pixels.
pub fn draw(
    canvas: &Canvas,
    question: &Question,
    icon: &Image,
    lines: &[String],
    (left, is_yes, hovered): (u64, bool, Option<bool>),
    config: &Config,
) {
    let kit = Kit::new(canvas, config);
    canvas.image(icon, Area::new((WIDTH - ICON) / 2.0, PADDING + 6.0, ICON, ICON), 0.0);
    let mut y = PADDING + 6.0 + ICON + 12.0;
    let mut write = |text: &str, font: (f32, Weight), h: f32, ink: f32| {
        let area = Area::new(PADDING - 6.0, y, WIDTH - 2.0 * PADDING + 12.0, h);
        kit.write(text, font, area, Align::Center, kit.ink(ink));
        y += h;
    };
    for line in lines {
        write(line, (13.5, Weight::Bold), 18.0, 1.0);
    }
    write("", (1.0, Weight::Normal), 6.0, 0.0);
    for line in &question.text {
        write(&line.replace("{}", &left.to_string()), (12.0, Weight::Normal), LINE, 0.8);
    }
    let height = height(question, lines.len());
    for (yes, label) in [(false, "Annuler"), (true, question.answer)] {
        let area = button(yes, height);
        kit.button(area, label, yes == is_yes, hovered == Some(yes));
    }
}

impl View for Dialog {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    /// Only an answer closes it.
    fn is_outside(&self, _: Point) -> bool {
        false
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        self.draw(canvas)
    }

    fn is_moving(&self) -> bool {
        self.question.is_urgent
    }

    fn timeout(&self) -> Option<Reaction> {
        let is_over = self.question.is_urgent && self.since.elapsed() >= PATIENCE;
        is_over.then(|| self.answer(true))
    }

    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Hover(at) => self.hovered = self.at(at),
            Input::Leave => self.hovered = None,
            Input::Click(at) => {
                if let Some(yes) = self.at(at) {
                    return self.answer(yes);
                }
            }
            Input::Key(vk, _) => match key(vk) {
                VK_ESCAPE => return self.answer(false),
                VK_RETURN | VK_SPACE => return self.answer(self.is_yes),
                VK_LEFT | VK_RIGHT | VK_TAB => self.is_yes = !self.is_yes,
                _ => {}
            },
            _ => {}
        }
        Reaction::default()
    }

    fn describe(&self) -> Value {
        let height = height(&self.question, self.lines.len());
        let place = |yes: bool| {
            let area = button(yes, height).to_pixels(self.scale as f32);
            json!({ "rect": area.offset(self.rect.x, self.rect.y), "selected": self.is_yes == yes })
        };
        json!({
            "panel": "dialog",
            "rect": self.rect,
            "title": self.question.title,
            "yes": place(true),
            "no": place(false),
        })
    }
}
