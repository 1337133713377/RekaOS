//! A month at a glance, under the clock.

use std::sync::Arc;

use reka_core::calendar::{Date, Month};
use reka_core::config::Color;
use reka_core::symbols::Symbol;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::{Result, PCWSTR};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SDAYNAME1, LOCALE_SMONTHNAME1,
    LOCALE_SSHORTESTDAYNAME1,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;

use super::canvas::{Align, Area, Canvas, Weight};
use super::kit::{self, Kit};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const PADDING: f32 = 16.0;
/// Today in full, at the top.
const TODAY_HEIGHT: f32 = 62.0;
/// The name of the month and the arrows, then the names of the days.
const TITLE_HEIGHT: f32 = 30.0;
const NAMES_HEIGHT: f32 = 24.0;
const DAY_WIDTH: f32 = 39.0;
const DAY_HEIGHT: f32 = 32.0;
const ARROW: f32 = 26.0;
/// Of today.
const RED: Color = Color { r: 0xff, g: 0x3b, b: 0x30 };

const WIDTH: f32 = 2.0 * PADDING + 7.0 * DAY_WIDTH;
const HEIGHT: f32 = 2.0 * PADDING + TODAY_HEIGHT + TITLE_HEIGHT + NAMES_HEIGHT + 6.0 * DAY_HEIGHT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Goes back to the current month.
    Title,
    Previous,
    Next,
}

impl Part {
    const ALL: [Self; 3] = [Self::Title, Self::Previous, Self::Next];

    /// Where it is, in logical pixels.
    fn area(self) -> Area {
        let arrow = |from_right: f32| {
            let x = WIDTH - PADDING - from_right * (ARROW + 2.0) + 2.0;
            Area::new(x, PADDING + TODAY_HEIGHT, ARROW, ARROW)
        };
        match self {
            Self::Title => {
                let w = WIDTH - 2.0 * PADDING - 2.0 * (ARROW + 2.0);
                Area::new(PADDING, PADDING + TODAY_HEIGHT, w, ARROW)
            }
            Self::Previous => arrow(2.0),
            Self::Next => arrow(1.0),
        }
    }
}

/// What the system calls days and months, in the language of the user.
pub struct Names {
    months: [String; 12],
    /// From Monday, in two or three letters, then in full.
    days: [String; 7],
    long_days: [String; 7],
    /// The day that starts a week, from 0 for Monday.
    first: u8,
}

impl Names {
    pub fn load() -> Self {
        let first = name(LOCALE_IFIRSTDAYOFWEEK).parse().ok().filter(|day| *day < 7);
        Self {
            months: std::array::from_fn(|n| name(LOCALE_SMONTHNAME1 + n as u32)),
            days: std::array::from_fn(|n| name(LOCALE_SSHORTESTDAYNAME1 + n as u32)),
            long_days: std::array::from_fn(|n| name(LOCALE_SDAYNAME1 + n as u32)),
            first: first.unwrap_or(0),
        }
    }

    fn title(&self, month: Month) -> String {
        format!("{} {}", capitalized(&self.months[usize::from(month.month) - 1]), month.year)
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

fn name(kind: u32) -> String {
    let mut buffer = [0u16; 80];
    // SAFETY: the size of the buffer is passed along. A null locale is the one of the user.
    let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut buffer)) };
    // Counts the final null character, and is zero on error.
    String::from_utf16_lossy(&buffer[..usize::try_from(length - 1).unwrap_or(0)])
}

fn today() -> Date {
    // SAFETY: no preconditions.
    let now = unsafe { GetLocalTime() };
    Date { year: now.wYear.into(), month: now.wMonth as u8, day: now.wDay as u8 }
}

pub struct Calendar {
    panel: Panel,
    config: Arc<Config>,
    scale: f64,
    rect: Rect,
    names: Names,
    month: Month,
    hovered: Option<Part>,
    /// Turns of the wheel, not yet acted upon.
    wheel: i32,
    drawn: Option<(Month, Date, Option<Part>)>,
}

impl Calendar {
    /// `anchor` is what was clicked.
    pub(super) fn open(
        canvas: &Canvas,
        spot: Spot,
        anchor: Rect,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let distance = (kit::DISTANCE * spot.scale).round() as i32;
        let mut calendar = Self {
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            scale: spot.scale,
            rect: spot.work.popup(anchor, size(spot.scale), distance),
            names: Names::load(),
            month: today().month(),
            hovered: None,
            wheel: 0,
            drawn: None,
        };
        calendar.draw(canvas)?;
        Ok(calendar)
    }

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        let look = (self.month, today(), self.hovered);
        if self.drawn != Some(look) {
            let pane = kit::pane(&self.config.theme);
            self.panel.paint_glass(canvas, self.rect, self.scale, &pane, |canvas| {
                draw(canvas, &self.names, look.0, look.1, look.2, &self.config);
                Ok(())
            })?;
            self.drawn = Some(look);
        }
        Ok(())
    }

    fn part(&self, at: Point) -> Option<Part> {
        let contains = |part: &Part| part.area().to_pixels(self.scale as f32).contains(at);
        Part::ALL.into_iter().find(contains)
    }

    fn turn(&mut self, delta: i32) {
        // Touchpads send many small steps.
        self.wheel += delta;
        let steps = self.wheel / WHEEL_DELTA as i32;
        self.wheel %= WHEEL_DELTA as i32;
        self.month = self.month.plus(-steps);
    }
}

pub fn size(scale: f64) -> Size {
    let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
    Size { w: pixels(WIDTH), h: pixels(HEIGHT) }
}

impl View for Calendar {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn refresh(&mut self, canvas: &Canvas, _: &Live) -> Result<()> {
        self.draw(canvas)
    }

    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            Input::Hover(at) => self.hovered = self.part(at),
            Input::Leave => self.hovered = None,
            Input::Click(at) => match self.part(at) {
                Some(Part::Title) => self.month = today().month(),
                Some(Part::Previous) => self.month = self.month.plus(-1),
                Some(Part::Next) => self.month = self.month.plus(1),
                None => {}
            },
            Input::Wheel(delta, _) => self.turn(delta),
            Input::Key(vk, _) => match key(vk) {
                VK_ESCAPE => return Reaction::CLOSE,
                VK_LEFT | VK_PRIOR => self.month = self.month.plus(-1),
                VK_RIGHT | VK_NEXT => self.month = self.month.plus(1),
                VK_UP => self.month = self.month.plus(-12),
                VK_DOWN => self.month = self.month.plus(12),
                VK_HOME => self.month = today().month(),
                _ => {}
            },
            _ => {}
        }
        Reaction::default()
    }

    fn describe(&self) -> Value {
        let place = |part: Part| {
            let area = part.area().to_pixels(self.scale as f32);
            json!({ "rect": Rect { x: self.rect.x + area.x, y: self.rect.y + area.y, ..area } })
        };
        json!({
            "panel": "calendar",
            "rect": self.rect,
            "title": self.names.title(self.month),
            "month": [self.month.year, i32::from(self.month.month)],
            "parts": {
                "title": place(Part::Title),
                "previous": place(Part::Previous),
                "next": place(Part::Next),
            },
        })
    }
}

/// Draws the whole panel, in logical pixels.
pub fn draw(
    canvas: &Canvas,
    names: &Names,
    month: Month,
    today: Date,
    hovered: Option<Part>,
    config: &Config,
) {
    let kit = Kit::new(canvas, config);
    let row = |y: f32, h: f32| Area::new(PADDING, y, WIDTH - 2.0 * PADDING, h);
    // Today, as in a diary.
    let day = names.long_days[usize::from(today.weekday() % 7)].to_uppercase();
    kit.write(&day, (11.0, Weight::Bold), row(PADDING - 2.0, 14.0), Align::Left, RED);
    let number = row(PADDING + 11.0, 38.0);
    kit.write(&today.day.to_string(), (34.0, Weight::Normal), number, Align::Left, kit.ink(1.0));
    kit.separator(PADDING, PADDING + TODAY_HEIGHT - 7.0, WIDTH - 2.0 * PADDING);

    let title = Part::Title.area();
    let title = Area { x: title.x + 1.0, ..title };
    kit.write(&names.title(month), (13.5, Weight::Bold), title, Align::Left, kit.ink(1.0));
    for (part, symbol) in [(Part::Previous, Symbol::Left), (Part::Next, Symbol::Right)] {
        let area = part.area();
        if hovered == Some(part) {
            kit.hover(area, area.h / 2.0);
        }
        canvas.symbol(symbol, area.square(11.0), kit.ink(0.8));
    }

    let top = PADDING + TODAY_HEIGHT + TITLE_HEIGHT;
    for column in 0..7u8 {
        let x = PADDING + f32::from(column) * DAY_WIDTH;
        let area = Area::new(x, top, DAY_WIDTH, NAMES_HEIGHT);
        let name = capitalized(&names.days[usize::from((names.first + column) % 7)]);
        kit.write(&name, (10.5, Weight::Bold), area, Align::Center, kit.ink(0.45));
    }
    for (row, week) in month.weeks(names.first).iter().enumerate() {
        let y = top + NAMES_HEIGHT + row as f32 * DAY_HEIGHT;
        for (column, day) in week.iter().enumerate() {
            let area = Area::new(PADDING + column as f32 * DAY_WIDTH, y, DAY_WIDTH, DAY_HEIGHT);
            let is_weekend = day.weekday() >= 5;
            let (mut color, mut weight) =
                (kit.ink(if is_weekend { 0.6 } else { 1.0 }), Weight::Medium);
            if day.month() != month {
                color = kit.ink(0.25);
            }
            if *day == today {
                let disc = area.square(27.0);
                canvas.pebble(disc, disc.w / 2.0, RED);
                (color, weight) = (kit::WHITE.alpha(255), Weight::Bold);
            }
            kit.write(&day.day.to_string(), (13.0, weight), area, Align::Center, color);
        }
    }
}
