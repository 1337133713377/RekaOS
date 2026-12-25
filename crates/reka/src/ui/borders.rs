//! What goes around the windows of applications: a title bar with three round buttons, a large
//! shadow, and a border with a gradient if one likes that, on any version of Windows.
//!
//! All of it is made of thin windows of ours, right above the one that they dress. They live
//! on their own thread, which moves them all in the same step, and only the title bars get the
//! mouse. This thread also shows where the window that the mouse holds would go.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reka_core::config::{Color, Paint};
use reka_core::frame::{main_color, Brush, Halo, Light};
use reka_core::ring::{Ring, OVERLAP};
use reka_core::{Config, Point, Rect, Size, WindowId};
use windows::core::{w, Error, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::canvas::{Area, Canvas};
use super::pane::capture;
use super::panel::{Kind, Panel};
use super::titlebar::{self, Tints, Title};
use super::{set_cursor, wait, Shape};
use crate::{send, window, Event, TitleAction};

pub const CLASS: PCWSTR = w!("RekaBorder");
pub const HINT_CLASS: PCWSTR = w!("RekaHint");
pub const SHADOW_CLASS: PCWSTR = w!("RekaShadow");
pub const TITLE_CLASS: PCWSTR = w!("RekaTitle");

/// When to check the order of the windows again after it may have changed: applications
/// take some time to come to the front.
const CHECKS: [Duration; 3] =
    [Duration::ZERO, Duration::from_millis(40), Duration::from_millis(200)];
/// When to look at the color of an application, after it changed or moved.
const LOOKS: [Duration; 3] =
    [Duration::from_millis(120), Duration::from_millis(500), Duration::from_millis(1500)];
/// Then once in a while, for the one with the focus.
const LAST_LOOK: Duration = Duration::from_secs(4);
/// Kept for later when their window goes away.
const MOST_SPARE: usize = 8;
/// Kinds of shadows that are kept: with and without the focus, on monitors of several scales.
const MOST_BRUSHES: usize = 8;

/// What a window must have around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Dress {
    pub window: WindowId,
    /// What people see of it, with its title bar.
    pub frame: Rect,
    pub border: Option<Border>,
    pub halo: Option<Halo>,
    pub title: Option<Title>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    pub width: i32,
    /// Of the corners of the window, 0 for square ones.
    pub radius: i32,
    pub paint: Paint,
    /// In degrees.
    pub angle: f32,
}

impl Border {
    fn ring(&self, frame: Rect) -> Ring {
        Ring { frame, width: self.width, radius: self.radius }
    }
}

/// The place that a window would take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hint {
    pub rect: Rect,
    pub radius: i32,
    /// Thickness of its outline.
    pub width: i32,
    pub tint: Color,
}

struct Wanted {
    dresses: Vec<Dress>,
    /// For the font and the colors of the title bars.
    config: Option<Arc<Config>>,
    hint: Option<Hint>,
    /// Windows may have changed places.
    restack: bool,
    /// Those that must come to the front, in this order.
    raised: Vec<WindowId>,
    quit: bool,
}

static WANTED: Mutex<Wanted> = Mutex::new(Wanted {
    dresses: Vec::new(),
    config: None,
    hint: None,
    restack: false,
    raised: Vec::new(),
    quit: false,
});
/// The thread that owns the windows, or 0.
static THREAD: AtomicU32 = AtomicU32::new(0);

/// The colors of the applications that have their own frame, for whoever draws their title bar.
static COLORS: Mutex<BTreeMap<WindowId, Color>> = Mutex::new(BTreeMap::new());

/// The color of the title bar of a window, if it is the one of its application.
pub fn color_of(window: WindowId) -> Option<Color> {
    COLORS.lock().unwrap_or_else(|e| e.into_inner()).get(&window).copied()
}

fn wanted() -> MutexGuard<'static, Wanted> {
    WANTED.lock().unwrap_or_else(|e| e.into_inner())
}

fn wake() {
    let thread = THREAD.load(Ordering::Acquire);
    if thread != 0 {
        // SAFETY: no pointers involved. Fails only if the thread is gone.
        let _ = unsafe { PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

pub fn start() -> std::io::Result<()> {
    std::thread::Builder::new().name("borders".into()).spawn(|| {
        if std::panic::catch_unwind(run).is_err() {
            log::error!("the borders crashed");
        }
        THREAD.store(0, Ordering::Release);
    })?;
    Ok(())
}

/// Dresses exactly these windows. Never waits.
pub fn show(dresses: Vec<Dress>, config: &Arc<Config>) {
    {
        let mut wanted = wanted();
        let is_same_look = wanted.config.as_ref().is_some_and(|known| Arc::ptr_eq(known, config));
        if wanted.dresses == dresses && is_same_look {
            return;
        }
        wanted.dresses = dresses;
        wanted.config = Some(config.clone());
    }
    wake();
}

/// Shows this one only, or none. Never waits.
pub fn hint(hint: Option<Hint>) {
    {
        let mut wanted = wanted();
        if wanted.hint == hint {
            return;
        }
        wanted.hint = hint;
    }
    wake();
}

/// To call when windows may have changed places in front of each other.
pub fn restack() {
    {
        let mut wanted = wanted();
        if wanted.restack || wanted.dresses.is_empty() {
            return;
        }
        wanted.restack = true;
    }
    wake();
}

/// Puts a window in front of the other normal ones, with what it wears, which is never behind.
pub fn raise(window: WindowId) {
    {
        let mut wanted = wanted();
        if !wanted.dresses.iter().any(|dress| dress.window == window) {
            drop(wanted);
            window::raise(window);
            return;
        }
        wanted.raised.push(window);
    }
    wake();
}

/// Removes them all, for good.
pub fn stop() {
    wanted().quit = true;
    wake();
}

fn run() {
    let mut message = MSG::default();
    // SAFETY: `message` is writable. The classes and their procedures live as long as the
    // program. Peeking creates the message queue, before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        for name in [CLASS, HINT_CLASS, SHADOW_CLASS, TITLE_CLASS] {
            let is_title = name == TITLE_CLASS;
            let class = WNDCLASSW {
                style: if is_title { CS_DBLCLKS } else { WNDCLASS_STYLES(0) },
                lpfnWndProc: Some(if is_title { on_title_message } else { on_message }),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassW(&class);
        }
        THREAD.store(GetCurrentThreadId(), Ordering::Release);
    }
    let mut borders = Borders::default();
    while borders.refresh() {
        wait(borders.next());
        // SAFETY: `message` is writable.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        for (window, input) in INPUTS.take() {
            borders.handle(window, input);
        }
        borders.check_button();
    }
}

unsafe extern "system" fn on_message(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // SAFETY: the arguments are the ones we received.
        _ => unsafe { DefWindowProcW(h, message, w, l) },
    }
}

/// What the mouse does to a title bar, in pixels from its corner.
#[derive(Clone, Copy, Debug)]
enum Input {
    Hover(Point),
    Leave,
    Press(Point),
    Release(Point),
    DoubleClick(Point),
    RightClick(Point),
}

thread_local! {
    /// The window procedure only takes notes.
    static INPUTS: RefCell<Vec<(HWND, Input)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn on_title_message(h: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = Point { x: i32::from(l.0 as i16), y: i32::from((l.0 >> 16) as i16) };
    let input = match message {
        // The window below must get the focus, not this one.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => return LRESULT(1),
        WM_MOUSEMOVE => Input::Hover(point),
        WM_MOUSELEAVE => Input::Leave,
        WM_LBUTTONDOWN => {
            // Until it is released, even outside.
            // SAFETY: no preconditions.
            unsafe { SetCapture(h) };
            Input::Press(point)
        }
        WM_LBUTTONUP => {
            // SAFETY: no preconditions.
            let _ = unsafe { ReleaseCapture() };
            Input::Release(point)
        }
        WM_LBUTTONDBLCLK => Input::DoubleClick(point),
        WM_RBUTTONUP => Input::RightClick(point),
        // SAFETY: the arguments are the ones we received.
        _ => return unsafe { DefWindowProcW(h, message, w, l) },
    };
    INPUTS.with_borrow_mut(|inputs| inputs.push((h, input)));
    LRESULT(0)
}

/// Windows of ours around another one, and what they show.
#[derive(Default)]
struct Worn {
    border: Option<[Panel; 4]>,
    halo: Option<[Panel; 4]>,
    title: Option<Panel>,
    shown: Option<Dress>,
    /// Of an application that has its own frame, once we looked at it.
    tints: Tints,
    /// When to look at it again, the soonest first.
    looks: Vec<Instant>,
    /// What the mouse is over, and what it holds.
    hovered: bool,
    pressed: Option<Light>,
    /// What the title bar was drawn with.
    drawn: Option<(Tints, bool, Option<Light>)>,
}

#[derive(Default)]
struct Borders {
    canvas: Option<Canvas>,
    config: Arc<Config>,
    worn: HashMap<WindowId, Worn>,
    spare: Vec<Worn>,
    /// The last ones are the most recent.
    brushes: Vec<Brush>,
    hint: Option<Panel>,
    hinted: Option<Hint>,
    /// When to check the order of the windows, the soonest first.
    checks: Vec<Instant>,
    /// The title bar on which a button of the mouse is down.
    held: Option<HWND>,
    failed: bool,
}

/// Between two looks at the button that is down.
const HELD_DELAY: Duration = Duration::from_millis(15);

impl Borders {
    /// When to refresh even if nothing happens.
    fn next(&self) -> Option<Instant> {
        let looks = self.worn.values().filter_map(|worn| worn.looks.first().copied());
        let held = self.held.map(|_| Instant::now() + HELD_DELAY);
        self.checks.first().copied().into_iter().chain(looks).chain(held).min()
    }

    /// Sees when the button is released even if another window is told: the application can
    /// come in front of its title bar for a short time, when it gets the focus.
    fn check_button(&mut self) {
        let Some(held) = self.held.filter(|_| !window::mouse_button_down()) else { return };
        // SAFETY: no preconditions. Only this thread could have it.
        let _ = unsafe { ReleaseCapture() };
        let (at, corner) = (window::cursor(), window::outer_rect(window::id(held)));
        let corner = corner.unwrap_or_default();
        self.handle(held, Input::Release(Point { x: at.x - corner.x, y: at.y - corner.y }));
    }

    /// Makes the windows match what is wanted. Returns false to stop.
    fn refresh(&mut self) -> bool {
        let (wanted, config, hint, restack, raised) = {
            let mut wanted = wanted();
            if wanted.quit {
                return false;
            }
            let restack = std::mem::take(&mut wanted.restack);
            let raised = std::mem::take(&mut wanted.raised);
            (wanted.dresses.clone(), wanted.config.clone(), wanted.hint, restack, raised)
        };
        if let Some(config) = config.filter(|config| !Arc::ptr_eq(config, &self.config)) {
            self.config = config;
            self.worn.values_mut().for_each(|worn| worn.drawn = None);
        }
        self.remove_others(&wanted);
        self.look();
        match self.draw(&wanted).and_then(|()| self.draw_hint(hint)) {
            Ok(()) => self.failed = false,
            Err(e) => {
                // Start from scratch next time.
                self.canvas = None;
                if !std::mem::replace(&mut self.failed, true) {
                    log::error!("could not dress a window: {e}");
                }
            }
        }

        for id in &raised {
            match self.worn.get(id) {
                Some(worn) => worn.lead(*id),
                None => window::raise(*id),
            }
        }
        let now = Instant::now();
        if restack || !raised.is_empty() {
            self.checks = CHECKS.iter().map(|delay| now + *delay).collect();
        }
        if self.checks.first().is_some_and(|when| now >= *when) {
            self.checks.retain(|when| *when > now);
            for (window, worn) in &self.worn {
                worn.put_above(*window);
            }
        }
        true
    }

    fn remove_others(&mut self, wanted: &[Dress]) {
        let is_wanted = |window: &WindowId| wanted.iter().any(|dress| dress.window == *window);
        let gone: Vec<WindowId> =
            self.worn.keys().filter(|window| !is_wanted(window)).copied().collect();
        for window in gone {
            let Some(mut worn) = self.worn.remove(&window) else { continue };
            if !window::exists(window) {
                COLORS.lock().unwrap_or_else(|e| e.into_inner()).remove(&window);
            }
            worn.panels_mut().for_each(|panel| panel.set_visible(false));
            if self.spare.len() < MOST_SPARE {
                let Worn { border, halo, title, .. } = worn;
                self.spare.push(Worn { border, halo, title, ..Worn::default() });
            }
        }
    }

    /// Looks at the applications whose title bar must have the same color as they do.
    fn look(&mut self) {
        let now = Instant::now();
        for (id, worn) in &mut self.worn {
            if worn.looks.first().is_none_or(|when| now < *when) {
                continue;
            }
            worn.looks.retain(|when| *when > now);
            let (Some(dress), Some(bar)) = (&worn.shown, &worn.title) else { continue };
            let Some(title) = &dress.title else { continue };
            if let Some(tints) = seen(*id, dress.frame, title, bar.hwnd) {
                worn.tints = tints;
                let mut colors = COLORS.lock().unwrap_or_else(|e| e.into_inner());
                match tints.bar {
                    Some(color) => colors.insert(*id, color),
                    None => colors.remove(id),
                };
            }
            // Applications change without a word, and the one in front is what people look at.
            if worn.looks.is_empty() && title.is_outside && title.is_active {
                worn.looks.push(now + LAST_LOOK);
            }
        }
    }

    fn draw(&mut self, wanted: &[Dress]) -> Result<()> {
        let mut moves = Vec::new();
        for dress in wanted {
            if !self.worn.contains_key(&dress.window) {
                let worn = self.spare.pop().unwrap_or_default();
                self.worn.insert(dress.window, worn);
            }
            let is_done = self
                .worn
                .get(&dress.window)
                .is_some_and(|worn| worn.shown.as_ref() == Some(dress) && !worn.needs_title(dress));
            if is_done {
                continue;
            }
            let canvas = self.take_canvas()?;
            let config = self.config.clone();
            if let Some(halo) = dress.halo {
                self.prepare(halo);
            }
            let worn = self.worn.get_mut(&dress.window).ok_or_else(Error::empty)?;
            let is_new = worn.wear(&canvas, dress, &self.brushes, &config, &mut moves)?;
            self.canvas = Some(canvas);
            if is_new {
                worn.put_above(dress.window);
                worn.show(dress);
            }
        }
        move_together(&moves)
    }

    /// Drawing shadows of a kind for the first time takes longer.
    fn prepare(&mut self, halo: Halo) {
        if !self.brushes.iter().any(|brush| brush.halo == halo) {
            if self.brushes.len() >= MOST_BRUSHES {
                self.brushes.remove(0);
            }
            self.brushes.push(Brush::new(halo));
        }
    }

    /// To put back afterwards, unless something fails.
    fn take_canvas(&mut self) -> Result<Canvas> {
        self.canvas.take().map_or_else(Canvas::new, Ok)
    }

    fn draw_hint(&mut self, wanted: Option<Hint>) -> Result<()> {
        if wanted == self.hinted {
            return Ok(());
        }
        self.hinted = None;
        if let Some(hint) = wanted.filter(|hint| !is_empty(hint.rect)) {
            let canvas = self.take_canvas()?;
            let mut panel = match self.hint.take() {
                Some(panel) => panel,
                None => Panel::new(Kind::Hint)?,
            };
            let area = Area::new(0.0, 0.0, hint.rect.w as f32, hint.rect.h as f32);
            let (radius, width) = (hint.radius as f32, hint.width as f32);
            panel.paint(&canvas, hint.rect, 1.0, Default::default(), |canvas| {
                canvas.fill(area, radius, hint.tint.alpha(70));
                canvas.outline(area, radius, width, hint.tint.alpha(230));
                Ok(())
            })?;
            panel.set_visible(true);
            self.hint = Some(panel);
            self.canvas = Some(canvas);
        } else if let Some(panel) = &mut self.hint {
            panel.set_visible(false);
        }
        self.hinted = wanted;
        Ok(())
    }

    // ----- Mouse -----

    fn handle(&mut self, window: HWND, input: Input) {
        match input {
            Input::Press(_) => self.held = Some(window),
            // Once is enough.
            Input::Release(_) if self.held.take().is_none() => return,
            _ => {}
        }
        let is_it = |worn: &Worn| worn.title.as_ref().is_some_and(|panel| panel.hwnd == window);
        let Some((id, worn)) = self.worn.iter_mut().find(|(_, worn)| is_it(worn)) else { return };
        let Some(Dress { frame, title: Some(title), .. }) = &worn.shown else { return };
        log::trace!("title bar of {id:?}: {input:?}");
        let tell = |action| send(Event::Title(*id, action));
        let light = |at: Point| {
            let scale = title.scale as f32;
            let (x, y) = (at.x as f32 / scale, at.y as f32 / scale);
            Light::at(x, y, title.height as f32 / scale).filter(|light| title.has(*light))
        };
        let on_screen = |at: Point| Point { x: frame.x + at.x, y: frame.y + at.y };
        match input {
            Input::Hover(at) => {
                set_cursor(window, title.cursor(at, frame.w));
                worn.hovered = light(at).is_some();
            }
            Input::Leave => worn.hovered = false,
            Input::Press(at) => {
                worn.pressed = light(at);
                if worn.pressed.is_none() {
                    let is_edge = title.cursor(at, frame.w) != Shape::Arrow;
                    let at = on_screen(at);
                    tell(if is_edge { TitleAction::Resize(at) } else { TitleAction::Hold(at) });
                }
            }
            Input::Release(at) => match worn.pressed.take() {
                None => send(Event::Release { canceled: false }),
                Some(pressed) if light(at) == Some(pressed) => tell(match pressed {
                    Light::Close => TitleAction::Close,
                    Light::Minimize => TitleAction::Minimize,
                    Light::Zoom => TitleAction::FullScreen,
                }),
                Some(_) => {}
            },
            Input::DoubleClick(at) if light(at).is_none() => tell(TitleAction::Zoom),
            Input::DoubleClick(_) => {}
            Input::RightClick(at) => tell(TitleAction::Menu(on_screen(at))),
        }
    }
}

/// The colors at the top of an application, if nothing hides it but our own bar, which is
/// transparent there.
fn seen(id: WindowId, frame: Rect, title: &Title, bar: HWND) -> Option<Tints> {
    if !title.is_outside {
        return Some(Tints::default());
    }
    let Rect { x, y, w, .. } = frame;
    // A line right below our bar, without its ends.
    let top = y + title.height + (2.0 * title.scale).round() as i32;
    let buttons = title.buttons.unwrap_or_default();
    let width = w - buttons.w - (12.0 * title.scale) as i32;
    let line = Rect::new(x + (10.0 * title.scale) as i32, top, width, 1);
    let is_seen = |part: i32| {
        let there = window::at(Point { x: line.x + line.w * part / 5, y: top });
        there.is_some_and(|there| there == id || there == window::id(bar))
    };
    if width < 40 || !(1..5).all(is_seen) {
        return None;
    }
    let bar = main_color(&capture(line).ok()?)?;
    // Next to its own buttons, at the middle of their height.
    let patch = (buttons.w > 0).then(|| {
        let side = (6.0 * title.scale).round() as i32;
        let at = Point { x: x + w - buttons.w - side, y: y + title.height + buttons.h / 2 };
        main_color(&capture(Rect::new(at.x, at.y, side - 1, 1)).ok()?)
    });
    Some(Tints { bar: Some(bar), patch: patch.flatten() })
}

fn is_empty(rect: Rect) -> bool {
    rect.w <= 0 || rect.h <= 0
}

fn four(kind: Kind) -> Result<[Panel; 4]> {
    let panel = || Panel::new(kind);
    Ok([panel()?, panel()?, panel()?, panel()?])
}

impl Worn {
    fn panels_mut(&mut self) -> impl Iterator<Item = &mut Panel> {
        let strips = self.border.iter_mut().chain(self.halo.iter_mut()).flatten();
        strips.chain(self.title.iter_mut())
    }

    fn panels(&self) -> impl Iterator<Item = &Panel> {
        let strips = self.border.iter().chain(self.halo.iter()).flatten();
        strips.chain(self.title.iter())
    }

    /// Whether the title bar is not like that anymore.
    fn needs_title(&self, dress: &Dress) -> bool {
        dress.title.is_some() && self.drawn != Some((self.tints, self.hovered, self.pressed))
    }

    /// Draws what changed, and prepares the moves of the rest. Returns whether some of it was
    /// not there.
    fn wear(
        &mut self,
        canvas: &Canvas,
        dress: &Dress,
        brushes: &[Brush],
        config: &Config,
        moves: &mut Vec<(HWND, Rect)>,
    ) -> Result<bool> {
        let before = self.shown.take();
        let same_size =
            |other: &Dress| (other.frame.w, other.frame.h) == (dress.frame.w, dress.frame.h);
        let known = before.as_ref().filter(|known| same_size(known));
        let mut is_new = before.is_none();

        if let Some(border) = &dress.border {
            is_new |= self.border.is_none() || before.as_ref().is_some_and(|b| b.border.is_none());
            let panels = match self.border.take() {
                Some(panels) => panels,
                None => four(Kind::Border)?,
            };
            let panels = self.border.insert(panels);
            let ring = border.ring(dress.frame);
            if known.is_some_and(|known| known.border == dress.border) {
                moves.extend(panels.iter().map(|panel| panel.hwnd).zip(ring.strips()));
            } else {
                draw_border(canvas, panels, border, ring)?;
            }
        }
        if let Some(halo) = &dress.halo {
            is_new |= self.halo.is_none() || before.as_ref().is_some_and(|b| b.halo.is_none());
            let panels = match self.halo.take() {
                Some(panels) => panels,
                None => four(Kind::Shadow)?,
            };
            let panels = self.halo.insert(panels);
            let strips = halo.strips(dress.frame);
            if known.is_some_and(|known| known.halo == dress.halo) {
                moves.extend(panels.iter().map(|panel| panel.hwnd).zip(strips));
            } else if let Some(brush) = brushes.iter().find(|brush| brush.halo == *halo) {
                let images = brush.draw(Size { w: dress.frame.w, h: dress.frame.h });
                for ((panel, strip), image) in panels.iter_mut().zip(strips).zip(&images) {
                    if !is_empty(strip) {
                        let area = Area::new(0.0, 0.0, strip.w as f32, strip.h as f32);
                        panel.paint(canvas, strip, 1.0, Default::default(), |canvas| {
                            canvas.image(image, area, 0.0);
                            Ok(())
                        })?;
                    }
                }
            }
        }
        if let Some(title) = &dress.title {
            is_new |= self.title.is_none() || before.as_ref().is_some_and(|b| b.title.is_none());
            let panel = match self.title.take() {
                Some(panel) => panel,
                None => Panel::new(Kind::Title)?,
            };
            let panel = self.title.insert(panel);
            let rect = title.rect(dress.frame);
            let look = (self.tints, self.hovered, self.pressed);
            let is_same = known.is_some_and(|known| known.title == dress.title);
            if is_same && self.drawn == Some(look) {
                moves.push((panel.hwnd, rect));
            } else {
                panel.paint(canvas, rect, title.scale, Default::default(), |canvas| {
                    titlebar::draw(canvas, dress.frame.w, title, look, config);
                    Ok(())
                })?;
                self.drawn = Some(look);
            }
            // The color of an application changes with its state, and with its content.
            if title.is_outside && known.is_none_or(|known| known.title != dress.title) {
                let now = Instant::now();
                self.looks = LOOKS.iter().map(|delay| now + *delay).collect();
            }
        }
        // What is not wanted anymore.
        let hide = |panels: &mut Option<[Panel; 4]>| {
            panels.iter_mut().flatten().for_each(|panel| panel.set_visible(false));
        };
        if dress.border.is_none() {
            hide(&mut self.border);
        }
        if dress.halo.is_none() {
            hide(&mut self.halo);
        }
        if dress.title.is_none() {
            self.title.iter_mut().for_each(|panel| panel.set_visible(false));
        }
        self.shown = Some(dress.clone());
        Ok(is_new)
    }

    /// Everything is in place already, and drawn.
    fn show(&mut self, dress: &Dress) {
        if let (Some(border), Some(panels)) = (&dress.border, &mut self.border) {
            for (panel, strip) in panels.iter_mut().zip(border.ring(dress.frame).strips()) {
                panel.set_visible(!is_empty(strip));
            }
        }
        if let (Some(halo), Some(panels)) = (&dress.halo, &mut self.halo) {
            for (panel, strip) in panels.iter_mut().zip(halo.strips(dress.frame)) {
                panel.set_visible(!is_empty(strip));
            }
        }
        if let (Some(_), Some(panel)) = (&dress.title, &mut self.title) {
            panel.set_visible(true);
        }
    }

    /// Brings our windows to the front, then their target right below them.
    fn lead(&self, target: WindowId) {
        // The next ones go below the first one.
        let mut all = self.panels().map(|panel| window::id(panel.hwnd));
        let Some(first) = all.next().filter(|_| !window::is_topmost(target)) else {
            return window::raise(target);
        };
        window::raise(first);
        let last = all.fold(first, |above, panel| {
            window::put_below(panel, above);
            panel
        });
        window::put_below(target, last);
    }

    /// Puts our windows right above another one, below whatever covers it.
    fn put_above(&self, target: WindowId) {
        let all: Vec<HWND> = self.panels().map(|panel| panel.hwnd).collect();
        let is_ours = |h: HWND| all.contains(&h);
        // SAFETY: plain query on a handle that may be stale, which the API allows.
        let previous = |h: HWND| unsafe { GetWindow(h, GW_HWNDPREV) }.ok();
        let mut above = previous(window::hwnd(target));
        let mut count = 0;
        while let Some(h) = above.filter(|h| is_ours(*h)) {
            count += 1;
            above = previous(h);
        }
        if count == all.len() {
            return;
        }
        log::trace!("what {target:?} wears goes back in front of it, below {above:?}");
        let topmost = window::is_topmost(target);
        let first = if topmost { HWND_TOPMOST } else { HWND_TOP };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: no pointers involved, and the window belongs to this thread.
        let put = |h: HWND, after: HWND| unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, flags) };
        for panel in all {
            if !topmost && window::is_topmost(window::id(panel)) {
                // It would stay so right below other topmost windows.
                let _ = put(panel, HWND_NOTOPMOST);
            }
            if let Err(e) = put(panel, above.unwrap_or(first)) {
                log::debug!("could not dress {target:?}: {e}");
            }
        }
    }
}

fn draw_border(
    canvas: &Canvas,
    panels: &mut [Panel; 4],
    border: &Border,
    ring: Ring,
) -> Result<()> {
    let outer = ring.outer();
    let radius = if ring.radius > 0 { ring.radius + ring.width } else { 0 };
    for (panel, rect) in panels.iter_mut().zip(ring.strips()) {
        if is_empty(rect) {
            continue;
        }
        // The whole border, seen through this window.
        let area = Area::new(
            (outer.x - rect.x) as f32,
            (outer.y - rect.y) as f32,
            outer.w as f32,
            outer.h as f32,
        );
        panel.paint(canvas, rect, 1.0, Default::default(), |canvas| {
            let line = (ring.width + OVERLAP) as f32;
            canvas.outline_gradient(area, radius as f32, line, border.paint, border.angle)
        })?;
    }
    Ok(())
}

/// Moves windows of this thread in a single step.
fn move_together(moves: &[(HWND, Rect)]) -> Result<()> {
    if moves.is_empty() {
        return Ok(());
    }
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE;
    // SAFETY: the structure goes from call to call, as each may replace it. The windows
    // belong to this thread.
    unsafe {
        let mut all = BeginDeferWindowPos(moves.len() as i32)?;
        for (hwnd, rect) in moves {
            all = DeferWindowPos(all, *hwnd, None, rect.x, rect.y, 0, 0, flags)?;
        }
        EndDeferWindowPos(all)
    }
}
