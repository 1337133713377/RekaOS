//! Radios and the brightness of the screen. On their own thread: some of these questions take a
//! long time.

use std::ffi::c_void;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use reka_core::controls::{Change, Controls, Radio};
use windows::core::{s, w, Error, Result, BSTR, PCWSTR};
use windows::Devices::Radios::{Radio as Device, RadioKind, RadioState};
use windows::Win32::Foundation::{E_FAIL, FARPROC, HANDLE, HMODULE, POINT};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY,
};

use super::status::network;

pub enum Message {
    /// Whether to tell what there is.
    Watch(bool),
    Change(Change),
}

/// How often to look while someone does.
const PERIOD: Duration = Duration::from_secs(2);

/// Starts the thread, which tells `publish` what it finds.
pub fn start(
    publish: impl Fn(Option<Controls>) + Send + 'static,
) -> std::io::Result<Sender<Message>> {
    let (sender, messages) = mpsc::channel();
    std::thread::Builder::new().name("devices".into()).spawn(move || {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut devices = Devices::default();
        let mut is_watched = false;
        loop {
            let first = if is_watched {
                messages.recv_timeout(PERIOD)
            } else {
                messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            if matches!(first, Err(RecvTimeoutError::Disconnected)) {
                return;
            }
            // Only the last position of the mouse matters.
            let mut brightness = None;
            for message in first.into_iter().chain(messages.try_iter()) {
                match message {
                    Message::Watch(on) => {
                        is_watched = on;
                        devices = Devices::default();
                        if !on {
                            publish(None);
                        }
                    }
                    Message::Change(Change::Brightness(percent)) => brightness = Some(percent),
                    Message::Change(Change::Radio(radio, on)) => devices.set_radio(radio, on),
                }
            }
            if let Some(percent) = brightness {
                devices.set_brightness(percent);
            }
            if is_watched {
                publish(Some(devices.read()));
            }
        }
    })?;
    Ok(sender)
}

#[derive(Default)]
struct Devices {
    /// Once they were looked for.
    radios: Option<Vec<(Radio, Device)>>,
    screen: Option<Screen>,
}

/// How the brightness of the screen can be changed.
enum Screen {
    Laptop(Laptop),
    Monitor(Monitor),
    Fixed,
}

impl Devices {
    fn read(&mut self) -> Controls {
        let radios = self.radios.get_or_insert_with(|| {
            radios().inspect_err(|e| log::debug!("no radios: {e}")).unwrap_or_default()
        });
        let state = |radio: Radio| {
            let (_, device) = radios.iter().find(|(known, _)| *known == radio)?;
            Some(device.State().ok()? == RadioState::On)
        };
        let (wifi, bluetooth) = (state(Radio::Wifi), state(Radio::Bluetooth));
        let brightness = match self.screen.get_or_insert_with(Screen::find) {
            Screen::Laptop(laptop) => laptop.read().ok(),
            Screen::Monitor(monitor) => Some(monitor.percent),
            Screen::Fixed => None,
        };
        Controls { network: network(), wifi, bluetooth, brightness }
    }

    fn set_radio(&mut self, radio: Radio, on: bool) {
        let radios = self.radios.iter().flatten();
        for (_, device) in radios.filter(|(known, _)| *known == radio) {
            let state = if on { RadioState::On } else { RadioState::Off };
            if let Err(e) = device.SetStateAsync(state).and_then(|done| done.join()) {
                log::warn!("could not change {radio:?}: {e}");
            }
        }
    }

    fn set_brightness(&mut self, percent: u8) {
        let result = match self.screen.get_or_insert_with(Screen::find) {
            Screen::Laptop(laptop) => laptop.set(percent),
            Screen::Monitor(monitor) => monitor.set(percent),
            Screen::Fixed => Ok(()),
        };
        if let Err(e) = result {
            log::warn!("could not change the brightness: {e}");
            self.screen = None;
        }
    }
}

fn radios() -> Result<Vec<(Radio, Device)>> {
    // Programs of the desktop always have the right to do it.
    Device::RequestAccessAsync()?.join()?;
    let mut found = Vec::new();
    for device in &Device::GetRadiosAsync()?.join()? {
        match device.Kind()? {
            RadioKind::WiFi => found.push((Radio::Wifi, device)),
            RadioKind::Bluetooth => found.push((Radio::Bluetooth, device)),
            _ => {}
        }
    }
    Ok(found)
}

impl Screen {
    fn find() -> Self {
        let laptop = Laptop::connect().and_then(|laptop| laptop.read().map(|_| laptop));
        match laptop {
            Ok(laptop) => return Self::Laptop(laptop),
            Err(e) => log::debug!("not the screen of a laptop: {e}"),
        }
        match Monitor::main() {
            Ok(monitor) => Self::Monitor(monitor),
            Err(e) => {
                log::debug!("the brightness of the monitor cannot be changed: {e}");
                Self::Fixed
            }
        }
    }
}

// ----- The screen of a laptop, through its driver -----

struct Laptop {
    services: IWbemServices,
}

/// For each answer.
const PATIENCE_MS: i32 = 2000;

impl Laptop {
    fn connect() -> Result<Self> {
        let none = BSTR::new();
        // SAFETY: plain calls, whose arguments are valid.
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let place = BSTR::from(r"ROOT\WMI");
            let services = locator.ConnectServer(&place, &none, &none, &none, 0, &none, None)?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            Ok(Self { services })
        }
    }

    fn first(&self, class: &str) -> Result<IWbemClassObject> {
        let query = BSTR::from(format!("SELECT * FROM {class} WHERE Active=TRUE"));
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let (mut found, mut count) = ([const { None }; 1], 0);
        // SAFETY: the outputs are writable.
        unsafe {
            let all = self.services.ExecQuery(&BSTR::from("WQL"), &query, flags, None)?;
            all.Next(PATIENCE_MS, &mut found, &mut count).ok()?;
        }
        found[0].take().ok_or_else(|| E_FAIL.into())
    }

    fn read(&self) -> Result<u8> {
        let value = property(&self.first("WmiMonitorBrightness")?, w!("CurrentBrightness"))?;
        Ok(u32::try_from(&value)?.min(100) as u8)
    }

    fn set(&self, percent: u8) -> Result<()> {
        const CLASS: &str = "WmiMonitorBrightnessMethods";
        const METHOD: PCWSTR = w!("WmiSetBrightness");
        let screen = self.first(CLASS)?;
        let path = BSTR::try_from(&property(&screen, w!("__PATH"))?)?;
        let (mut class, mut inputs, mut outputs) = (None, None, None);
        // SAFETY: the outputs are writable, and names are null-terminated.
        unsafe {
            let flags = Default::default();
            self.services.GetObject(&BSTR::from(CLASS), flags, None, Some(&raw mut class), None)?;
            let class: IWbemClassObject = class.ok_or_else(Error::empty)?;
            class.GetMethod(METHOD, 0, &mut inputs, &mut outputs)?;
            let inputs = inputs.ok_or_else(Error::empty)?.SpawnInstance(0)?;
            // In seconds, then in percents.
            inputs.Put(w!("Timeout"), 0, &VARIANT::from(1i32), 0)?;
            inputs.Put(w!("Brightness"), 0, &VARIANT::from(percent), 0)?;
            self.services.ExecMethod(
                &path,
                &BSTR::from_wide(METHOD.as_wide()),
                flags,
                None,
                &inputs,
                None,
                None,
            )
        }
    }
}

fn property(object: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: the output is writable.
    unsafe { object.Get(name, 0, &mut value, None, None)? };
    Ok(value)
}

// ----- Any other monitor, through its cable -----

#[repr(C)]
#[derive(Clone, Copy)]
struct Physical {
    handle: HANDLE,
    description: [u16; 128],
}

type Count = unsafe extern "system" fn(HMONITOR, *mut u32) -> i32;
type List = unsafe extern "system" fn(HMONITOR, u32, *mut Physical) -> i32;
type Read = unsafe extern "system" fn(HANDLE, *mut u32, *mut u32, *mut u32) -> i32;
type Write = unsafe extern "system" fn(HANDLE, u32) -> i32;
type Destroy = unsafe extern "system" fn(HANDLE) -> i32;

struct Monitor {
    handle: HANDLE,
    least: u32,
    most: u32,
    /// It is slow to answer: what was asked last is what it does.
    percent: u8,
    write: Write,
    destroy: Destroy,
}

/// Not every edition of Windows may have the library, so nothing depends on it from the start.
fn function(library: HMODULE, name: windows::core::PCSTR) -> Result<*const c_void> {
    // SAFETY: the name is null-terminated.
    let found: FARPROC = unsafe { GetProcAddress(library, name) };
    found.map(|f| f as *const c_void).ok_or_else(Error::from_thread)
}

impl Monitor {
    /// The main one.
    fn main() -> Result<Self> {
        // SAFETY: the types of the functions are the documented ones, their outputs are
        // writable, and the library is never unloaded.
        unsafe {
            let library = LoadLibraryExW(w!("dxva2.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let find = |name| function(library, name);
            let count: Count =
                std::mem::transmute(find(s!("GetNumberOfPhysicalMonitorsFromHMONITOR"))?);
            let list: List = std::mem::transmute(find(s!("GetPhysicalMonitorsFromHMONITOR"))?);
            let read: Read = std::mem::transmute(find(s!("GetMonitorBrightness"))?);
            let write: Write = std::mem::transmute(find(s!("SetMonitorBrightness"))?);
            let destroy: Destroy = std::mem::transmute(find(s!("DestroyPhysicalMonitor"))?);

            let screen = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut number = 0;
            if count(screen, &mut number) == 0 || number == 0 {
                return Err(Error::from_thread());
            }
            let none = Physical { handle: HANDLE::default(), description: [0; 128] };
            let mut all = vec![none; number as usize];
            if list(screen, number, all.as_mut_ptr()) == 0 {
                return Err(Error::from_thread());
            }
            let mut monitor =
                Self { handle: all[0].handle, least: 0, most: 0, percent: 0, write, destroy };
            all[1..].iter().for_each(|other| drop_physical(destroy, other.handle));
            let mut current = 0;
            let (least, most) = (&mut monitor.least, &mut monitor.most);
            if read(monitor.handle, least, &mut current, most) == 0 || *most <= *least {
                return Err(Error::from_thread());
            }
            let part = f64::from(current.saturating_sub(monitor.least))
                / f64::from(monitor.most - monitor.least);
            monitor.percent = (part * 100.0).round().min(100.0) as u8;
            Ok(monitor)
        }
    }

    fn set(&mut self, percent: u8) -> Result<()> {
        let room = f64::from(self.most - self.least);
        let value = self.least + (room * f64::from(percent.min(100)) / 100.0).round() as u32;
        // SAFETY: the handle belongs to this structure.
        if unsafe { (self.write)(self.handle, value) } == 0 {
            return Err(Error::from_thread());
        }
        self.percent = percent;
        Ok(())
    }
}

/// # Safety
/// The handle must come from the same library, and is not used anymore.
unsafe fn drop_physical(destroy: Destroy, handle: HANDLE) {
    // SAFETY: guaranteed by the caller.
    unsafe { destroy(handle) };
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: this is its last use.
        unsafe { drop_physical(self.destroy, self.handle) };
    }
}
