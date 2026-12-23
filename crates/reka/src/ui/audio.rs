//! How loud everything is, how loud each application is, and where sound goes.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::sync::Arc;

use reka_core::bar::Volume;
use reka_core::mixer::{App, Mixer, Output, Target};
use windows::core::{
    implement, interface, Error, IUnknown, Interface, Result, GUID, HRESULT, HSTRING, PCWSTR, PWSTR,
};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateExpired, ERole,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

use crate::{programs, window};

/// Where sound goes.
pub struct Audio {
    id: Arc<str>,
    device: IMMDevice,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
    /// Knows the applications. It is only opened once: the system starts threads for it, and
    /// does not always stop them.
    applications: OnceCell<IAudioSessionManager2>,
}

/// What a program calls itself, by path.
pub type Names = HashMap<Arc<str>, String>;

/// An application may have several of them.
struct Session {
    program: Arc<str>,
    name: String,
    volume: ISimpleAudioVolume,
}

impl Audio {
    /// `known` is returned if it is still where sound goes. `changed` is called on another
    /// thread when something else changes the volume.
    pub fn current(
        known: Option<Self>,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let device = output()?;
        let id = id(&device)?;
        if let Some(known) = known.filter(|known| known.id == id) {
            return Ok(known);
        }
        let callback = OnVolume(changed).into();
        // SAFETY: no parameters needed. The callback is unregistered on drop.
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            volume.RegisterControlChangeNotify(&callback)?;
            Ok(Self { id, device, volume, callback, applications: OnceCell::new() })
        }
    }

    pub fn read(&self) -> Result<Volume> {
        // SAFETY: no preconditions.
        let (level, muted) =
            unsafe { (self.volume.GetMasterVolumeLevelScalar()?, self.volume.GetMute()?) };
        Ok(Volume { percent: percent(level), muted: muted.as_bool() })
    }

    pub fn toggle_mute(&self) -> Result<()> {
        let volume = self.read()?;
        self.set(&Target::Master, Volume { muted: !volume.muted, ..volume })
    }

    pub fn change(&self, by: i8) -> Result<()> {
        let Volume { percent, muted } = self.read()?;
        // As the volume keys do.
        let muted = muted && by < 0;
        let percent = percent.saturating_add_signed(by);
        self.set(&Target::Master, Volume { percent, muted })
    }

    pub fn set(&self, target: &Target, to: Volume) -> Result<()> {
        let level = f32::from(to.percent.min(100)) / 100.0;
        let anonymous = std::ptr::null();
        let Target::App(program) = target else {
            // SAFETY: the context may be null.
            return unsafe {
                self.volume.SetMasterVolumeLevelScalar(level, anonymous)?;
                self.volume.SetMute(to.muted, anonymous)
            };
        };
        let sessions = self.sessions(&mut Names::default())?;
        for session in sessions.iter().filter(|session| session.program == *program) {
            // SAFETY: same as above.
            unsafe {
                session.volume.SetMasterVolume(level, anonymous)?;
                session.volume.SetMute(to.muted, anonymous)?;
            }
        }
        Ok(())
    }

    /// Everything that a mixer shows, or at least what the system says.
    pub fn mixer(&self, names: &mut Names) -> Mixer {
        let app = |session: Session| {
            // SAFETY: no preconditions.
            let (level, muted) =
                unsafe { (session.volume.GetMasterVolume().ok()?, session.volume.GetMute().ok()?) };
            let volume = Volume { percent: percent(level), muted: muted.as_bool() };
            Some(App { program: session.program, name: session.name, volume })
        };
        let complain = |what: &str, e: &Error| log::debug!("no {what}: {e}");
        let sessions = self.sessions(names).inspect_err(|e| complain("applications", e));
        let apps = sessions.unwrap_or_default().into_iter().filter_map(app).collect();
        let outputs = outputs(&self.id).inspect_err(|e| complain("outputs", e));
        Mixer::new(outputs.unwrap_or_default(), self.read().ok(), apps)
    }

    fn applications(&self) -> Result<&IAudioSessionManager2> {
        if let Some(open) = self.applications.get() {
            return Ok(open);
        }
        // SAFETY: no parameters needed.
        let open = unsafe { self.device.Activate(CLSCTX_ALL, None)? };
        Ok(self.applications.get_or_init(|| open))
    }

    fn sessions(&self, names: &mut Names) -> Result<Vec<Session>> {
        // SAFETY: no parameters needed.
        let list = unsafe { self.applications()?.GetSessionEnumerator()? };
        // SAFETY: no preconditions.
        let count = unsafe { list.GetCount()? };
        let session = |n: i32| -> Result<Option<Session>> {
            // SAFETY: `n` is one of them.
            let session: IAudioSessionControl2 = unsafe { list.GetSession(n)?.cast()? };
            // SAFETY: no preconditions.
            let (state, is_system, pid) = unsafe {
                (
                    session.GetState()?,
                    session.IsSystemSoundsSession() == S_OK,
                    session.GetProcessId(),
                )
            };
            // We listen to music, but make no sound.
            let is_ours = pid.as_ref().is_ok_and(|pid| *pid == std::process::id());
            if state == AudioSessionStateExpired || is_ours {
                return Ok(None);
            }
            let program: Arc<str> = match pid {
                _ if is_system => "".into(),
                Ok(pid) => window::path_of(pid).unwrap_or_default().into(),
                Err(_) => "".into(),
            };
            // Its program ended, or hides from us: there is nothing to call it.
            if program.is_empty() && !is_system {
                return Ok(None);
            }
            let name = if is_system {
                "Sons système".to_owned()
            } else {
                let name = names.entry(program.clone());
                name.or_insert_with(|| programs::name_of(&program)).clone()
            };
            Ok(Some(Session { program, name, volume: session.cast()? }))
        };
        // One that goes away meanwhile must not hide the others.
        Ok((0..count).map(session).filter_map(|session| session.ok().flatten()).collect())
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // SAFETY: registered when it was made.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

fn percent(level: f32) -> u8 {
    (level * 100.0).round().clamp(0.0, 100.0) as u8
}

fn devices() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialized on this thread.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Copies a text that the system allocated for us.
fn take(text: PWSTR) -> String {
    // SAFETY: it ends with a null character, and is freed after its last use.
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        copy
    }
}

/// Where sound goes.
pub fn output() -> Result<IMMDevice> {
    // SAFETY: COM is initialized on this thread.
    unsafe { devices()?.GetDefaultAudioEndpoint(eRender, eMultimedia) }
}

/// Of a device, for as long as it exists.
pub fn id(device: &IMMDevice) -> Result<Arc<str>> {
    // SAFETY: no preconditions.
    Ok(take(unsafe { device.GetId()? }).into())
}

/// Where sound can go.
pub fn outputs(used: &str) -> Result<Vec<Output>> {
    // SAFETY: no preconditions.
    let (list, count) = unsafe {
        let list = devices()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let count = list.GetCount()?;
        (list, count)
    };
    let output = |n: u32| -> Result<Output> {
        // SAFETY: `n` is one of them, and the property is a text.
        let (device, name) = unsafe {
            let device = list.Item(n)?;
            let store = device.OpenPropertyStore(STGM_READ)?;
            let name = PropVariantToStringAlloc(&store.GetValue(&PKEY_Device_FriendlyName)?)?;
            (device, take(name))
        };
        let id = id(&device)?;
        Ok(Output { used: *id == *used, id, name })
    };
    Ok((0..count).filter_map(|n| output(n).ok()).collect())
}

/// Sends everything to another output, which the system remembers.
pub fn set_output(id: &str) -> Result<()> {
    const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    let id = HSTRING::from(id);
    // SAFETY: COM is initialized on this thread, and the text ends with a null character.
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia, eCommunications] {
            policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok()?;
        }
    }
    Ok(())
}

/// Not documented, but there is no other way, and it did not change since Windows 7: this is
/// what every program that chooses the output uses. The first ones have parameters too: they
/// are only there for the last one to be in its place.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self) -> HRESULT;
    fn get_device_format(&self) -> HRESULT;
    fn reset_device_format(&self) -> HRESULT;
    fn set_device_format(&self) -> HRESULT;
    fn get_processing_period(&self) -> HRESULT;
    fn set_processing_period(&self) -> HRESULT;
    fn get_share_mode(&self) -> HRESULT;
    fn set_share_mode(&self) -> HRESULT;
    fn get_property_value(&self) -> HRESULT;
    fn set_property_value(&self) -> HRESULT;
    fn set_default_endpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
}

#[implement(IAudioEndpointVolumeCallback)]
struct OnVolume<F: Fn() + Send + Sync + 'static>(F);

impl<F: Fn() + Send + Sync + 'static> IAudioEndpointVolumeCallback_Impl for OnVolume_Impl<F> {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        (self.0)();
        Ok(())
    }
}
