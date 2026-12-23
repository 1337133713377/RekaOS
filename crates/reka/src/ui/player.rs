//! What is playing, in large: picture, position in the song, and buttons.

use std::sync::Arc;

use reka_core::bar::{duration, one_line, Command, Song, TICKS_PER_SECOND};
use reka_core::image::Image;
use reka_core::playhead::Playhead;
use reka_core::theme::{legible, readable};
use reka_core::{Config, Point, Rect, Size};
use serde_json::{json, Map, Value};
use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE,
};

use super::canvas::{Align, Area, Canvas, Font, Weight};
use super::panel::{Kind, Panel};
use super::{key, Input, Live, Reaction, Spot, View};

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 178.0;
const PADDING: f32 = 16.0;
const COVER: f32 = 112.0;
const RADIUS: f32 = 12.0;
/// Between the panel and what opened it.
const DISTANCE: f64 = 6.0;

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
        const MIDDLE: f32 = (PADDING + COVER + PADDING + WIDTH - PADDING) / 2.0;
        const TOP: f32 = PADDING + 70.0;
        match self {
            Self::Previous => Area::new(MIDDLE - 71.0, TOP, 42.0, 42.0),
            Self::Toggle => Area::new(MIDDLE - 21.0, TOP, 42.0, 42.0),
            Self::Next => Area::new(MIDDLE + 29.0, TOP, 42.0, 42.0),
            Self::Progress => {
                Area::new(PADDING, HEIGHT - PADDING - 24.0, WIDTH - 2.0 * PADDING, 24.0)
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
        let distance = (DISTANCE * spot.scale).round() as i32;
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
    let area = Part::Progress.area();
    Area::new(area.x + TIME_WIDTH, area.y, area.w - 2.0 * TIME_WIDTH, area.h).to_pixels(scale)
}

/// On each side of that line.
const TIME_WIDTH: f32 = 50.0;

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
            let background = Default::default();
            self.panel.paint(canvas, self.rect, self.scale, background, |canvas| {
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

    fn is_clickable(&self, at: Point) -> bool {
        self.head.is_held() || self.part(at).is_some()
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
    let theme = &config.theme;
    let family = config.bar.font.as_str();
    let whole = Area::new(0.0, 0.0, WIDTH, HEIGHT);
    canvas.fill(whole, RADIUS, theme.surface.alpha(0xfc));
    canvas.outline(whole, RADIUS, 1.0, theme.overlay);

    let font = |size, weight| Font { family, size, weight };
    let Some(song) = song else {
        if let Some(text) = canvas.text("Aucune musique en cours", font(14.0, Weight::Normal)) {
            canvas.write(&text, whole, Align::Center, theme.muted);
        }
        return;
    };

    // The colors of the picture, as long as they can be seen.
    let accent = cover.and_then(Image::vivid_color).unwrap_or(theme.accent);
    let accent = legible(accent, theme.surface, 3.0);

    let picture = Area::new(PADDING, PADDING, COVER, COVER);
    if let Some(cover) = cover {
        canvas.image(cover, picture, RADIUS - 4.0);
    } else {
        canvas.fill(picture, RADIUS - 4.0, theme.overlay.alpha(0x80));
        if let Some(note) = canvas.icon("\u{e8d6}", 40.0) {
            canvas.write(&note, picture, Align::Center, theme.muted);
        }
    }

    let x = picture.right() + PADDING;
    let line = |y: f32, h: f32| Area::new(x, y, WIDTH - PADDING - x, h);
    let texts = [
        (&song.title, font(17.0, Weight::Bold), line(PADDING - 3.0, 26.0), theme.text),
        (&song.artist, font(13.0, Weight::Normal), line(PADDING + 23.0, 20.0), theme.text),
        (&song.album, font(12.0, Weight::Normal), line(PADDING + 43.0, 18.0), theme.muted),
    ];
    for (text, font, area, color) in texts {
        if let Some(text) = canvas.text(&one_line(text), font) {
            canvas.write(&text, area, Align::Left, color);
        }
    }

    let button = |part: Part, glyph: &str, size: f32, enabled: bool| {
        let area = part.area();
        let is_hovered = hovered == Some(part);
        let color = if part == Part::Toggle {
            canvas.fill(area.inset(if is_hovered { 0.0 } else { 1.0 }), 21.0, accent);
            readable(accent, theme.surface, theme.text)
        } else {
            if is_hovered {
                canvas.fill(area.inset(3.0), 18.0, theme.overlay.alpha(0xa0));
            }
            if enabled {
                theme.text
            } else {
                theme.overlay
            }
        };
        if let Some(icon) = canvas.icon(glyph, size) {
            canvas.write(&icon, area, Align::Center, color);
        }
    };
    button(Part::Previous, "\u{e892}", 16.0, song.can_previous);
    button(Part::Toggle, if song.playing { "\u{e769}" } else { "\u{e768}" }, 17.0, true);
    button(Part::Next, "\u{e893}", 16.0, song.can_next);

    let (Some(position), Some(timeline)) = (song.position(now), song.timeline) else { return };
    let area = Part::Progress.area();
    let middle = area.y + area.h / 2.0;
    let thickness = if hovered == Some(Part::Progress) { 6.0 } else { 4.0 };
    let whole = Area::new(
        area.x + TIME_WIDTH,
        middle - thickness / 2.0,
        area.w - 2.0 * TIME_WIDTH,
        thickness,
    );
    let done = whole.w * song.progress(now).unwrap_or_default();
    canvas.fill(whole, thickness / 2.0, theme.overlay);
    canvas.fill(Area { w: done, ..whole }, thickness / 2.0, accent);
    if song.can_seek {
        let radius = thickness * 1.4;
        let handle =
            Area::new(whole.x + done - radius, middle - radius, 2.0 * radius, 2.0 * radius);
        canvas.fill(handle, radius, accent);
    }
    let sides = [(position, Align::Left), (timeline.length, Align::Right)];
    for (time, align) in sides {
        if let Some(text) = canvas.text(&duration(time), font(12.0, Weight::Normal)) {
            canvas.write(&text, area, align, theme.muted);
        }
    }
}
