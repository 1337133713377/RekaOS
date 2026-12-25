//! What is playing, in large: picture, position in the song, and buttons.

use std::sync::Arc;

use reka_core::bar::{duration, one_line, Command, Song, TICKS_PER_SECOND};
use reka_core::image::Image;
use reka_core::playhead::Playhead;
use reka_core::symbols::Symbol;
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Map, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE,
};

use super::canvas::{Align, Area, Canvas, Weight};
use super::kit::{self, Kit};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const WIDTH: f32 = 332.0;
const HEIGHT: f32 = 182.0;
const PADDING: f32 = 16.0;
const COVER: f32 = 66.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Previous,
    Toggle,
    Next,
    Progress,
}

impl Part {
    const ALL: [Self; 4] = [Self::Previous, Self::Toggle, Self::Next, Self::Progress];

    /// Where it is, in logical pixels. What can be clicked is larger than what is drawn.
    fn area(self) -> Area {
        const MIDDLE: f32 = WIDTH / 2.0;
        const TOP: f32 = HEIGHT - 52.0;
        match self {
            Self::Previous => Area::new(MIDDLE - 80.0, TOP, 44.0, 40.0),
            Self::Toggle => Area::new(MIDDLE - 22.0, TOP, 44.0, 40.0),
            Self::Next => Area::new(MIDDLE + 36.0, TOP, 44.0, 40.0),
            Self::Progress => {
                Area::new(PADDING, PADDING + COVER + 8.0, WIDTH - 2.0 * PADDING, 18.0)
            }
        }
    }
}

pub struct Player {
    panel: Panel,
    config: Arc<Config>,
    scale: f64,
    rect: Rect,
    song: Option<Song>,
    cover: Option<Arc<Image>>,
    now: i64,
    hovered: Option<Part>,
    head: Playhead,
    /// What the drawing shows: the song, the elapsed time, and what is under the mouse.
    drawn: Option<(Option<Song>, Option<i64>, Option<Part>)>,
}

impl Player {
    /// `anchor` is what was clicked.
    pub(super) fn open(
        canvas: &Canvas,
        spot: Spot,
        anchor: Rect,
        live: &Live,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let distance = (kit::DISTANCE * spot.scale).round() as i32;
        let mut player = Self {
            panel: Panel::new(Kind::Focusable)?,
            config: config.clone(),
            scale: spot.scale,
            rect: spot.work.popup(anchor, size(spot.scale), distance),
            song: None,
            cover: None,
            now: 0,
            hovered: None,
            head: Playhead::default(),
            drawn: None,
        };
        player.refresh(canvas, live)?;
        Ok(player)
    }

    fn part(&self, at: Point) -> Option<Part> {
        let song = self.song.as_ref()?;
        let is_there = |part: &Part| match part {
            Part::Previous => song.can_previous,
            Part::Toggle => true,
            Part::Next => song.can_next,
            Part::Progress => song.can_seek && song.position(self.now).is_some(),
        };
        let contains = |part: &Part| part.area().to_pixels(self.scale as f32).contains(at);
        Part::ALL.into_iter().filter(is_there).find(contains)
    }

    fn click(&self, at: Point) -> Option<Command> {
        match self.part(at)? {
            Part::Previous => Some(Command::PreviousSong),
            Part::Toggle => Some(Command::PlayPause),
            Part::Next => Some(Command::NextSong),
            // Already followed since the button is down.
            Part::Progress => None,
        }
    }

    /// The position in the song under the mouse.
    fn position_at(&self, at: Point) -> Option<i64> {
        let length = self.song.as_ref()?.timeline?.length;
        let area = track(self.scale as f32);
        let part = f64::from(at.x - area.x) / f64::from(area.w.max(1));
        Some((length as f64 * part.clamp(0.0, 1.0)) as i64)
    }
}

pub fn size(scale: f64) -> Size {
    let pixels = |v: f32| (f64::from(v) * scale).round() as i32;
    Size { w: pixels(WIDTH), h: pixels(HEIGHT) }
}

/// Where the line that shows the position is, in pixels.
fn track(scale: f32) -> Rect {
    Part::Progress.area().to_pixels(scale)
}

impl View for Player {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn refresh(&mut self, canvas: &Canvas, live: &Live) -> Result<()> {
        self.now = live.now;
        self.song = live.playing.map(|playing| playing.song.clone());
        self.head.adjust(self.song.as_mut(), self.now);
        self.cover = live.playing.and_then(|playing| playing.cover.clone());
        let elapsed = self.song.as_ref().and_then(|song| song.position(self.now));
        let seconds = elapsed.map(|ticks| ticks / TICKS_PER_SECOND);
        let hovered = if self.head.is_held() { Some(Part::Progress) } else { self.hovered };
        let look = Some((self.song.clone(), seconds, hovered));
        if look != self.drawn {
            let (song, cover) = (self.song.as_ref(), self.cover.as_deref());
            let pane = kit::pane(&self.config.theme);
            self.panel.paint_glass(canvas, self.rect, self.scale, &pane, |canvas| {
                draw(canvas, song, cover, self.now, hovered, &self.config);
                Ok(())
            })?;
            self.drawn = look;
        }
        Ok(())
    }

    fn is_moving(&self) -> bool {
        self.song.as_ref().is_some_and(|song| song.playing && song.timeline.is_some())
    }

    fn handle(&mut self, input: Input) -> Reaction {
        let run = match input {
            Input::Hover(at) => {
                self.hovered = self.part(at);
                None
            }
            Input::Leave => {
                self.hovered = None;
                None
            }
            Input::Press(at) => {
                let is_there = self.part(at) == Some(Part::Progress);
                self.head.hold(self.position_at(at).filter(|_| is_there));
                None
            }
            Input::Drag(at) if self.head.is_held() => {
                self.head.hold(self.position_at(at));
                None
            }
            Input::Click(at) => match self.head.release(self.now) {
                Some(to) => Some(Command::Seek(to)),
                None => self.click(at),
            },
            Input::Key(vk, _) => match key(vk) {
                VK_ESCAPE => return Reaction::CLOSE,
                VK_SPACE | VK_RETURN => Some(Command::PlayPause),
                VK_LEFT => Some(Command::PreviousSong),
                VK_RIGHT => Some(Command::NextSong),
                _ => None,
            },
            _ => None,
        };
        Reaction { close: false, run }
    }

    fn describe(&self) -> Value {
        let on_screen = |r: Rect| Rect { x: self.rect.x + r.x, y: self.rect.y + r.y, ..r };
        let place = |part: &Part| {
            let area = match part {
                Part::Progress => track(self.scale as f32),
                _ => part.area().to_pixels(self.scale as f32),
            };
            (format!("{part:?}").to_lowercase(), json!({ "rect": on_screen(area) }))
        };
        let song = self.song.as_ref().map(|song| {
            let length = song.timeline.map(|timeline| duration(timeline.length));
            json!({
                "title": song.title,
                "artist": song.artist,
                "album": song.album,
                "playing": song.playing,
                "cover": song.cover.is_some(),
                "position": song.position(self.now).map(duration),
                "length": length,
            })
        });
        json!({
            "panel": "player",
            "rect": self.rect,
            "song": song,
            "parts": Part::ALL.iter().map(place).collect::<Map<_, _>>(),
        })
    }
}

/// Draws the whole panel, in logical pixels.
pub fn draw(
    canvas: &Canvas,
    song: Option<&Song>,
    cover: Option<&Image>,
    now: i64,
    hovered: Option<Part>,
    config: &Config,
) {
    let kit = Kit::new(canvas, config);
    let Some(song) = song else {
        let whole = Area::new(0.0, 0.0, WIDTH, HEIGHT);
        let note = Area { y: -14.0, ..whole }.square(34.0);
        canvas.symbol(Symbol::Music, note.offset(0.0, -10.0), kit.ink(0.4));
        let text = Area { y: 24.0, ..whole };
        let words = "Aucune musique en cours";
        return kit.write(words, (13.0, Weight::Medium), text, Align::Center, kit.ink(0.55));
    };

    let picture = Area::new(PADDING, PADDING, COVER, COVER);
    canvas.soft_shadow(picture.offset(0.0, 2.0), 9.0, 5.0, 0.3);
    if let Some(cover) = cover {
        canvas.image(cover, picture, 9.0);
    } else {
        canvas.pebble(picture, 9.0, kit.ink(0.13));
        canvas.symbol(Symbol::Music, picture.square(30.0), kit.ink(0.5));
    }

    let x = picture.right() + 13.0;
    let line = |y: f32, h: f32| Area::new(x, PADDING + y, WIDTH - PADDING - x, h);
    let texts = [
        (&song.title, (14.5, Weight::Bold), line(4.0, 20.0), 1.0),
        (&song.artist, (13.0, Weight::Normal), line(24.0, 18.0), 0.75),
        (&song.album, (12.0, Weight::Normal), line(42.0, 18.0), 0.5),
    ];
    for (text, font, area, ink) in texts {
        kit.write(&one_line(text), font, area, Align::Left, kit.ink(ink));
    }

    let button = |part: Part, symbol: Symbol, side: f32, enabled: bool| {
        let area = part.area();
        if enabled && hovered == Some(part) {
            kit.hover(area.square(40.0), 20.0);
        }
        canvas.symbol(symbol, area.square(side), kit.ink(if enabled { 1.0 } else { 0.28 }));
    };
    button(Part::Previous, Symbol::Rewind, 25.0, song.can_previous);
    button(Part::Toggle, if song.playing { Symbol::Pause } else { Symbol::Play }, 32.0, true);
    button(Part::Next, Symbol::Forward, 25.0, song.can_next);

    let (Some(position), Some(timeline)) = (song.position(now), song.timeline) else { return };
    let area = Part::Progress.area();
    let is_hovered = hovered == Some(Part::Progress);
    let part = song.progress(now).unwrap_or_default();
    kit.line(area, part, if is_hovered { 6.0 } else { 4.0 }, is_hovered && song.can_seek);
    let times = Area { y: area.bottom() - 1.0, h: 14.0, ..area };
    let left = format!("-{}", duration(timeline.length - position));
    for (time, align) in [(duration(position), Align::Left), (left, Align::Right)] {
        kit.write(&time, (10.5, Weight::Medium), times, align, kit.ink(0.5));
    }
}
