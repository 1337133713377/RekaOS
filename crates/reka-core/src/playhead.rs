//! The position in a song, while the mouse holds it.

use crate::bar::{Song, Timeline, TICKS_PER_SECOND};

/// How long the player has to go where it was asked to, in ticks.
const PATIENCE: i64 = 2 * TICKS_PER_SECOND;

#[derive(Clone, Debug, Default)]
pub struct Playhead {
    /// Where the mouse holds it.
    held: Option<i64>,
    sought: Option<Sought>,
    /// What the player last said.
    said: Option<Timeline>,
}

/// The position that was asked for, until the player says where it is.
#[derive(Clone, Copy, Debug)]
struct Sought {
    to: i64,
    at: i64,
    /// What it said before.
    before: Timeline,
}

impl Playhead {
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    pub fn hold(&mut self, position: Option<i64>) {
        self.held = position;
    }

    /// Lets go of it. Returns the position to ask for.
    pub fn release(&mut self, now: i64) -> Option<i64> {
        let to = self.held.take()?;
        self.sought = Some(Sought { to, at: now, before: self.said? });
        Some(to)
    }

    /// Replaces the position that the player said, with the one that is held or that was
    /// just asked for.
    pub fn adjust(&mut self, song: Option<&mut Song>, now: i64) {
        let Some(timeline) = song.and_then(|song| song.timeline.as_mut()) else {
            *self = Self::default();
            return;
        };
        let said = *timeline;
        self.said = Some(said);
        self.sought = self
            .sought
            .filter(|sought| sought.before == said && (0..PATIENCE).contains(&(now - sought.at)));
        if let Some(position) = self.held {
            *timeline = Timeline { position, at: now, ..said };
        } else if let Some(Sought { to, at, .. }) = self.sought {
            *timeline = Timeline { position: to, at, ..said };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = TICKS_PER_SECOND;

    /// The position that is shown, in seconds.
    fn shown(head: &mut Playhead, said: Timeline, now: i64) -> i64 {
        let timeline = Some(said);
        let mut song = Song { playing: true, can_seek: true, timeline, ..Song::default() };
        head.adjust(Some(&mut song), now * S);
        song.position(now * S).unwrap() / S
    }

    #[test]
    fn it_stays_under_the_mouse() {
        let said = Timeline { position: 60 * S, length: 240 * S, at: 0, rate: 1.0 };
        let mut head = Playhead::default();
        assert_eq!(shown(&mut head, said, 5), 65);
        assert_eq!(head.release(5 * S), None);
        // Time stops while it is held.
        head.hold(Some(120 * S));
        assert_eq!(shown(&mut head, said, 6), 120);
        head.hold(Some(180 * S));
        assert_eq!(shown(&mut head, said, 9), 180);
        // It goes on from there, before the player says so as well as after.
        assert_eq!(head.release(9 * S), Some(180 * S));
        assert!(!head.is_held());
        assert_eq!(shown(&mut head, said, 10), 181);
        let said = Timeline { position: 180 * S, at: 10 * S, ..said };
        assert_eq!(shown(&mut head, said, 11), 181);
        assert_eq!(shown(&mut head, said, 20), 190);
    }

    #[test]
    fn a_player_that_does_not_obey_is_right_in_the_end() {
        let said = Timeline { position: 60 * S, length: 240 * S, at: 0, rate: 1.0 };
        let mut head = Playhead::default();
        shown(&mut head, said, 1);
        head.hold(Some(120 * S));
        head.release(S);
        assert_eq!(shown(&mut head, said, 2), 121);
        assert_eq!(shown(&mut head, said, 3), 63);
        // And nothing is left once the music stops.
        head.hold(Some(120 * S));
        head.adjust(None, 4 * S);
        assert!(!head.is_held());
    }
}
