//! What is playing, from the same source as the media overlay of Windows: any
//! application that supports it, browsers included.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use reka_core::bar::Song;
use windows::core::{Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// Applications announce their changes, but not all of them do it well.
const SWEEP: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// Whether someone is looking.
    Watch(bool),
    PlayPause,
    Next,
    Previous,
    Changed,
}

/// Starts the thread, which reports every change to `publish`.
pub fn start(publish: impl Fn(Option<Song>) + Send + 'static) -> std::io::Result<Sender<Message>> {
    let (sender, messages) = mpsc::channel();
    let notify = sender.clone();
    std::thread::Builder::new().name("media".into()).spawn(move || {
        // SAFETY: first COM call of this thread. Waiting for asynchronous operations
        // needs a multithreaded apartment.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut player =
            Player { notify, manager: None, session: None, listened: None, failing: false };
        let mut watching = false;
        loop {
            let message = if watching {
                messages.recv_timeout(SWEEP)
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
                    command => player.control(command),
                }
            }
            publish(if watching { player.song() } else { None });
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
    /// To log errors once and not every two seconds.
    failing: bool,
}

impl Player {
    fn song(&mut self) -> Option<Song> {
        match self.read() {
            Ok(song) => {
                self.failing = false;
                song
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

    fn read(&mut self) -> Result<Option<Song>> {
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
        }

        let properties = match session.TryGetMediaPropertiesAsync().and_then(|p| p.join()) {
            Ok(properties) => properties,
            // The application is just closing, or has not said anything yet.
            Err(e) => {
                log::debug!("no media properties: {e}");
                return Ok(None);
            }
        };
        let playback = session.GetPlaybackInfo()?;
        let controls = playback.Controls()?;
        Ok(Some(Song {
            title: text(properties.Title()?),
            artist: text(properties.Artist()?),
            playing: playback.PlaybackStatus()? == PlaybackStatus::Playing,
            can_previous: controls.IsPreviousEnabled()?,
            can_next: controls.IsNextEnabled()?,
        }))
    }

    fn listen(&self, session: &Session) -> Result<()> {
        let notify = self.notify.clone();
        session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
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
            Message::Watch(_) | Message::Changed => return,
        };
        if let Err(e) = sent {
            log::warn!("the player refused {command:?}: {e}");
        }
    }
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
