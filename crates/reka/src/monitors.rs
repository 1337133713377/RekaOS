//! Monitor enumeration.

use std::mem::size_of;

use reka_core::{MonitorInfo, Rect};
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY,
};

/// Connected monitors. Empty while every screen is asleep.
pub fn list() -> Vec<MonitorInfo> {
    unsafe extern "system" fn visit(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector given to `EnumDisplayMonitors` below, which is
        // synchronous, so it is alive and not aliased.
        let list = unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) };
        list.push(m);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: see `visit`.
    let _ =
        unsafe { EnumDisplayMonitors(None, None, Some(visit), LPARAM(&raw mut handles as isize)) };
    handles.into_iter().filter_map(describe).collect()
}

fn describe(monitor: HMONITOR) -> Option<MonitorInfo> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `cbSize` tells the system that this is the extended structure, which
    // starts with the basic one.
    unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.ok().ok()?;

    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: both outputs are writable. They keep their default on failure.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) };

    let rect = |r: RECT| Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
    Some(MonitorInfo {
        id: stable_id(&info.szDevice),
        bounds: rect(info.monitorInfo.rcMonitor),
        work: rect(info.monitorInfo.rcWork),
        scale: f64::from(dpi) / 96.0,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

/// Device path of the monitor, which unlike `\\.\DISPLAY1` does not depend on the
/// order in which monitors were plugged in.
fn stable_id(adapter: &[u16; 32]) -> String {
    let mut device =
        DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    // SAFETY: `adapter` is null-terminated by the system, `device` has its size set.
    let found = unsafe {
        EnumDisplayDevicesW(PCWSTR(adapter.as_ptr()), 0, &mut device, EDD_GET_DEVICE_INTERFACE_NAME)
    };
    let text = |s: &[u16]| {
        String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
    };
    let path = text(&device.DeviceID);
    if found.as_bool() && !path.is_empty() {
        path
    } else {
        text(adapter)
    }
}
