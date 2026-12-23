//! COM services of Explorer: hiding windows, and telling the taskbar about
//! fullscreen ones.

use std::ffi::c_void;

use reka_core::WindowId;
use windows::core::{IUnknown, Interface, Result, GUID, HRESULT};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IServiceProvider, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::{ITaskbarList2, TaskbarList};

use crate::window::hwnd;

const IMMERSIVE_SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);

/// The two interfaces below are not documented by Microsoft. They have been stable
/// since Windows 10 1809 and are what other window managers rely on. Only the methods
/// we call have a real signature; the others just hold their place in the vtable.
#[windows::core::interface("1841C6D7-4F9D-42C0-AF41-8747538F10E5")]
unsafe trait IApplicationViewCollection: IUnknown {
    fn get_views(&self) -> HRESULT;
    fn get_views_by_z_order(&self) -> HRESULT;
    fn get_views_by_app_user_model_id(&self) -> HRESULT;
    fn get_view_for_hwnd(&self, window: HWND, view: *mut *mut c_void) -> HRESULT;
}

#[windows::core::interface("372E1D3B-38D3-42E4-A15B-8AB2B178F513")]
unsafe trait IApplicationView: IUnknown {
    fn get_iids(&self) -> HRESULT;
    fn get_runtime_class_name(&self) -> HRESULT;
    fn get_trust_level(&self) -> HRESULT;
    fn set_focus(&self) -> HRESULT;
    fn switch_to(&self) -> HRESULT;
    fn try_invoke_back(&self) -> HRESULT;
    fn get_thumbnail_window(&self) -> HRESULT;
    fn get_monitor(&self) -> HRESULT;
    fn get_visibility(&self) -> HRESULT;
    fn set_cloak(&self, kind: u32, state: i32) -> HRESULT;
}

/// Connection to Explorer. Everything here is optional: callers must cope with
/// failures, since Explorer can restart at any time or not run at all.
#[derive(Default)]
pub struct Shell {
    views: Option<IApplicationViewCollection>,
    taskbar: Option<ITaskbarList2>,
}

impl Shell {
    /// Connects to Explorer. The calling thread must be the only one to use it.
    pub fn connect() -> Self {
        let mut shell = Self::default();
        shell.reconnect();
        shell
    }

    /// To call again after Explorer restarted.
    pub fn reconnect(&mut self) {
        // SAFETY: may be called several times with the same mode on a thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        self.views = views().inspect_err(|e| log::warn!("cloaking is not available: {e}")).ok();
        self.taskbar = taskbar().inspect_err(|e| log::warn!("no taskbar service: {e}")).ok();
    }

    pub fn can_cloak(&self) -> bool {
        self.views.is_some()
    }

    /// Hides or shows a window without the application noticing.
    pub fn set_cloaked(&self, id: WindowId, cloaked: bool) -> Result<()> {
        let views = self.views.as_ref().ok_or_else(windows::core::Error::empty)?;
        let mut view = std::ptr::null_mut();
        // SAFETY: on success, `view` holds an owned IApplicationView reference, given
        // to the smart pointer that releases it.
        unsafe {
            views.get_view_for_hwnd(hwnd(id), &mut view).ok()?;
            if view.is_null() {
                return Err(windows::core::Error::empty());
            }
            let view = IApplicationView::from_raw(view);
            // 1 is the kind meant for the shell; 2 cloaks and 0 uncloaks.
            view.set_cloak(1, if cloaked { 2 } else { 0 }).ok()
        }
    }

    /// Lets the taskbar get out of the way of a fullscreen window, or come back.
    pub fn mark_fullscreen(&self, id: WindowId, fullscreen: bool) {
        if let Some(taskbar) = &self.taskbar {
            // SAFETY: no pointers involved.
            if let Err(e) = unsafe { taskbar.MarkFullscreenWindow(hwnd(id), fullscreen) } {
                log::debug!("MarkFullscreenWindow failed: {e}");
            }
        }
    }
}

fn views() -> Result<IApplicationViewCollection> {
    // SAFETY: COM is initialized on this thread, and the interface matches its GUID.
    unsafe {
        let provider: IServiceProvider =
            CoCreateInstance(&IMMERSIVE_SHELL, None, CLSCTX_LOCAL_SERVER)?;
        provider.QueryService(&IApplicationViewCollection::IID)
    }
}

fn taskbar() -> Result<ITaskbarList2> {
    // SAFETY: COM is initialized on this thread.
    unsafe {
        let taskbar: ITaskbarList2 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        taskbar.HrInit()?;
        Ok(taskbar)
    }
}
