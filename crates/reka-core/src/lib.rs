//! Platform-independent core of Reka.
//!
//! Everything that decides *where windows go* lives here, with no dependency on
//! Win32, so it can be unit-tested and fuzzed on any machine. The `reka` crate
//! feeds OS events in and applies the resulting [`Placement`]s.

pub mod action;
pub mod anim;
pub mod apps;
pub mod bar;
pub mod calc;
pub mod calendar;
pub mod config;
pub mod controls;
pub mod dock;
pub mod field;
pub mod frame;
pub mod geometry;
pub mod glass;
pub mod icons;
pub mod image;
pub mod keys;
pub mod launcher;
pub mod launchpad;
pub mod layout;
pub mod menu;
pub mod menus;
pub mod mixer;
pub mod motion;
pub mod overview;
pub mod path;
pub mod playhead;
pub mod raster;
pub mod ring;
pub mod scenery;
pub mod sheet;
pub mod sketch;
pub mod spectrum;
pub mod symbols;
pub mod theme;
pub mod tints;
pub mod wallpaper;
pub mod wm;

pub use action::Action;
pub use config::Config;
pub use geometry::{Direction, Point, Rect, Size};
pub use layout::LayoutKind;
pub use wm::{Fullscreen, MonitorInfo, NewWindow, Placement, Visibility, WindowId, Wm};
