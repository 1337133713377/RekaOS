//! Borders around windows: as thick as wanted, with round corners and a gradient, on
//! any version of Windows.
//!
//! Each one is made of four thin windows of ours, right above the one they go around.
//! They live on their own thread, which moves them all in the same step, and ignores the
//! mouse. It also shows where the window that the mouse holds would go.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reka_core::config::{Color, Paint};
use reka_core::ring::{Ring, OVERLAP};
use reka_core::{Rect, WindowId};
use windows::core::{w, Error, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::canvas::{Area, Canvas};
use super::panel::{Kind, Panel};
use super::wait;
use crate::window;

pub const CLASS: PCWSTR = w!("RekaBorder");
pub const HINT_CLASS: PCWSTR = w!("RekaHint");

/// When to check the order of the windows again after it may have changed: applications
/// take some time to come to the front.
const CHECKS: [Duration; 3] =
    [Duration::ZERO, Duration::from_millis(40), Duration::from_millis(200)];
/// Borders kept for later when their window goes away.
const MOST_SPARE: usize = 8;

/// The border that a window must have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    pub window: WindowId,
    pub ring: Ring,
    pub paint: Paint,
    /// In degrees.
    pub angle: f32,
}

impl Border {
    /// Whether moving the drawing of another one is enough.
    fn looks_like(&self, other: &Self) -> bool {
        self.ring.looks_like(&other.ring) && (self.paint, self.angle) == (other.paint, other.angle)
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
    borders: Vec<Border>,
    hint: Option<Hint>,
    /// Windows may have changed places.
    restack: bool,
    quit: bool,
}

static WANTED: Mutex<Wanted> =
    Mutex::new(Wanted { borders: Vec::new(), hint: None, restack: false, quit: false });
/// The thread that owns the windows, or 0.
static THREAD: AtomicU32 = AtomicU32::new(0);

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

/// Shows exactly these borders. Never waits.
pub fn show(borders: Vec<Border>) {
    {
        let mut wanted = wanted();
        if wanted.borders == borders {
            return;
        }
        wanted.borders = borders;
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
        if wanted.restack || wanted.borders.is_empty() {
            return;
        }
        wanted.restack = true;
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
    // SAFETY: `message` is writable. The class and its procedure live as long as the
    // program. Peeking creates the message queue, before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        for name in [CLASS, HINT_CLASS] {
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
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
        wait(borders.checks.first().copied());
        // SAFETY: `message` is writable.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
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

/// The four windows of a border, and what they show.
struct Strips {
    panels: [Panel; 4],
    shown: Option<Border>,
}

#[derive(Default)]
struct Borders {
    canvas: Option<Canvas>,
    borders: HashMap<WindowId, Strips>,
    spare: Vec<Strips>,
    hint: Option<Panel>,
    hinted: Option<Hint>,
    /// When to check the order of the windows, the soonest first.
    checks: Vec<Instant>,
    failed: bool,
}

impl Borders {
    /// Makes the windows match what is wanted. Returns false to stop.
    fn refresh(&mut self) -> bool {
        let (wanted, hint, restack) = {
            let mut wanted = wanted();
            if wanted.quit {
                return false;
            }
            (wanted.borders.clone(), wanted.hint, std::mem::take(&mut wanted.restack))
        };
        self.remove_others(&wanted);
        match self.draw(&wanted).and_then(|()| self.draw_hint(hint)) {
            Ok(()) => self.failed = false,
            Err(e) => {
                // Start from scratch next time.
                self.canvas = None;
                if !std::mem::replace(&mut self.failed, true) {
                    log::error!("could not draw a border: {e}");
                }
            }
        }

        let now = Instant::now();
        if restack {
            self.checks = CHECKS.iter().map(|delay| now + *delay).collect();
        }
        if self.checks.first().is_some_and(|when| now >= *when) {
            self.checks.retain(|when| *when > now);
            for (window, strips) in &self.borders {
                strips.put_above(*window);
            }
        }
        true
    }

    fn remove_others(&mut self, wanted: &[Border]) {
        let is_wanted = |window: &WindowId| wanted.iter().any(|b| b.window == *window);
        let gone: Vec<WindowId> =
            self.borders.keys().filter(|window| !is_wanted(window)).copied().collect();
        for window in gone {
            let Some(mut strips) = self.borders.remove(&window) else { continue };
            strips.panels.iter_mut().for_each(|panel| panel.set_visible(false));
            strips.shown = None;
            if self.spare.len() < MOST_SPARE {
                self.spare.push(strips);
            }
        }
    }

    fn draw(&mut self, wanted: &[Border]) -> Result<()> {
        let mut moves = Vec::new();
        for border in wanted {
            let shown = self.borders.get(&border.window).and_then(|strips| strips.shown);
            match shown {
                Some(shown) if shown == *border => {}
                Some(shown) if shown.looks_like(border) => {
                    let strips = self.borders.get_mut(&border.window).ok_or_else(Error::empty)?;
                    strips.shown = Some(*border);
                    let rects = border.ring.strips();
                    moves.extend(strips.panels.iter().map(|panel| panel.hwnd).zip(rects));
                }
                _ => self.draw_one(border)?,
            }
        }
        move_together(&moves)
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

    fn draw_one(&mut self, border: &Border) -> Result<()> {
        let canvas = self.take_canvas()?;
        let is_new = !self.borders.contains_key(&border.window);
        if is_new {
            let strips = match self.spare.pop() {
                Some(strips) => strips,
                None => Strips::new()?,
            };
            self.borders.insert(border.window, strips);
        }
        let strips = self.borders.get_mut(&border.window).ok_or_else(Error::empty)?;
        strips.draw(&canvas, border)?;
        self.canvas = Some(canvas);
        if is_new {
            strips.put_above(border.window);
        }
        // In place already, and drawn.
        for (panel, rect) in strips.panels.iter_mut().zip(border.ring.strips()) {
            panel.set_visible(!is_empty(rect));
        }
        Ok(())
    }
}

fn is_empty(rect: Rect) -> bool {
    rect.w <= 0 || rect.h <= 0
}

impl Strips {
    fn new() -> Result<Self> {
        let panel = || Panel::new(Kind::Border);
        Ok(Self { panels: [panel()?, panel()?, panel()?, panel()?], shown: None })
    }

    fn draw(&mut self, canvas: &Canvas, border: &Border) -> Result<()> {
        self.shown = None;
        let Ring { width, radius, .. } = border.ring;
        let outer = border.ring.outer();
        let radius = if radius > 0 { radius + width } else { 0 };
        for (panel, rect) in self.panels.iter_mut().zip(border.ring.strips()) {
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
                let line = (width + OVERLAP) as f32;
                canvas.outline_gradient(area, radius as f32, line, border.paint, border.angle)
            })?;
        }
        self.shown = Some(*border);
        Ok(())
    }

    /// Puts the strips right above a window, below whatever covers it.
    fn put_above(&self, target: WindowId) {
        let is_ours = |h: HWND| self.panels.iter().any(|panel| panel.hwnd == h);
        // SAFETY: plain query on a handle that may be stale, which the API allows.
        let previous = |h: HWND| unsafe { GetWindow(h, GW_HWNDPREV) }.ok();
        let mut above = previous(window::hwnd(target));
        let mut count = 0;
        while let Some(h) = above.filter(|h| is_ours(*h)) {
            count += 1;
            above = previous(h);
        }
        if count == self.panels.len() {
            return;
        }
        let topmost = window::is_topmost(target);
        let first = if topmost { HWND_TOPMOST } else { HWND_TOP };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: no pointers involved, and the window belongs to this thread.
        let put = |h: HWND, after: HWND| unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, flags) };
        for panel in &self.panels {
            if !topmost && window::is_topmost(window::id(panel.hwnd)) {
                // It would stay so right below other topmost windows.
                let _ = put(panel.hwnd, HWND_NOTOPMOST);
            }
            if let Err(e) = put(panel.hwnd, above.unwrap_or(first)) {
                log::debug!("could not put a border above {target:?}: {e}");
            }
        }
    }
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
