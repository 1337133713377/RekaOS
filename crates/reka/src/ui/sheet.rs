//! The cheat sheet of the key bindings.

use reka_core::config::Rgba;
use reka_core::keys::is_modifier;
use reka_core::sheet::{columns, sheet, Section};
use reka_core::{Config, Rect, Size};
use serde_json::{json, Value};
use windows::core::{Error, Result};
use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_CHAR};

use super::canvas::{Align, Area, Canvas, Font, Text, Weight};
use super::panel::{Kind, Panel};
use super::{Input, Reaction, Spot, View};

/// Free room around the window.
const MARGIN: f64 = 24.0;
const MAX_COLUMNS: usize = 4;
const PADDING: f32 = 28.0;
const HEADER: f32 = 52.0;
const FOOTER: f32 = 34.0;
const COLUMN_GAP: f32 = 36.0;
const TITLE_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 30.0;
const SECTION_GAP: f32 = 14.0;
const KEY_HEIGHT: f32 = 22.0;
const KEY_PADDING: f32 = 8.0;
const KEY_GAP: f32 = 4.0;
/// Between the keys and what they do.
const LABEL_GAP: f32 = 14.0;
const RADIUS: f32 = 16.0;
const HINT: &str = "N'importe quelle touche ferme cette fenêtre. \
                    Tout se règle dans %USERPROFILE%\\.config\\reka\\config.toml";

pub struct Sheet {
    panel: Panel,
    rect: Rect,
    sections: Vec<Section>,
}

impl Sheet {
    pub fn open(canvas: &Canvas, spot: Spot, config: &Config) -> Result<Self> {
        let sections = sheet(&config.binds, &character);
        let layout = Layout::new(canvas, &sections, config, spot).ok_or_else(Error::empty)?;
        let rect = spot.work.centered(layout.size());
        let mut panel = Panel::new(Kind::Focusable)?;
        panel.paint(canvas, rect, layout.scale, Rgba::default(), |c| layout.draw(c, config))?;
        Ok(Self { panel, rect, sections })
    }
}

impl View for Sheet {
    fn panel(&self) -> &Panel {
        &self.panel
    }

    fn panel_mut(&mut self) -> &mut Panel {
        &mut self.panel
    }

    fn handle(&mut self, input: Input) -> Reaction {
        match input {
            // Time to try what is written there.
            Input::Key(vk, _) if is_modifier(vk) => Reaction::default(),
            Input::Key(..) | Input::Click(_) | Input::RightClick(_) => Reaction::CLOSE,
            _ => Reaction::default(),
        }
    }

    fn describe(&self) -> Value {
        let rows = self.sections.iter().flat_map(|section| {
            section.rows.iter().map(
                |row| json!({ "section": section.title, "keys": row.keys, "label": row.label }),
            )
        });
        json!({ "panel": "binds", "rect": self.rect, "rows": rows.collect::<Vec<_>>() })
    }
}

/// What a key types on the current keyboard.
pub fn character(vk: u8) -> Option<char> {
    // SAFETY: no pointers involved. The highest bit marks dead keys.
    let typed = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_CHAR) } & 0x7FFF_FFFF;
    char::from_u32(typed).filter(|c| *c != '\0')
}

// ----- Drawing -----

struct Row {
    keys: Vec<Text>,
    label: Option<Text>,
}

impl Row {
    fn keys_width(&self) -> f32 {
        let gaps = KEY_GAP * self.keys.len().saturating_sub(1) as f32;
        self.keys.iter().map(key_width).sum::<f32>() + gaps
    }
}

/// Of the whole key, never narrower than high.
fn key_width(name: &Text) -> f32 {
    (name.width + 2.0 * KEY_PADDING).max(KEY_HEIGHT)
}

struct Column {
    sections: Vec<(Option<Text>, Vec<Row>)>,
    keys: f32,
    labels: f32,
}

impl Column {
    fn width(&self) -> f32 {
        self.keys + LABEL_GAP + self.labels
    }

    fn height(&self) -> f32 {
        let rows = |(_, rows): &(_, Vec<Row>)| ROW_HEIGHT * rows.len() as f32;
        self.sections.iter().map(|s| TITLE_HEIGHT + rows(s) + SECTION_GAP).sum::<f32>()
            - SECTION_GAP
    }
}

/// Every text measured, in as many columns as fits the screen best.
pub struct Layout {
    pub scale: f64,
    width: f32,
    height: f32,
    columns: Vec<Column>,
    hint: Option<Text>,
}

impl Layout {
    pub fn new(canvas: &Canvas, sections: &[Section], config: &Config, spot: Spot) -> Option<Self> {
        let family = config.bar.font.as_str();
        let bold = |size| Font { family, size, weight: Weight::Bold };
        let normal = |size| Font { family, size, weight: Weight::Normal };
        let heights: Vec<f32> = sections
            .iter()
            .map(|s| TITLE_HEIGHT + ROW_HEIGHT * s.rows.len() as f32 + SECTION_GAP)
            .collect();

        let arrange = |count: usize| {
            let row = |row: &reka_core::sheet::Row| Row {
                keys: row.keys.iter().filter_map(|k| canvas.text(k, bold(12.0))).collect(),
                label: canvas.text(&row.label, normal(14.0)),
            };
            let section =
                |s: &Section| (canvas.text(s.title, bold(15.0)), s.rows.iter().map(row).collect());
            let columns: Vec<Column> = columns(&heights, count)
                .into_iter()
                .map(|range| {
                    let sections: Vec<(_, Vec<Row>)> =
                        sections[range].iter().map(section).collect();
                    let rows = || sections.iter().flat_map(|(_, rows)| rows);
                    let keys = rows().map(Row::keys_width).fold(0.0, f32::max);
                    let label = |r: &Row| r.label.as_ref().map_or(0.0, |l| l.width);
                    let labels = rows().map(label).fold(0.0, f32::max);
                    Column { keys, labels, sections }
                })
                .collect();
            let gaps = COLUMN_GAP * columns.len().saturating_sub(1) as f32;
            let hint = canvas.text(HINT, normal(12.0));
            let least = hint.as_ref().map_or(0.0, |hint| hint.width);
            let width = columns.iter().map(Column::width).sum::<f32>() + gaps;
            let width = width.max(least) + 2.0 * PADDING;
            let height = columns.iter().map(Column::height).fold(0.0, f32::max)
                + HEADER
                + FOOTER
                + 2.0 * PADDING;
            // Everything must be visible, even on a small screen.
            let room = |total: i32| (f64::from(total) - 2.0 * MARGIN * spot.scale).max(1.0);
            let scale = (room(spot.work.w) / f64::from(width))
                .min(room(spot.work.h) / f64::from(height))
                .min(spot.scale);
            Self { scale, width, height, columns, hint }
        };
        // The largest text, then the shape closest to the one of a screen.
        (1..=MAX_COLUMNS).map(arrange).max_by(|a, b| {
            let shape = |l: &Self| -(l.width / l.height - 1.7).abs();
            a.scale.total_cmp(&b.scale).then(shape(a).total_cmp(&shape(b)))
        })
    }

    /// In pixels.
    pub fn size(&self) -> Size {
        let pixels = |v: f32| (f64::from(v) * self.scale).ceil() as i32;
        Size { w: pixels(self.width), h: pixels(self.height) }
    }

    pub fn draw(&self, canvas: &Canvas, config: &Config) -> Result<()> {
        let theme = &config.theme;
        let font = |size, weight| Font { family: &config.bar.font, size, weight };
        let whole = Area::new(0.0, 0.0, self.width, self.height);
        canvas.fill(whole, RADIUS, theme.surface.alpha(0xfa));
        canvas.outline(whole, RADIUS, 1.5, theme.accent);

        let line = |y, h| Area::new(PADDING, y, self.width - 2.0 * PADDING, h);
        let write = |text: &str, font, area, align, color| {
            if let Some(text) = canvas.text(text, font) {
                canvas.write(&text, area, align, color);
            }
        };
        let header = line(PADDING - 6.0, 30.0);
        write("Raccourcis de Reka", font(21.0, Weight::Bold), header, Align::Left, theme.text);
        let version = concat!("v", env!("CARGO_PKG_VERSION"));
        write(version, font(13.0, Weight::Normal), header, Align::Right, theme.muted);
        if let Some(hint) = &self.hint {
            let footer = line(self.height - PADDING - 14.0, 20.0);
            canvas.write(hint, footer, Align::Left, theme.muted);
        }

        let mut x = PADDING;
        for column in &self.columns {
            let mut y = PADDING + HEADER;
            for (title, rows) in &column.sections {
                if let Some(title) = title {
                    let area = Area::new(x, y, column.width(), TITLE_HEIGHT - 6.0);
                    canvas.write(title, area, Align::Left, theme.accent);
                }
                y += TITLE_HEIGHT;
                for row in rows {
                    let mut at = x;
                    for key in &row.keys {
                        let top = y + (ROW_HEIGHT - KEY_HEIGHT) / 2.0;
                        let cap = Area::new(at, top, key_width(key), KEY_HEIGHT);
                        canvas.fill(cap, 5.0, theme.overlay);
                        canvas.write(key, cap, Align::Center, theme.text);
                        at += cap.w + KEY_GAP;
                    }
                    if let Some(label) = &row.label {
                        let start = x + column.keys + LABEL_GAP;
                        let area = Area::new(start, y, column.labels, ROW_HEIGHT);
                        canvas.write(label, area, Align::Left, theme.text);
                    }
                    y += ROW_HEIGHT;
                }
                y += SECTION_GAP;
            }
            x += column.width() + COLUMN_GAP;
        }
        Ok(())
    }
}
