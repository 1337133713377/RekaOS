//! What the launcher knows: the programs, their icons, and which ones are used the most.
//!
//! Everything is prepared in the background, so that the launcher opens at once.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reka_core::apps::is_same;
use reka_core::dock::Pin;
use reka_core::icons;
use reka_core::image::Image;
use reka_core::launcher::{search, Entry, Found, History, Target};

use crate::files;
use crate::programs::{self, Helper, Program};

/// After the start of Reka: the session has better things to do at first.
const START_DELAY: Duration = Duration::from_secs(4);
/// The list stays valid for this long.
const FRESH: Duration = Duration::from_secs(5);
/// Failures of the other process before giving up on icons.
const MOST_FAILURES: u32 = 5;

#[derive(Default)]
pub struct Catalog {
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    programs: Arc<Vec<Entry>>,
    /// By identifier of what they are for.
    icons: HashMap<String, Arc<Image>>,
    names: HashMap<String, String>,
    /// What the taskbar of Windows has, once it was asked for.
    taskbar: Option<Vec<Pin>>,
    history: History,
}

pub enum Message {
    /// Lists the programs and reads their icons, in this size, once there is time for it.
    Prepare(u32),
    /// Does it now: the launcher is opening.
    Open(u32),
    /// Icons to read before the others.
    Want(Vec<String>),
    /// Icons to read when there is time, in this size at least.
    Need(u32, Vec<String>),
    /// Something was started, designated by its [`Entry::key`].
    Used(String),
    /// What the taskbar of Windows has is needed.
    Taskbar,
}

impl Catalog {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Another list each time it changes.
    pub fn programs(&self) -> Arc<Vec<Entry>> {
        self.known().programs.clone()
    }

    pub fn icon(&self, id: &str) -> Option<Arc<Image>> {
        self.known().icons.get(id).cloned()
    }

    /// What a program calls itself, once its icon was needed.
    pub fn name(&self, id: &str) -> Option<String> {
        self.known().names.get(id).cloned()
    }

    pub fn taskbar(&self) -> Option<Vec<Pin>> {
        self.known().taskbar.clone()
    }

    pub fn search(&self, query: &str, entries: &[Entry]) -> Vec<Found> {
        search(query, entries, &self.known().history, now())
    }
}

/// Of the icons, for a monitor of this scale: large enough for the largest ones.
pub fn side(scale: f64) -> u32 {
    (104.0 * scale).ceil() as u32
}

/// In seconds since 1970.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// `changed` is called when there is something new to display.
pub fn start(changed: impl Fn() + Send + 'static) -> io::Result<(Arc<Catalog>, Sender<Message>)> {
    let catalog = Arc::new(Catalog::default());
    let (sender, messages) = mpsc::channel();
    let mut worker = Worker {
        catalog: catalog.clone(),
        changed: Box::new(changed),
        file: files::data_dir()?.join("launcher.json"),
        helper: None,
        failures: 0,
        side: 0,
        due: None,
        listed: None,
        read: HashSet::new(),
        wanted: VecDeque::new(),
        others: VecDeque::new(),
    };
    worker.load_history();
    std::thread::Builder::new().name("programs".into()).spawn(move || worker.run(&messages))?;
    Ok((catalog, sender))
}

struct Worker {
    catalog: Arc<Catalog>,
    changed: Box<dyn Fn() + Send>,
    /// Where the history is.
    file: PathBuf,
    /// Only while there is something to ask.
    helper: Option<Helper>,
    failures: u32,
    /// Of the icons, in pixels.
    side: u32,
    /// When to list the programs.
    due: Option<Instant>,
    listed: Option<Instant>,
    /// Those whose icon was read in this size, even in vain.
    read: HashSet<String>,
    wanted: VecDeque<String>,
    others: VecDeque<String>,
}

impl Worker {
    fn run(mut self, messages: &Receiver<Message>) {
        loop {
            let message = if self.wanted.is_empty() && self.others.is_empty() {
                self.helper = None;
                match self.due {
                    Some(due) => {
                        let left = due.saturating_duration_since(Instant::now());
                        messages.recv_timeout(left)
                    }
                    None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
                }
            } else {
                messages.try_recv().map_err(|e| match e {
                    TryRecvError::Empty => RecvTimeoutError::Timeout,
                    TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            };
            match message {
                Ok(Message::Prepare(side)) => {
                    self.set_side(side);
                    self.due = Some(Instant::now() + START_DELAY);
                }
                Ok(Message::Open(side)) => {
                    self.set_side(side);
                    if self.listed.is_none_or(|when| when.elapsed() > FRESH) {
                        self.due = Some(Instant::now());
                    }
                }
                Ok(Message::Want(ids)) => self.wanted = ids.into(),
                Ok(Message::Need(side, ids)) => {
                    self.set_side(side);
                    ids.into_iter().for_each(|id| self.others.push_front(id));
                }
                Ok(Message::Used(key)) => self.record(&key),
                Ok(Message::Taskbar) => {
                    let pins = self.ask(Helper::taskbar).unwrap_or_default();
                    log::info!("{} programs pinned to the taskbar", pins.len());
                    self.catalog.known().taskbar = Some(pins);
                    (self.changed)();
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.due.is_some_and(|due| due <= Instant::now()) {
                self.due = None;
                self.list();
            }
            self.read_icon();
        }
    }

    /// Icons can be made smaller afterwards, but not larger.
    fn set_side(&mut self, side: u32) {
        if side > self.side {
            self.side = side;
            self.read.clear();
            self.others = self.catalog.programs().iter().filter_map(Entry::key).collect();
        }
    }

    fn ask<T>(&mut self, question: impl FnOnce(&mut Helper) -> io::Result<T>) -> Option<T> {
        if self.failures > MOST_FAILURES {
            return None;
        }
        let mut helper = match self.helper.take().map_or_else(Helper::start, Ok) {
            Ok(helper) => helper,
            Err(e) => {
                log::error!("could not list the programs: {e}");
                self.failures = u32::MAX;
                return None;
            }
        };
        match question(&mut helper) {
            Ok(answer) => {
                self.helper = Some(helper);
                Some(answer)
            }
            Err(e) => {
                self.failures += 1;
                log::warn!("the list of programs failed ({}): {e}", self.failures);
                None
            }
        }
    }

    fn list(&mut self) {
        self.listed = Some(Instant::now());
        let Some(list) = self.ask(Helper::list) else { return };
        let entries: Vec<Entry> =
            list.into_iter().map(|Program { name, id }| Entry::program(name, id)).collect();
        if entries != **self.catalog.programs() {
            log::info!("{} programs", entries.len());
            self.others = entries.iter().filter_map(Entry::key).collect();
            self.catalog.known().programs = Arc::new(entries);
            (self.changed)();
        }
    }

    /// The next one that is not known yet.
    fn read_icon(&mut self) {
        let mut next = || self.wanted.pop_front().or_else(|| self.others.pop_front());
        let Some(id) = std::iter::from_fn(&mut next).find(|id| !self.read.contains(id)) else {
            return;
        };
        let side = self.side;
        let icon = match icons::art_of(&id) {
            Some(art) => Some(icons::draw(art, side as i32)),
            None => {
                let icon = self.ask(|helper| helper.icon(&id, side)).flatten();
                icon.map(|icon| icons::dress(&icon, side as i32))
            }
        };
        self.read.insert(id.clone());
        let name = self.name_of(&id);
        let is_known = {
            let mut known = self.catalog.known();
            if let Some(name) = name {
                known.names.insert(id.clone(), name);
            }
            icon.map(|icon| known.icons.insert(id, Arc::new(icon))).is_some()
        };
        if is_known {
            (self.changed)();
        }
    }

    /// The name of its entry in the Start menu, or the one that its file gives.
    fn name_of(&self, id: &str) -> Option<String> {
        let is_it = |entry: &&Entry| matches!(&entry.target, Target::Program(e) if is_same(e, id));
        let listed = self.catalog.programs().iter().find(is_it).map(|entry| entry.name.clone());
        listed.or_else(|| (!id.starts_with("shell:")).then(|| programs::name_of(id)))
    }

    // ----- History -----

    fn load_history(&mut self) {
        let history = match std::fs::read(&self.file) {
            Ok(text) => serde_json::from_slice(&text),
            Err(_) => return,
        };
        match history {
            Ok(history) => self.catalog.known().history = history,
            Err(e) => log::warn!("the history of the launcher is lost: {e}"),
        }
    }

    fn record(&mut self, key: &str) {
        let text = {
            let mut known = self.catalog.known();
            known.history.record(key, now());
            serde_json::to_vec_pretty(&known.history)
        };
        let saved = text
            .map_err(io::Error::from)
            .and_then(|text| files::write_atomically(&self.file, &text));
        if let Err(e) = saved {
            log::warn!("could not save the history of the launcher: {e}");
        }
    }
}
