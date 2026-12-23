//! Platform-independent core of Reka.
//!
//! Everything that decides *where windows go* lives here, with no dependency on
//! Win32, so it can be unit-tested and fuzzed on any machine. The `reka` crate
//! feeds OS events in and applies the resulting [`Placement`]s.

pub mod action;
pub mod anim;
pub mod bar;
pub mod calc;
pub mod calendar;
pub mod config;
pub mod field;
pub mod geometry;
pub mod image;
pub mod keys;
pub mod launcher;
pub mod layout;
pub mod mixer;
pub mod overview;
pub mod playhead;
pub mod ring;
pub mod sheet;
pub mod spectrum;
pub mod theme;
pub mod tints;
pub mod wm;

pub use action::Action;
pub use config::Config;
pub use geometry::{Direction, Point, Rect, Size};
pub use layout::LayoutKind;
pub use wm::{Fullscreen, MonitorInfo, NewWindow, Placement, Visibility, WindowId, Wm};
