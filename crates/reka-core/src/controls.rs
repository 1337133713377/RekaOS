//! What the control center shows and changes, besides sound and music.

use std::time::{Duration, Instant};

use crate::bar::Network;

/// `None` stands for what the computer does not have, or does not let anyone change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub network: Option<Network>,
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    /// Of the screen, in percents.
    pub brightness: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Radio {
    Wifi,
    Bluetooth,
}

/// Something to change there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Radio(Radio, bool),
    Brightness(u8),
}

impl Controls {
    pub fn radio(&self, radio: Radio) -> Option<bool> {
        match radio {
            Radio::Wifi => self.wifi,
            Radio::Bluetooth => self.bluetooth,
        }
    }

    /// Once this is done. Nothing appears that was not there.
    pub fn after(mut self, change: Change) -> Self {
        let (place, on) = match change {
            Change::Radio(Radio::Wifi, on) => (&mut self.wifi, on),
            Change::Radio(Radio::Bluetooth, on) => (&mut self.bluetooth, on),
            Change::Brightness(percent) => {
                self.brightness = self.brightness.map(|_| percent.min(100));
                return self;
            }
        };
        *place = place.map(|_| on);
        self
    }

    /// Whether there are radios, and all of them are off.
    pub fn is_silent(&self) -> Option<bool> {
        let radios: Vec<bool> = self.wifi.into_iter().chain(self.bluetooth).collect();
        (!radios.is_empty()).then(|| radios.iter().all(|on| !on))
    }
}

/// What the state will be once the system has done what was asked: it takes its time, and what
/// the mouse holds must not come back meanwhile.
#[derive(Clone, Debug, Default)]
pub struct Expected {
    known: Controls,
    asked: Vec<(Change, Instant)>,
}

/// How long the system may take.
const PATIENCE: Duration = Duration::from_secs(3);

impl Expected {
    pub fn update(&mut self, known: Controls) {
        self.known = known;
    }

    pub fn ask(&mut self, change: Change, now: Instant) {
        let is_same = |other: &Change| match (change, other) {
            (Change::Radio(a, _), Change::Radio(b, _)) => a == *b,
            (Change::Brightness(_), Change::Brightness(_)) => true,
            _ => false,
        };
        self.asked.retain(|(other, _)| !is_same(other));
        self.asked.push((change, now + PATIENCE));
    }

    pub fn state(&mut self, now: Instant) -> Controls {
        let known = self.known;
        // Forgotten as soon as it is true.
        self.asked.retain(|(change, until)| now < *until && known.after(*change) != known);
        self.asked.iter().fold(known, |state, (change, _)| state.after(*change))
    }
}

/// The volume after a key: there are sixteen steps, as the ones of the display.
pub fn step_volume(percent: u8, up: bool) -> u8 {
    const STEP: f64 = 100.0 / 16.0;
    /// Percents are rounded: this close, it is on a step.
    const NEAR: f64 = 0.1;
    let at = f64::from(percent.min(100)) / STEP;
    // From where it is to the next one, even if it is between two of them.
    let next = if up { (at + NEAR).floor() + 1.0 } else { (at - NEAR).ceil() - 1.0 };
    (next.clamp(0.0, 16.0) * STEP).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_goes_step_by_step() {
        let mut percent = 0;
        let mut seen = vec![0];
        while percent < 100 && seen.len() < 30 {
            percent = step_volume(percent, true);
            seen.push(percent);
        }
        assert_eq!(seen.len(), 17, "{seen:?}");
        for expected in seen.iter().rev() {
            assert_eq!(percent, *expected);
            percent = step_volume(percent, false);
        }
        assert_eq!((step_volume(100, true), step_volume(0, false)), (100, 0));
        assert_eq!((step_volume(50, true), step_volume(50, false)), (56, 44));
        assert_eq!((step_volume(52, true), step_volume(52, false)), (56, 50));
        assert_eq!(step_volume(255, false), 94);
    }

    #[test]
    fn nothing_appears() {
        let desktop = Controls::default();
        assert_eq!(desktop.after(Change::Radio(Radio::Wifi, true)), desktop);
        assert_eq!(desktop.after(Change::Brightness(30)), desktop);
        assert_eq!(desktop.is_silent(), None);
        let laptop =
            Controls { wifi: Some(true), bluetooth: Some(false), brightness: Some(80), ..desktop };
        assert_eq!(laptop.is_silent(), Some(false));
        let quiet = laptop.after(Change::Radio(Radio::Wifi, false));
        assert_eq!((quiet.wifi, quiet.is_silent()), (Some(false), Some(true)));
        assert_eq!(laptop.after(Change::Brightness(200)).brightness, Some(100));
    }

    #[test]
    fn what_is_asked_is_shown_at_once() {
        let now = Instant::now();
        let known = Controls { wifi: Some(true), brightness: Some(50), ..Controls::default() };
        let mut expected = Expected::default();
        expected.update(known);
        assert_eq!(expected.state(now), known);
        expected.ask(Change::Radio(Radio::Wifi, false), now);
        expected.ask(Change::Brightness(20), now);
        expected.ask(Change::Brightness(30), now);
        let state = expected.state(now);
        assert_eq!((state.wifi, state.brightness), (Some(false), Some(30)));
        // Done: what happens next comes from the system.
        expected.update(Controls { wifi: Some(false), brightness: Some(30), ..known });
        expected.state(now);
        expected.update(known);
        assert_eq!(expected.state(now), known);
        // It never happens.
        expected.ask(Change::Brightness(20), now);
        assert_eq!(expected.state(now + PATIENCE).brightness, Some(50));
    }
}
