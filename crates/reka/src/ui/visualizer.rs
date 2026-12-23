//! Listens to what goes to the speakers, to draw music.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reka_core::spectrum::{Levels, Spectrum, BARS};
use windows::core::{Error, Result, GUID};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED,
    AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

use super::audio;

/// Between two drawings. This is a little less than two ticks of the clock of the system,
/// which wakes us up with the second one.
const FRAME: Duration = Duration::from_millis(30);
/// Shortest time between two attempts at listening.
const RETRY: Duration = Duration::from_secs(3);
/// How often to check that sound still goes to the same place.
const CHECK: Duration = Duration::from_secs(1);

/// Starts the thread. It listens when it is told to, and gives `publish` what to draw, or
/// `None` if there is nothing to listen to.
pub fn start(publish: impl Fn(Option<Levels>) + Send + 'static) -> std::io::Result<Sender<bool>> {
    let (sender, messages) = mpsc::channel();
    std::thread::Builder::new().name("visualizer".into()).spawn(move || {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut is_wanted = false;
        let mut ear: Option<Ear> = None;
        let mut failed: Option<Instant> = None;
        let mut last_error = String::new();
        loop {
            let message = match (&ear, is_wanted) {
                (Some(_), _) => messages.recv_timeout(FRAME),
                (None, true) => messages.recv_timeout(RETRY),
                (None, false) => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(on) => is_wanted = on,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let mut complain = |e: Error| {
                let e = e.to_string();
                if e != last_error {
                    log::debug!("cannot hear what is playing: {e}");
                    last_error = e;
                }
            };
            if let Some(open) = &mut ear {
                match open.listen(is_wanted) {
                    // Everything went down.
                    Ok(levels) if !is_wanted && levels == [0; BARS] => {
                        ear = None;
                        publish(Some(levels));
                    }
                    Ok(levels) => publish(Some(levels)),
                    // Most often, sound goes elsewhere now: this can be followed at once.
                    Err(e) => {
                        if open.opened.elapsed() < RETRY {
                            failed = Some(Instant::now());
                        }
                        ear = None;
                        complain(e);
                    }
                }
            }
            if !is_wanted || ear.is_some() {
                continue;
            }
            if failed.is_none_or(|when| when.elapsed() >= RETRY) {
                match Ear::open() {
                    Ok(new) => ear = Some(new),
                    Err(e) => {
                        failed = Some(Instant::now());
                        complain(e);
                    }
                }
            }
            if ear.is_none() {
                publish(None);
            }
        }
    })?;
    Ok(sender)
}

struct Ear {
    /// Where sound goes.
    device: Arc<str>,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    /// Samples per second, in each channel.
    rate: u32,
    spectrum: Spectrum,
    opened: Instant,
    last: Instant,
    checked: Instant,
}

impl Ear {
    fn open() -> Result<Self> {
        /// In units of 100 nanoseconds.
        const BUFFER: i64 = 2_000_000;
        let device = audio::output()?;
        let id = audio::id(&device)?;
        // SAFETY: COM is initialized on this thread.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
        // SAFETY: the format comes from the system, and is freed after its last use.
        let (channels, rate, opened) = unsafe {
            let format = client.GetMixFormat()?;
            let WAVEFORMATEX { nChannels: channels, nSamplesPerSec: rate, .. } =
                format.read_unaligned();
            // Nobody has to choose how loud we are: we make no sound.
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE;
            let opened = if is_float(format) {
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, format, None)
            } else {
                Err(E_NOTIMPL.into())
            };
            CoTaskMemFree(Some(format.cast()));
            (channels, rate, opened)
        };
        opened?;
        // SAFETY: the client is initialized.
        let capture = unsafe {
            let capture = client.GetService()?;
            client.Start()?;
            capture
        };
        let now = Instant::now();
        Ok(Self {
            device: id,
            client,
            capture,
            channels: usize::from(channels.max(1)),
            rate,
            spectrum: Spectrum::new(rate),
            opened: now,
            last: now,
            checked: now,
        })
    }

    /// What to draw now. Without `on`, it is as if there was silence.
    fn listen(&mut self, on: bool) -> Result<Levels> {
        let elapsed = self.last.elapsed();
        self.last += elapsed;
        if self.checked.elapsed() > CHECK {
            self.checked = self.last;
            if audio::id(&audio::output()?)? != self.device {
                return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
            }
        }
        let mut heard = false;
        // SAFETY: the pointers are writable.
        while unsafe { self.capture.GetNextPacketSize()? } > 0 {
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            // SAFETY: the pointers are writable.
            unsafe { self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
            let is_silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            if on && !is_silent {
                heard = true;
                let samples = data.cast::<f32>();
                for frame in 0..frames as usize {
                    let first = frame * self.channels;
                    // SAFETY: the buffer has this many frames of floating-point numbers, one
                    // per channel, until it is released.
                    let sample = |n: usize| unsafe { samples.add(n).read_unaligned() };
                    let sum: f32 = (first..first + self.channels).map(sample).sum();
                    self.spectrum.push(sum / self.channels as f32);
                }
            }
            // SAFETY: nothing uses the buffer anymore.
            unsafe { self.capture.ReleaseBuffer(frames)? };
        }
        if !heard {
            // The system says nothing when nothing plays.
            let samples = elapsed.min(CHECK).as_secs_f32() * self.rate as f32;
            (0..samples as usize).for_each(|_| self.spectrum.push(0.0));
        }
        Ok(self.spectrum.levels(elapsed))
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: no preconditions.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Whether samples are floating-point numbers, as in every mixer of Windows.
///
/// # Safety
///
/// `format` must come from the system.
unsafe fn is_float(format: *const WAVEFORMATEX) -> bool {
    const FLOAT: u16 = 3;
    const EXTENSIBLE: u16 = 0xfffe;
    const FLOAT_ID: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    // SAFETY: the tag says what is behind the pointer.
    unsafe {
        let WAVEFORMATEX { wFormatTag: tag, wBitsPerSample: bits, .. } = format.read_unaligned();
        let is_float = match tag {
            FLOAT => true,
            EXTENSIBLE => {
                let id = format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned().SubFormat;
                id == FLOAT_ID
            }
            _ => false,
        };
        is_float && bits == 32
    }
}
