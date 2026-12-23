//! Key combinations, expressed with Windows virtual-key codes.
//!
//! Virtual keys follow the *active keyboard layout*: `A` is the key labelled A on
//! both QWERTY and AZERTY, and `1` is the first key of the number row on both.

use std::collections::HashMap;
use std::fmt;

use crate::action::Action;

pub type Binds = HashMap<KeyCombo, Action>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mods {
    pub logo: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
}

/// The modifier that `Mod` stands for in bindings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModKey {
    #[default]
    Super,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub mods: Mods,
    pub vk: u8,
}

/// Turns of the wheel look like keys to the bindings. Windows leaves these codes undefined.
pub const WHEEL_UP: u8 = 0x3A;
pub const WHEEL_DOWN: u8 = 0x3B;
pub const WHEEL_LEFT: u8 = 0x3C;
pub const WHEEL_RIGHT: u8 = 0x3D;

/// Punctuation names describe the US layout position reported by Windows.
const NAMED_KEYS: &[(&str, u8)] = &[
    ("MouseLeft", 0x01),
    ("MouseRight", 0x02),
    ("MouseMiddle", 0x04),
    ("MouseBack", 0x05),
    ("MouseForward", 0x06),
    ("WheelUp", WHEEL_UP),
    ("WheelDown", WHEEL_DOWN),
    ("WheelLeft", WHEEL_LEFT),
    ("WheelRight", WHEEL_RIGHT),
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Return", 0x0D),
    ("Enter", 0x0D),
    ("Pause", 0x13),
    ("Escape", 0x1B),
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2C),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Menu", 0x5D),
    ("NumpadMultiply", 0x6A),
    ("NumpadAdd", 0x6B),
    ("NumpadSubtract", 0x6D),
    ("NumpadDecimal", 0x6E),
    ("NumpadDivide", 0x6F),
    ("BrowserBack", 0xA6),
    ("BrowserForward", 0xA7),
    ("VolumeMute", 0xAD),
    ("VolumeDown", 0xAE),
    ("VolumeUp", 0xAF),
    ("MediaNext", 0xB0),
    ("MediaPrev", 0xB1),
    ("MediaStop", 0xB2),
    ("MediaPlayPause", 0xB3),
    ("Semicolon", 0xBA),
    ("Equal", 0xBB),
    ("Plus", 0xBB),
    ("Comma", 0xBC),
    ("Minus", 0xBD),
    ("Period", 0xBE),
    ("Slash", 0xBF),
    ("Grave", 0xC0),
    ("BracketLeft", 0xDB),
    ("Backslash", 0xDC),
    ("BracketRight", 0xDD),
    ("Quote", 0xDE),
    ("Oem8", 0xDF),
    ("Less", 0xE2),
];

fn parse_key(name: &str) -> Option<u8> {
    if let [c] = name.as_bytes() {
        // Letters and digits have their ASCII code as virtual key.
        return c.is_ascii_alphanumeric().then(|| c.to_ascii_uppercase());
    }
    if let Some((_, vk)) = NAMED_KEYS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Some(*vk);
    }
    let lower = name.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("vk:0x") {
        return u8::from_str_radix(hex, 16)
            .ok()
            .filter(|vk| !is_modifier(*vk) && *vk > 0x06 && *vk < 0xFF);
    }
    // Reject `F+1`, which `parse` would accept.
    let number =
        |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u8>().ok()).flatten();
    if let Some(n) = lower.strip_prefix("numpad").and_then(number) {
        return (n <= 9).then(|| 0x60 + n);
    }
    let n = lower.strip_prefix('f').and_then(number)?;
    (1..=24).contains(&n).then(|| 0x6F + n)
}

/// Shift, Ctrl, Alt and the Windows keys, in all their left/right variants.
pub const fn is_modifier(vk: u8) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// The buttons of the mouse have virtual keys too.
pub const fn is_mouse_button(vk: u8) -> bool {
    matches!(vk, 0x01 | 0x02 | 0x04..=0x06)
}

pub const fn is_wheel(vk: u8) -> bool {
    matches!(vk, WHEEL_UP..=WHEEL_RIGHT)
}

/// Keys that are safe to grab without a modifier because they never type anything.
const fn works_bare(vk: u8) -> bool {
    matches!(vk, 0x13 | 0x2C | 0x70..=0x87 | 0xA6..=0xB7)
}

impl Mods {
    /// Whether all of these are held, and maybe more.
    pub const fn contains(self, others: Self) -> bool {
        (self.logo || !others.logo)
            && (self.alt || !others.alt)
            && (self.ctrl || !others.ctrl)
            && (self.shift || !others.shift)
    }

    /// What is held after this key moved.
    pub const fn after(mut self, vk: u8, down: bool) -> Self {
        match vk {
            0x10 | 0xA0 | 0xA1 => self.shift = down,
            0x11 | 0xA2 | 0xA3 => self.ctrl = down,
            0x12 | 0xA4 | 0xA5 => self.alt = down,
            0x5B | 0x5C => self.logo = down,
            _ => {}
        }
        self
    }
}

impl KeyCombo {
    /// Done with the mouse, except for its modifiers.
    pub const fn is_mouse(&self) -> bool {
        is_mouse_button(self.vk) || is_wheel(self.vk)
    }

    pub fn parse(s: &str, mod_key: ModKey) -> Result<Self, String> {
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let key = parts.pop().unwrap_or_default();
        let mut mods = Mods::default();
        for part in parts {
            let flag = match part.to_ascii_lowercase().as_str() {
                "mod" => match mod_key {
                    ModKey::Super => &mut mods.logo,
                    ModKey::Alt => &mut mods.alt,
                },
                "super" | "win" => &mut mods.logo,
                "alt" => &mut mods.alt,
                "ctrl" | "control" => &mut mods.ctrl,
                "shift" => &mut mods.shift,
                _ => {
                    return Err(format!(
                        "unknown modifier `{part}` in `{s}` (use Mod, Super, Alt, Ctrl or Shift)"
                    ))
                }
            };
            if std::mem::replace(flag, true) {
                return Err(format!("modifier `{part}` appears twice in `{s}`"));
            }
        }
        let vk = parse_key(key).ok_or_else(|| format!("unknown key `{key}` in `{s}`"))?;
        let combo = Self { mods, vk };

        if !(mods.logo || mods.alt || mods.ctrl || works_bare(vk)) {
            let taken = if combo.is_mouse() { "applications" } else { "typing" };
            return Err(format!(
                "`{s}` would make that key unusable for {taken}: add Mod, Super, Alt or Ctrl"
            ));
        }
        let only_logo = Mods { logo: true, ..Mods::default() };
        if vk == b'L' && mods == only_logo {
            return Err(format!(
                "`{s}` cannot be bound: Windows reserves Win+L for locking the session"
            ));
        }
        if vk == 0x2E && mods.ctrl && mods.alt {
            return Err(format!("`{s}` cannot be bound: Windows reserves Ctrl+Alt+Delete"));
        }
        Ok(combo)
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.mods.logo, "Super+"),
            (self.mods.ctrl, "Ctrl+"),
            (self.mods.alt, "Alt+"),
            (self.mods.shift, "Shift+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        match self.vk {
            vk if vk.is_ascii_uppercase() || vk.is_ascii_digit() => write!(f, "{}", vk as char),
            vk @ 0x60..=0x69 => write!(f, "Numpad{}", vk - 0x60),
            vk @ 0x70..=0x87 => write!(f, "F{}", vk - 0x6F),
            vk => match NAMED_KEYS.iter().find(|(_, v)| *v == vk) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "vk:0x{vk:02X}"),
            },
        }
    }
}

/// What to do with a key event seen by the keyboard hook.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Let the system and applications have it.
    Pass,
    /// Hide it from everyone, and run the action if there is one.
    Swallow(Option<Action>),
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEvent {
    pub vk: u8,
    pub down: bool,
    /// Milliseconds, from a clock that may wrap around.
    pub time: u32,
    /// Modifiers held at that moment.
    pub mods: Mods,
    /// AltGr is held. Windows reports it as Ctrl+Alt, but it is used for typing.
    pub alt_gr: bool,
}

/// Longest time between two repeats of a held key. The initial delay is at most one
/// second; anything longer means that the release was missed, which happens when the
/// session gets locked for instance.
const MAX_REPEAT_MS: u32 = 1500;

/// Matches key events against bindings, one press at a time.
pub struct Grabber {
    /// Keys whose press was swallowed, with the time of their last event.
    held: [Option<u32>; 256],
}

impl Default for Grabber {
    fn default() -> Self {
        Self { held: [None; 256] }
    }
}

impl Grabber {
    /// `suspended` disables every binding but `toggle-binds`.
    pub fn on_key(&mut self, e: KeyEvent, binds: &Binds, suspended: bool) -> Verdict {
        if is_modifier(e.vk) {
            return Verdict::Pass;
        }
        let held = &mut self.held[usize::from(e.vk)];
        if !e.down {
            return match held.take() {
                Some(_) => Verdict::Swallow(None),
                None => Verdict::Pass,
            };
        }

        let repeated = held.is_some_and(|last| e.time.wrapping_sub(last) <= MAX_REPEAT_MS);
        let action = binds
            .get(&KeyCombo { mods: e.mods, vk: e.vk })
            .filter(|a| !e.alt_gr && (!suspended || **a == Action::ToggleBinds));
        if action.is_none() && !repeated {
            *held = None;
            return Verdict::Pass;
        }
        // A key that stays down after its modifiers are released keeps being
        // swallowed, or `Mod+Q` could type a series of `q`.
        *held = Some(e.time);
        Verdict::Swallow(action.filter(|a| !repeated || a.repeats()).cloned())
    }
}

/// Matches turns of the wheel against bindings.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wheel {
    vk: u8,
    /// Turned that way since the last action.
    amount: i32,
    /// When the last action ran.
    last: Option<u32>,
}

impl Wheel {
    /// What Windows reports for a notch. Touchpads and some mice send smaller steps.
    const NOTCH: i32 = 120;
    /// Least time between two actions. Wheels can spin much faster than anybody reads.
    const REST_MS: u32 = 80;

    /// `vk` is one of [`WHEEL_UP`] and others, and `amount` is positive.
    pub fn on_turn(
        &mut self,
        KeyCombo { mods, vk }: KeyCombo,
        amount: i32,
        time: u32,
        binds: &Binds,
        suspended: bool,
    ) -> Verdict {
        let action =
            binds.get(&KeyCombo { mods, vk }).filter(|a| !suspended || **a == Action::ToggleBinds);
        let Some(action) = action else {
            self.amount = 0;
            return Verdict::Pass;
        };
        if self.vk != vk {
            (self.vk, self.amount) = (vk, 0);
        }
        self.amount += amount;
        let rested = self.last.is_none_or(|last| time.wrapping_sub(last) >= Self::REST_MS);
        if self.amount < Self::NOTCH {
            return Verdict::Swallow(None);
        }
        self.amount = 0;
        if !rested {
            return Verdict::Swallow(None);
        }
        self.last = Some(time);
        Verdict::Swallow(Some(action.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Direction;

    const LOGO: Mods = Mods { logo: true, alt: false, ctrl: false, shift: false };

    fn event(vk: u8, down: bool, time: u32, mods: Mods) -> KeyEvent {
        KeyEvent { vk, down, time, mods, alt_gr: false }
    }

    fn test_binds() -> Binds {
        let bind = |s: &str, a| (KeyCombo::parse(s, ModKey::Super).unwrap(), a);
        HashMap::from([
            bind("Mod+Q", Action::CloseWindow),
            bind("Mod+Left", Action::Focus(Direction::Left)),
            bind("Mod+Escape", Action::ToggleBinds),
            bind("Ctrl+Alt+E", Action::Quit),
        ])
    }

    #[test]
    fn grabs_presses_and_their_release() {
        let (mut g, binds) = (Grabber::default(), test_binds());
        let mut on = |e| g.on_key(e, &binds, false);
        assert_eq!(on(event(b'Q', true, 0, Mods::default())), Verdict::Pass);
        assert_eq!(on(event(b'Q', false, 1, Mods::default())), Verdict::Pass);
        assert_eq!(on(event(0x5B, true, 2, Mods::default())), Verdict::Pass);
        assert_eq!(on(event(b'Q', true, 3, LOGO)), Verdict::Swallow(Some(Action::CloseWindow)));
        // Held down: not repeated, and nothing is typed once Super is released.
        assert_eq!(on(event(b'Q', true, 500, LOGO)), Verdict::Swallow(None));
        assert_eq!(on(event(b'Q', true, 530, Mods::default())), Verdict::Swallow(None));
        assert_eq!(on(event(b'Q', false, 540, Mods::default())), Verdict::Swallow(None));
        assert_eq!(on(event(b'Q', true, 550, Mods::default())), Verdict::Pass);
        // Modifiers must match exactly.
        let shifted = Mods { shift: true, ..LOGO };
        assert_eq!(on(event(b'Q', true, 560, shifted)), Verdict::Pass);
    }

    #[test]
    fn repeats_navigation_only() {
        let (mut g, binds) = (Grabber::default(), test_binds());
        let left = Verdict::Swallow(Some(Action::Focus(Direction::Left)));
        for time in [0, 500, 530] {
            assert_eq!(g.on_key(event(0x25, true, time, LOGO), &binds, false), left);
        }
    }

    #[test]
    fn recovers_from_a_missed_release() {
        let (mut g, binds) = (Grabber::default(), test_binds());
        let close = Verdict::Swallow(Some(Action::CloseWindow));
        // The clock wraps around between the two presses.
        let before = u32::MAX - 10;
        assert_eq!(g.on_key(event(b'Q', true, before, LOGO), &binds, false), close);
        assert_eq!(g.on_key(event(b'Q', true, 5000, LOGO), &binds, false), close);
        let later = event(b'Q', true, 9000, Mods::default());
        assert_eq!(g.on_key(later, &binds, false), Verdict::Pass);
    }

    #[test]
    fn alt_gr_is_for_typing() {
        let (mut g, binds) = (Grabber::default(), test_binds());
        let mods = Mods { ctrl: true, alt: true, ..Mods::default() };
        let euro = KeyEvent { alt_gr: true, ..event(b'E', true, 0, mods) };
        assert_eq!(g.on_key(euro, &binds, false), Verdict::Pass);
        let quit = event(b'E', true, 10, mods);
        assert_eq!(g.on_key(quit, &binds, false), Verdict::Swallow(Some(Action::Quit)));
    }

    #[test]
    fn suspended_keeps_a_way_back() {
        let (mut g, binds) = (Grabber::default(), test_binds());
        assert_eq!(g.on_key(event(b'Q', true, 0, LOGO), &binds, true), Verdict::Pass);
        let toggle = Verdict::Swallow(Some(Action::ToggleBinds));
        assert_eq!(g.on_key(event(0x1B, true, 1, LOGO), &binds, true), toggle);
    }

    #[test]
    fn wheels_turn_by_notches() {
        let combo = |s: &str| KeyCombo::parse(s, ModKey::Super).unwrap();
        let next = || Action::FocusWorkspaceNext;
        let binds = HashMap::from([(combo("Mod+WheelDown"), next())]);
        let mut wheel = Wheel::default();
        let mut turn = |keys: &str, amount: i32, time: u32| {
            wheel.on_turn(combo(keys), amount, time, &binds, false)
        };
        let nothing = Verdict::Swallow(None);
        assert_eq!(turn("Mod+WheelDown", 120, 0), Verdict::Swallow(Some(next())));
        // Too soon.
        assert_eq!(turn("Mod+WheelDown", 120, 10), nothing);
        // Small steps add up.
        assert_eq!(turn("Mod+WheelDown", 70, 200), nothing);
        assert_eq!(turn("Mod+WheelDown", 70, 210), Verdict::Swallow(Some(next())));
        assert_eq!(turn("Mod+WheelDown", 70, 400), nothing);
        // The other way is not bound: leave it to applications, and start again.
        assert_eq!(turn("Mod+WheelUp", 120, 410), Verdict::Pass);
        assert_eq!(turn("Mod+WheelDown", 70, 420), nothing);
        assert_eq!(turn("Mod+Shift+WheelDown", 120, 600), Verdict::Pass);
    }

    #[test]
    fn modifiers_held() {
        let none = Mods::default();
        assert_eq!(none.after(0x5B, true), LOGO);
        assert_eq!(LOGO.after(0x5B, false), none);
        assert_eq!(LOGO.after(b'A', true), LOGO);
        let both = LOGO.after(0xA1, true);
        assert!(both.shift && both.contains(LOGO) && !LOGO.contains(both));
        assert!(none.contains(none) && !none.contains(LOGO));
    }

    fn parse(s: &str) -> Result<KeyCombo, String> {
        KeyCombo::parse(s, ModKey::Super)
    }

    #[test]
    fn parses_combos() {
        let c = parse("Mod+Shift+q").unwrap();
        assert_eq!(c.vk, b'Q');
        assert_eq!(c.mods, Mods { logo: true, shift: true, ..Mods::default() });
        assert_eq!(parse("ctrl + ALT + f12").unwrap().vk, 0x7B);
        assert_eq!(parse("Mod+Numpad5").unwrap().vk, 0x65);
        assert_eq!(parse("Mod+vk:0xDF").unwrap().vk, 0xDF);
        assert_eq!(parse("F24").unwrap().vk, 0x87);
        assert!(parse("Mod+MouseLeft").unwrap().is_mouse());
        assert!(parse("Mod+WheelUp").unwrap().is_mouse());
        let alt = KeyCombo::parse("Mod+1", ModKey::Alt).unwrap();
        assert!(alt.mods.alt && !alt.mods.logo);
    }

    #[test]
    fn rejects_bad_combos() {
        for bad in [
            "",
            "Mod+",
            "Mod",
            "+A",
            "Mod+Mod+A",
            "Mod+Super+A",
            "Hyper+A",
            "Mod+F25",
            "Mod+F0",
            "Mod+F+1",
            "Mod+Numpad10",
            "Mod+é",
            "A",
            "Shift+A",
            "Return",
            "MouseMiddle",
            "Shift+WheelUp",
            "Mod+vk:0x5B",
            "Mod+vk:0x01",
            "Mod+L",
            "Ctrl+Alt+Delete",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(parse("Mod+Shift+L").is_ok());
        assert!(KeyCombo::parse("Mod+L", ModKey::Alt).is_ok());
    }

    #[test]
    fn display_round_trips() {
        for vk in 0..=0xFFu8 {
            let combo = KeyCombo { mods: Mods { logo: true, shift: true, ..Mods::default() }, vk };
            if let Ok(parsed) = parse(&combo.to_string()) {
                assert_eq!(parsed, combo);
            } else {
                assert!(is_modifier(vk) || vk <= 0x06 || vk == 0xFF, "{combo}");
            }
        }
    }
}
