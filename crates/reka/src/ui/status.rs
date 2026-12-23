//! Processor, memory, network, volume, battery and clock.

use std::mem::size_of;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use reka_core::bar::{BarOptions, Battery, Module, Network, Status, Volume};
use reka_core::Config;
use windows::core::{implement, Result, HSTRING, PCWSTR};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{
    GetDateFormatEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, TIME_FORMAT_FLAGS,
};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDIO_VOLUME_NOTIFICATION_DATA,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Clone, Debug)]
pub enum Message {
    /// What to show, or nothing at all.
    Watch(Option<Arc<Config>>),
    ToggleMute,
    /// In percentage points.
    ChangeVolume(i8),
    VolumeChanged,
}

/// Starts the thread, which reports the state to `publish`, at least once per second.
pub fn start(publish: impl Fn(Status) + Send + 'static) -> std::io::Result<Sender<Message>> {
    let (sender, messages) = mpsc::channel();
    let notify = sender.clone();
    std::thread::Builder::new().name("status".into()).spawn(move || {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut probe = Probe { notify, audio: None, times: None, ticks: 0 };
        let mut config: Option<Arc<Config>> = None;
        let mut status = Status::default();
        loop {
            let message = match &config {
                Some(_) => messages.recv_timeout(until_next_second()),
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            if matches!(message, Err(RecvTimeoutError::Disconnected)) {
                return;
            }
            let tick = message.is_err();
            for message in message.into_iter().chain(messages.try_iter()) {
                match message {
                    Message::Watch(new) => {
                        config = new;
                        probe.ticks = 0;
                        status = Status::default();
                    }
                    Message::ToggleMute => probe.control(|audio| audio.toggle_mute()),
                    Message::ChangeVolume(by) => probe.control(|audio| audio.change(by)),
                    Message::VolumeChanged => {}
                }
            }
            if let Some(config) = &config {
                probe.read(&mut status, &config.bar, tick);
                publish(status.clone());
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
    times: Option<Times>,
    /// Seconds since the options changed. Slow things are read less often.
    ticks: u32,
}

impl Probe {
    fn read(&mut self, status: &mut Status, options: &BarOptions, tick: bool) {
        let ticks = self.ticks;
        // Everything the first time.
        let every = |seconds: u32| ticks == 0 || (tick && ticks % seconds == 0);
        for module in options.modules() {
            match module {
                Module::Clock => status.clock = clock(options),
                Module::Volume => status.volume = self.volume(every(2)),
                Module::Cpu if every(2) => status.cpu = self.cpu().or(status.cpu),
                Module::Memory if every(2) => status.memory = memory(),
                Module::Battery if every(5) => status.battery = battery(),
                Module::Network if every(5) => status.network = network(),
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

    fn volume(&mut self, check_device: bool) -> Option<Volume> {
        if check_device || self.audio.is_none() {
            let known = self.audio.as_ref().map(|a| a.id.as_str());
            match default_device() {
                Ok((id, _)) if Some(id.as_str()) == known => {}
                Ok((id, device)) => {
                    self.audio = Audio::open(id, &device, self.notify.clone())
                        .inspect_err(|e| log::debug!("no volume: {e}"))
                        .ok();
                }
                // No sound card, or everything unplugged.
                Err(_) => self.audio = None,
            }
        }
        self.audio.as_ref()?.read().ok()
    }

    fn control(&mut self, change: impl Fn(&Audio) -> Result<()>) {
        if let Some(Err(e)) = self.audio.as_ref().map(change) {
            log::warn!("could not change the volume: {e}");
            self.audio = None;
        }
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
        parts.push(text(&buffer, length));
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

fn network() -> Option<Network> {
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

// ----- Volume -----

fn default_device() -> Result<(String, IMMDevice)> {
    // SAFETY: COM is initialized on this thread. The identifier is a string that we
    // must free, after its last use.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let id = device.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0.cast()));
        Ok((text, device))
    }
}

struct Audio {
    id: String,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Audio {
    fn open(id: String, device: &IMMDevice, notify: Sender<Message>) -> Result<Self> {
        let callback = OnVolume(notify).into();
        // SAFETY: no parameters needed. The callback is unregistered on drop.
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            volume.RegisterControlChangeNotify(&callback)?;
            Ok(Self { id, volume, callback })
        }
    }

    fn read(&self) -> Result<Volume> {
        // SAFETY: no preconditions.
        let (level, muted) =
            unsafe { (self.volume.GetMasterVolumeLevelScalar()?, self.volume.GetMute()?) };
        let percent = (level * 100.0).round().clamp(0.0, 100.0) as u8;
        Ok(Volume { percent, muted: muted.as_bool() })
    }

    fn toggle_mute(&self) -> Result<()> {
        let muted = self.read()?.muted;
        // SAFETY: the context may be null.
        unsafe { self.volume.SetMute(!muted, std::ptr::null()) }
    }

    fn change(&self, by: i8) -> Result<()> {
        let Volume { percent, muted } = self.read()?;
        let level = (i16::from(percent) + i16::from(by)).clamp(0, 100);
        // SAFETY: the context may be null.
        unsafe {
            // As the volume keys do.
            if muted && by > 0 {
                self.volume.SetMute(false, std::ptr::null())?;
            }
            self.volume.SetMasterVolumeLevelScalar(f32::from(level) / 100.0, std::ptr::null())
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // SAFETY: registered in `open`.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct OnVolume(Sender<Message>);

impl IAudioEndpointVolumeCallback_Impl for OnVolume_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        let _ = self.0.send(Message::VolumeChanged);
        Ok(())
    }
}
