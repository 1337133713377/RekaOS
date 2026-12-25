//! Processor, memory, disk, network, volume, battery and clock.

use std::mem::size_of;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::bar::{BarOptions, Battery, Disk, Module, Network, Status, Traffic, Volume};
use reka_core::controls::step_volume;
use reka_core::launcher::Launch;
use reka_core::mixer::{Mixer, Target};
use reka_core::Config;
use windows::core::{HSTRING, PCWSTR};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{
    GetDateFormatEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, TIME_FORMAT_FLAGS,
};
use windows::Win32::NetworkManagement::IpHelper::{
    GetBestInterface, GetBestInterfaceEx, GetIfEntry2, MIB_IF_ROW2,
};
use windows::Win32::Networking::WinSock::{AF_INET6, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN6};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};

use super::audio::{self, Audio, Names};

#[derive(Clone, Debug)]
pub enum Message {
    /// What to show, or nothing at all.
    Watch(Option<Arc<Config>>),
    /// Whether to tell what the mixer shows.
    WatchMixer(bool),
    ToggleMute,
    /// In percentage points.
    ChangeVolume(i8),
    /// From the keys of the volume: a step up or down, or the mute one. The answer is shown.
    PressVolume(Option<bool>),
    SetVolume(Target, Volume),
    SetOutput(Arc<str>),
    VolumeChanged,
}

/// How often the mixer is read while it is open: applications do not say when they start or
/// stop making sound.
const MIXER_PERIOD: Duration = Duration::from_millis(250);

/// Starts the thread, which reports the state to `publish`, at least once per second, and the
/// mixer to `publish_mixer`.
pub fn start(
    publish: impl Fn(Status) + Send + 'static,
    publish_mixer: impl Fn(Option<Mixer>) + Send + 'static,
    show_volume: impl Fn(Volume) + Send + 'static,
) -> std::io::Result<Sender<Message>> {
    let (sender, messages) = mpsc::channel();
    let notify = sender.clone();
    std::thread::Builder::new().name("status".into()).spawn(move || {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut probe = Probe {
            notify,
            audio: None,
            names: Names::default(),
            times: None,
            counters: None,
            ticks: 0,
        };
        let mut config: Option<Arc<Config>> = None;
        let mut has_mixer = false;
        let mut status = Status::default();
        let mut second = None;
        loop {
            let message = match (&config, has_mixer) {
                (Some(_), false) => messages.recv_timeout(until_next_second()),
                (_, true) => messages.recv_timeout(until_next_second().min(MIXER_PERIOD)),
                (None, false) => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            if matches!(message, Err(RecvTimeoutError::Disconnected)) {
                return;
            }
            for message in message.into_iter().chain(messages.try_iter()) {
                match message {
                    Message::Watch(new) => {
                        config = new;
                        probe.ticks = 0;
                        // What takes time to measure stays there meanwhile.
                        let Status { cpu, traffic, .. } = status;
                        status = Status { cpu, traffic, ..Status::default() };
                    }
                    Message::WatchMixer(on) => {
                        has_mixer = on;
                        publish_mixer(None);
                    }
                    Message::ToggleMute => probe.control(Audio::toggle_mute),
                    Message::ChangeVolume(by) => probe.control(|audio| audio.change(by)),
                    Message::PressVolume(key) => {
                        if let Some(volume) = probe.press_volume(key) {
                            show_volume(volume);
                        }
                    }
                    Message::SetVolume(target, volume) => {
                        probe.control(|audio| audio.set(&target, volume));
                    }
                    Message::SetOutput(id) => probe.set_output(&id),
                    Message::VolumeChanged => {}
                }
            }
            // Messages may come all the time.
            let now = now().wSecond;
            let tick = second.replace(now) != Some(now);
            if let Some(config) = &config {
                probe.read(&mut status, &config.bar, tick);
                publish(status.clone());
            }
            if has_mixer {
                publish_mixer(Some(probe.mixer()));
            }
        }
    })?;
    Ok(sender)
}

fn now() -> SYSTEMTIME {
    // SAFETY: no preconditions.
    unsafe { GetLocalTime() }
}

/// So that the clock changes on time.
fn until_next_second() -> Duration {
    Duration::from_millis(1005 - u64::from(now().wMilliseconds.min(999)))
}

struct Probe {
    notify: Sender<Message>,
    audio: Option<Audio>,
    names: Names,
    times: Option<Times>,
    counters: Option<Counters>,
    /// Seconds since the options changed. Slow things are read less often.
    ticks: u32,
}

impl Probe {
    fn read(&mut self, status: &mut Status, options: &BarOptions, tick: bool) {
        let ticks = self.ticks;
        // Everything the first time.
        let every = |seconds: u32| ticks == 0 || (tick && ticks % seconds == 0);
        if every(4) {
            status.trash = trash();
        }
        for module in options.modules() {
            match module {
                Module::Clock => status.clock = clock(options),
                Module::Volume => status.volume = self.volume(every(2)),
                Module::Cpu if every(2) => status.cpu = self.cpu().or(status.cpu),
                Module::Memory if every(2) => status.memory = memory(),
                Module::Battery if every(5) => status.battery = battery(),
                Module::Network if every(5) => status.network = network(),
                Module::Traffic if every(2) => status.traffic = self.traffic(status.traffic),
                Module::Disk if every(10) => status.disk = disk(&options.disk),
                _ => {}
            }
        }
        if tick || ticks == 0 {
            self.ticks = ticks.wrapping_add(1).max(1);
        }
    }

    fn cpu(&mut self) -> Option<u8> {
        let now = Times::now()?;
        let before = self.times.replace(now)?;
        let total = now.total.checked_sub(before.total).filter(|t| *t > 0)?;
        let idle = now.idle.saturating_sub(before.idle).min(total);
        Some(((total - idle) * 100 / total) as u8)
    }

    /// How much goes through the network, or what was known until there are two measures to
    /// compare.
    fn traffic(&mut self, known: Option<Traffic>) -> Option<Traffic> {
        let before = std::mem::replace(&mut self.counters, Counters::now());
        // Nothing when there is no network.
        let (now, before) = (self.counters?, before);
        let Some(before) = before.filter(|before| before.interface == now.interface) else {
            return known;
        };
        let seconds = now.at.duration_since(before.at).as_secs_f64();
        if seconds < 0.5 {
            return known;
        }
        let rate = |before: u64, now: u64| (now.saturating_sub(before) as f64 / seconds) as u64;
        Some(Traffic { down: rate(before.down, now.down), up: rate(before.up, now.up) })
    }

    fn volume(&mut self, check_device: bool) -> Option<Volume> {
        if check_device || self.audio.is_none() {
            self.open_audio();
        }
        let volume = self.audio.as_ref()?.read();
        // The output went away for a moment, or the service that manages sound did: what was
        // opened before is of no use, even if the output is still the same.
        if let Err(e) = &volume {
            log::debug!("the output does not answer: {e}");
            self.audio = None;
        }
        volume.ok()
    }

    /// Returns what the volume becomes.
    fn press_volume(&mut self, key: Option<bool>) -> Option<Volume> {
        let before = self.volume(true)?;
        let after = match key {
            None => Volume { muted: !before.muted, ..before },
            // The sound comes back, as one expects.
            Some(up) => Volume { percent: step_volume(before.percent, up), muted: false },
        };
        self.control(|audio| audio.set(&Target::Master, after));
        self.volume(false)
    }

    fn open_audio(&mut self) {
        let notify = self.notify.clone();
        let changed = move || {
            let _ = notify.send(Message::VolumeChanged);
        };
        // There may be no sound card, or everything may be unplugged.
        self.audio = Audio::current(self.audio.take(), changed)
            .inspect_err(|e| log::debug!("no volume: {e}"))
            .ok();
    }

    fn mixer(&mut self) -> Mixer {
        self.volume(true);
        self.audio.as_ref().map(|audio| audio.mixer(&mut self.names)).unwrap_or_default()
    }

    fn control(&mut self, change: impl Fn(&Audio) -> windows::core::Result<()>) {
        if let Some(Err(e)) = self.audio.as_ref().map(change) {
            log::warn!("could not change the volume: {e}");
            self.audio = None;
        }
    }

    fn set_output(&mut self, id: &str) {
        if let Err(e) = audio::set_output(id) {
            log::warn!("could not change the output: {e}");
            // It can still be done there.
            crate::send(crate::Event::Launch(Launch::command("ms-settings:sound")));
        }
        self.open_audio();
    }
}

// ----- Clock -----

fn clock(options: &BarOptions) -> String {
    let now = now();
    let mut parts = Vec::new();
    if !options.date_format.is_empty() {
        let mut buffer = [0u16; 256];
        // SAFETY: the format is null-terminated and the buffer size is passed along.
        // A null locale is the one of the user.
        let length = unsafe {
            GetDateFormatEx(
                PCWSTR::null(),
                ENUM_DATE_FORMATS_FLAGS(0),
                Some(&now),
                &HSTRING::from(&options.date_format),
                Some(&mut buffer),
                PCWSTR::null(),
            )
        };
        // Some languages do not write it with a capital letter.
        let date = text(&buffer, length);
        let mut letters = date.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        parts.push(first.chain(letters).collect());
    }
    if !options.time_format.is_empty() {
        let mut buffer = [0u16; 256];
        // SAFETY: same as above.
        let length = unsafe {
            GetTimeFormatEx(
                PCWSTR::null(),
                TIME_FORMAT_FLAGS(0),
                Some(&now),
                &HSTRING::from(&options.time_format),
                Some(&mut buffer),
            )
        };
        parts.push(text(&buffer, length));
    }
    parts.join("  ")
}

/// `length` counts the final null character, and is zero on error.
fn text(buffer: &[u16], length: i32) -> String {
    String::from_utf16_lossy(&buffer[..usize::try_from(length - 1).unwrap_or(0)])
}

// ----- Processor and memory -----

#[derive(Clone, Copy)]
struct Times {
    idle: u64,
    total: u64,
}

impl Times {
    fn now() -> Option<Self> {
        let (mut idle, mut kernel, mut user) = <(FILETIME, FILETIME, FILETIME)>::default();
        // SAFETY: every output is writable.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        let value = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        // Idle time counts as kernel time.
        Some(Self { idle: value(idle), total: value(kernel) + value(user) })
    }
}

fn memory() -> Option<u8> {
    let mut status =
        MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `status` is writable and its size is set.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.dwMemoryLoad.min(100) as u8)
}

/// Free for the user, who may not have all of it.
fn disk(drive: &str) -> Option<Disk> {
    let (mut free, mut total) = (0, 0);
    let path = HSTRING::from(format!("{drive}\\"));
    // SAFETY: the outputs are writable.
    unsafe { GetDiskFreeSpaceExW(&path, Some(&mut free), Some(&mut total), None) }.ok()?;
    Some(Disk { free, total })
}

/// Whether something is in the recycle bin, of any drive.
fn trash() -> Option<bool> {
    let mut info =
        SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: `info` is writable and its size is set.
    unsafe { SHQueryRecycleBinW(None, &mut info) }.ok()?;
    let count = info.i64NumItems;
    Some(count > 0)
}

// ----- Battery and network -----

fn battery() -> Option<Battery> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is writable.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    const NO_BATTERY: u8 = 128;
    // 255 means unknown, for both.
    if status.BatteryFlag & NO_BATTERY != 0 || status.BatteryLifePercent > 100 {
        return None;
    }
    Some(Battery { percent: status.BatteryLifePercent, plugged: status.ACLineStatus == 1 })
}

pub(super) fn network() -> Option<Network> {
    let profile = match NetworkInformation::GetInternetConnectionProfile() {
        Ok(profile) => profile,
        // That is how a null result is reported.
        Err(e) if e.code().is_ok() => return Some(Network::Offline),
        Err(e) => {
            log::debug!("no network information: {e}");
            return None;
        }
    };
    Some(if profile.IsWlanConnectionProfile().unwrap_or(false) {
        let bars = profile.GetSignalBars().and_then(|bars| bars.Value());
        Network::Wifi(bars.unwrap_or(5))
    } else if profile.IsWwanConnectionProfile().unwrap_or(false) {
        Network::Cellular
    } else {
        Network::Ethernet
    })
}

/// What went through an interface since it is there, in bytes.
#[derive(Clone, Copy)]
struct Counters {
    interface: u32,
    at: Instant,
    down: u64,
    up: u64,
}

impl Counters {
    /// Of the interface that leads to the Internet. Nothing is sent to know which one it is.
    fn now() -> Option<Self> {
        // Any public address.
        const SOMEWHERE: u32 = u32::from_ne_bytes([1, 1, 1, 1]);
        const SOMEWHERE_ELSE: [u8; 16] =
            [0x26, 0x06, 0x47, 0, 0x47, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x11];
        let mut row = MIB_IF_ROW2::default();
        // SAFETY: the output is writable, and the address is one of the kinds that this
        // function knows. The row says which interface it is about.
        unsafe {
            if GetBestInterface(SOMEWHERE, &mut row.InterfaceIndex) != 0 {
                let address = SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_addr: IN6_ADDR { u: IN6_ADDR_0 { Byte: SOMEWHERE_ELSE } },
                    ..Default::default()
                };
                if GetBestInterfaceEx((&raw const address).cast(), &mut row.InterfaceIndex) != 0 {
                    return None;
                }
            }
            if GetIfEntry2(&mut row).is_err() {
                return None;
            }
        }
        let interface = row.InterfaceIndex;
        Some(Self { interface, at: Instant::now(), down: row.InOctets, up: row.OutOctets })
    }
}
