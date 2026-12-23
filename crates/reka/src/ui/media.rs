//! What is playing, from the same source as the media overlay of Windows: any
//! application that supports it, browsers included.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::{Song, Timeline};
use reka_core::image::Image;
use windows::core::{Error, Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackInfo as PlaybackInfo,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Foundation::E_OUTOFMEMORY;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

use super::decode::decode;

/// Applications announce their changes, but not all of them do it well.
const SWEEP: Duration = Duration::from_secs(2);
/// Pictures often come after the title, and not always with an announcement. So after a
/// change, everything is read again for some time, and more often.
const SETTLING: Duration = Duration::from_secs(5);
const SETTLING_SWEEP: Duration = Duration::from_millis(400);
/// Larger files are not covers.
const LARGEST_COVER: u64 = 20 << 20;
/// Of the side of the picture, in pixels.
const COVER_SIDE: u32 = 400;

/// What is playing, with its picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    pub song: Song,
    pub cover: Option<Arc<Image>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// Whether someone is looking.
    Watch(bool),
    PlayPause,
    Next,
    Previous,
    /// In ticks.
    Seek(i64),
    Changed,
    /// Another song, or a more complete description of the same one.
    Described,
}

/// The time of the system clock, in the units of the players.
pub fn now() -> i64 {
    // SAFETY: no preconditions.
    let time = unsafe { GetSystemTimeAsFileTime() };
    i64::from(time.dwHighDateTime) << 32 | i64::from(time.dwLowDateTime)
}

/// Starts the thread, which reports every change to `publish`.
pub fn start(
    publish: impl Fn(Option<Playing>) + Send + 'static,
) -> std::io::Result<Sender<Message>> {
    let (sender, messages) = mpsc::channel();
    let notify = sender.clone();
    std::thread::Builder::new().name("media".into()).spawn(move || {
        // SAFETY: first COM call of this thread. Waiting for asynchronous operations
        // needs a multithreaded apartment.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut player = Player {
            notify,
            manager: None,
            session: None,
            listened: None,
            cover: None,
            changed: Instant::now(),
            failing: false,
        };
        let mut watching = false;
        loop {
            let message = if watching {
                messages.recv_timeout(if player.is_settling() { SETTLING_SWEEP } else { SWEEP })
            } else {
                messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            if message == Err(RecvTimeoutError::Disconnected) {
                return;
            }
            // Changes come in bursts: read once for all of them.
            for message in message.into_iter().chain(messages.try_iter()) {
                match message {
                    Message::Watch(on) => watching = on,
                    Message::Changed => {}
                    Message::Described => player.changed = Instant::now(),
                    command => player.control(command),
                }
            }
            publish(if watching { player.playing() } else { None });
        }
    })?;
    Ok(sender)
}

struct Player {
    notify: Sender<Message>,
    manager: Option<Manager>,
    /// The session shown, which the buttons control.
    session: Option<Session>,
    /// The one that tells us about its changes, and its application.
    listened: Option<(String, Session)>,
    /// The latest picture.
    cover: Option<Arc<Image>>,
    /// Last time that the song was not the same anymore.
    changed: Instant,
    /// To log errors once and not every two seconds.
    failing: bool,
}

impl Player {
    /// Whether the description of the song may still be incomplete.
    fn is_settling(&self) -> bool {
        self.changed.elapsed() < SETTLING
    }

    fn playing(&mut self) -> Option<Playing> {
        match self.read() {
            Ok(playing) => {
                self.failing = false;
                playing
            }
            Err(e) => {
                // The service may have restarted: start over next time.
                (self.manager, self.session, self.listened) = (None, None, None);
                if !std::mem::replace(&mut self.failing, true) {
                    log::info!("no media information: {e}");
                }
                None
            }
        }
    }

    fn read(&mut self) -> Result<Option<Playing>> {
        let manager = match &self.manager {
            Some(manager) => manager.clone(),
            None => {
                let manager = Manager::RequestAsync()?.join()?;
                let notify = self.notify.clone();
                manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = notify.send(Message::Changed);
                    Ok(())
                }))?;
                self.manager.insert(manager).clone()
            }
        };
        // Always the latest: an application that restarted has a new one.
        self.session = pick(&manager)?;
        let Some(session) = self.session.clone() else {
            self.listened = None;
            return Ok(None);
        };
        let app = text(session.SourceAppUserModelId()?);
        if self.listened.as_ref().is_none_or(|(known, _)| *known != app) {
            self.listen(&session)?;
            self.listened = Some((app, session.clone()));
            self.changed = Instant::now();
        }

        let properties = match session.TryGetMediaPropertiesAsync().and_then(|p| p.join()) {
            Ok(properties) => properties,
            // The application is just closing, or has not said anything yet.
            Err(e) => {
                log::debug!("no media properties: {e}");
                return Ok(None);
            }
        };
        if self.is_settling() || self.cover.is_none() {
            // No picture is reported as an error.
            let cover = properties.Thumbnail().and_then(|file| read_cover(&file));
            if let Err(e) = &cover {
                if e.code().is_err() {
                    log::debug!("no picture: {e}");
                }
            }
            self.cover = cover.ok();
        }
        let playback = session.GetPlaybackInfo()?;
        let controls = playback.Controls()?;
        let song = Song {
            title: text(properties.Title()?),
            artist: text(properties.Artist()?),
            album: text(properties.AlbumTitle()?),
            playing: playback.PlaybackStatus()? == PlaybackStatus::Playing,
            can_previous: controls.IsPreviousEnabled()?,
            can_next: controls.IsNextEnabled()?,
            can_seek: controls.IsPlaybackPositionEnabled()?,
            timeline: timeline(&session, &playback).ok(),
            cover: self.cover.as_ref().map(|cover| cover.id()),
        };
        Ok(Some(Playing { song, cover: self.cover.clone() }))
    }

    fn listen(&self, session: &Session) -> Result<()> {
        let notify = self.notify.clone();
        session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = notify.send(Message::Described);
            Ok(())
        }))?;
        let notify = self.notify.clone();
        session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = notify.send(Message::Changed);
            Ok(())
        }))?;
        let notify = self.notify.clone();
        session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = notify.send(Message::Changed);
            Ok(())
        }))?;
        Ok(())
    }

    /// Does not wait for the application: it announces the change by itself.
    fn control(&self, command: Message) {
        let Some(session) = &self.session else { return };
        let sent = match command {
            Message::PlayPause => session.TryTogglePlayPauseAsync(),
            Message::Next => session.TrySkipNextAsync(),
            Message::Previous => session.TrySkipPreviousAsync(),
            Message::Seek(to) => session.TryChangePlaybackPositionAsync(to),
            Message::Watch(_) | Message::Changed | Message::Described => return,
        };
        if let Err(e) = sent {
            log::warn!("the player refused {command:?}: {e}");
        }
    }
}

fn timeline(session: &Session, playback: &PlaybackInfo) -> Result<Timeline> {
    let timeline = session.GetTimelineProperties()?;
    let start = timeline.StartTime()?.duration;
    Ok(Timeline {
        position: timeline.Position()?.duration - start,
        length: timeline.EndTime()?.duration - start,
        at: timeline.LastUpdatedTime()?.universal_time,
        rate: playback.PlaybackRate().and_then(|rate| rate.Value()).unwrap_or(1.0),
    })
}

/// Reads the picture of a song. Those of videos have black bars or are wide: only the
/// middle is kept.
fn read_cover(file: &IRandomAccessStreamReference) -> Result<Arc<Image>> {
    let stream = file.OpenReadAsync()?.join()?;
    let size = stream.Size()?;
    if size > LARGEST_COVER {
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let read = reader.LoadAsync(size as u32)?.join()?;
    let mut bytes = vec![0; read as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(Arc::new(decode(&bytes, COVER_SIDE)?.square()))
}

fn text(s: HSTRING) -> String {
    String::from_utf16_lossy(&s)
}

/// The session that is playing, or else the one Windows considers current.
fn pick(manager: &Manager) -> Result<Option<Session>> {
    let is_playing = |session: &Session| {
        session.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()) == Ok(PlaybackStatus::Playing)
    };
    let current = match manager.GetCurrentSession() {
        Ok(session) => Some(session),
        // That is how a null result is reported.
        Err(e) if e.code().is_ok() => None,
        Err(e) => return Err(e),
    };
    if current.as_ref().is_some_and(is_playing) {
        return Ok(current);
    }
    Ok(manager.GetSessions()?.into_iter().find(is_playing).or(current))
}
