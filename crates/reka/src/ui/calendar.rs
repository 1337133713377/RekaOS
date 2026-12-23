//! A month at a glance, under the clock.

use std::sync::Arc;

use reka_core::calendar::{Date, Month};
use reka_core::theme::readable;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Value};
use windows::core::{Result, PCWSTR};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SMONTHNAME1, LOCALE_SSHORTESTDAYNAME1,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;

use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const PADDING: f32 = 14.0;
/// The name of the month and the arrows, then the names of the days.
const TITLE_HEIGHT: f32 = 36.0;
const NAMES_HEIGHT: f32 = 26.0;
/// Of the numbers of the weeks.
const WEEK_WIDTH: f32 = 30.0;
const DAY_WIDTH: f32 = 37.0;
const DAY_HEIGHT: f32 = 32.0;
const ARROW: f32 = 30.0;
const RADIUS: f32 = 12.0;
/// Between the panel and what opened it.
const DISTANCE: f64 = 6.0;

const WIDTH: f32 = 2.0 * PADDING + WEEK_WIDTH + 7.0 * DAY_WIDTH;
const HEIGHT: f32 = 2.0 * PADDING + TITLE_HEIGHT + NAMES_HEIGHT + 6.0 * DAY_HEIGHT;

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
            Area::new(x, PADDING, ARROW, ARROW)
        };
        match self {
            Self::Title => {
                let x = PADDING + WEEK_WIDTH;
                Area::new(x, PADDING, WIDTH - PADDING - 2.0 * (ARROW + 2.0) - x, ARROW)
            }
            Self::Previous => arrow(2.0),
            Self::Next => arrow(1.0),
        }
    }
}

/// What the system calls days and months, in the language of the user.
pub struct Names {
    months: [String; 12],
    /// From Monday, in two or three letters.
    days: [String; 7],
    /// The day that starts a week, from 0 for Monday.
    first: u8,
}

impl Names {
    pub fn load() -> Self {
        let first = name(LOCALE_IFIRSTDAYOFWEEK).parse().ok().filter(|day| *day < 7);
        Self {
            months: std::array::from_fn(|n| name(LOCALE_SMONTHNAME1 + n as u32)),
            days: std::array::from_fn(|n| name(LOCALE_SSHORTESTDAYNAME1 + n as u32)),
            first: first.unwrap_or(0),
        }
    }

    fn title(&self, month: Month) -> String {
        let name = &self.months[usize::from(month.month) - 1];
        let mut letters = name.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        format!("{} {}", first.chain(letters).collect::<String>(), month.year)
    }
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
        let distance = (DISTANCE * spot.scale).round() as i32;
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
            let background = Default::default();
            self.panel.paint(canvas, self.rect, self.scale, background, |canvas| {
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

    fn is_clickable(&self, at: Point) -> bool {
        self.part(at).is_some()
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
    let theme = &config.theme;
    let family = config.bar.font.as_str();
    let whole = Area::new(0.0, 0.0, WIDTH, HEIGHT);
    canvas.fill(whole, RADIUS, theme.surface.alpha(0xfc));
    canvas.outline(whole, RADIUS, 1.0, theme.overlay);
    let write = |text: &str, size: f32, weight: Weight, area: Area, align: Align, color| {
        if let Some(text) = canvas.text(text, Font { family, size, weight }) {
            canvas.write(&text, area, align, color);
        }
    };

    let title = Part::Title.area();
    let title = Area { x: title.x + 9.0, w: title.w - 9.0, ..title };
    write(&names.title(month), 15.0, Weight::Bold, title, Align::Left, theme.text);
    for (part, glyph) in [(Part::Previous, "\u{e76b}"), (Part::Next, "\u{e76c}")] {
        if hovered == Some(part) {
            canvas.fill(part.area(), 8.0, theme.overlay.alpha(0xa0));
        }
        if let Some(icon) = canvas.icon(glyph, 11.0) {
            canvas.write(&icon, part.area(), Align::Center, theme.text);
        }
    }

    let top = PADDING + TITLE_HEIGHT;
    let left = PADDING + WEEK_WIDTH;
    for column in 0..7u8 {
        let x = left + f32::from(column) * DAY_WIDTH;
        let area = Area::new(x, top, DAY_WIDTH, NAMES_HEIGHT);
        let name = &names.days[usize::from((names.first + column) % 7)];
        write(name, 11.5, Weight::Bold, area, Align::Center, theme.muted);
    }
    for (row, week) in month.weeks(names.first).iter().enumerate() {
        let y = top + NAMES_HEIGHT + row as f32 * DAY_HEIGHT;
        // The one of its Thursday, whatever the first day is.
        let number = week.iter().find(|day| day.weekday() == 3).map_or(0, |day| day.week());
        let area = Area::new(PADDING, y, WEEK_WIDTH, DAY_HEIGHT);
        let faint = theme.muted.alpha(0x90);
        if let Some(text) =
            canvas.text(&number.to_string(), Font { family, size: 10.5, weight: Weight::Normal })
        {
            canvas.write(&text, area, Align::Center, faint);
        }
        for (column, day) in week.iter().enumerate() {
            let x = left + column as f32 * DAY_WIDTH;
            let area = Area::new(x, y, DAY_WIDTH, DAY_HEIGHT);
            let (mut color, mut weight) = (theme.text, Weight::Normal);
            if day.month() != month {
                color = theme.overlay;
            }
            if *day == today {
                let side = DAY_HEIGHT - 3.0;
                let middle = Area::new(x + (DAY_WIDTH - side) / 2.0, y + 1.5, side, side);
                canvas.fill(middle, side / 2.0, theme.accent);
                color = readable(theme.accent, theme.surface, theme.text);
                weight = Weight::Bold;
            }
            write(&day.day.to_string(), 13.0, weight, area, Align::Center, color);
        }
    }
}
