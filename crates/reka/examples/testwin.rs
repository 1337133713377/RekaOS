//! A bare window for the end-to-end tests.
//!
//! `testwin <title> <x> <y> <width> <height> [option...]`, where options are
//! `fixed` (not resizable), `tool`, `popup`, `maximized`, `min=<width>`, `music` to
//! pretend to be a media player, `sound` to use the sound card, silently, or
//! `tone=<hertz>` to be heard.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    imp::main()
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicI32, Ordering};

    use windows::core::{factory, h, w, Result, HSTRING};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType,
        PlaybackPositionChangeRequestedEventArgs as PositionRequested,
        SystemMediaTransportControls, SystemMediaTransportControlsButton as Button,
        SystemMediaTransportControlsButtonPressedEventArgs as ButtonPressed,
        SystemMediaTransportControlsTimelineProperties as Timeline,
    };
    use windows::Storage::Streams::{
        DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
    };
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Media::Audio::{
        eMultimedia, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

    const SECOND: i64 = 10_000_000;

    static MIN_WIDTH: AtomicI32 = AtomicI32::new(0);

    pub fn main() -> Result<()> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let number = |i: usize| args[i].parse::<i32>().expect("a number");
        let has = |option: &str| args[5..].iter().any(|a| a == option);
        if let Some(min) = args[5..].iter().find_map(|a| a.strip_prefix("min=")) {
            MIN_WIDTH.store(min.parse().expect("a number"), Ordering::Relaxed);
        }

        let mut style = WS_OVERLAPPEDWINDOW;
        let mut ex_style = WINDOW_EX_STYLE(0);
        if has("fixed") {
            style = WS_CAPTION | WS_SYSMENU;
        }
        if has("popup") {
            style = WS_POPUP;
        }
        if has("tool") {
            ex_style = WS_EX_TOOLWINDOW;
        }
        // SAFETY: the class and the procedure live as long as the program, and the
        // message is writable.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: w!("RekaTestWindow"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let h = CreateWindowExW(
                ex_style,
                w!("RekaTestWindow"),
                &HSTRING::from(&args[0]),
                style,
                number(1),
                number(2),
                number(3),
                number(4),
                None,
                None,
                Some(instance),
                None,
            )?;
            let _ = ShowWindow(h, if has("maximized") { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
            // Kept until the end: dropping it would stop the music.
            let _player = if has("music") { Some(play(h)?) } else { None };
            let _sound = if has("sound") { Some(open_sound()?) } else { None };
            let tone = args[5..].iter().find_map(|a| a.strip_prefix("tone="));
            if let Some(frequency) = tone.map(|tone| tone.parse().expect("a number")) {
                std::thread::spawn(move || {
                    if let Err(e) = play_tone(frequency) {
                        eprintln!("no sound: {e}");
                    }
                });
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
        Ok(())
    }

    /// Until the end.
    fn play_tone(frequency: f32) -> Result<()> {
        // SAFETY: the format comes from the system, and is freed after its last use.
        let (client, channels, rate) = unsafe {
            let client = open_sound()?;
            let format = client.GetMixFormat()?;
            let WAVEFORMATEX { nChannels, nSamplesPerSec, .. } = format.read_unaligned();
            CoTaskMemFree(Some(format.cast()));
            (client, usize::from(nChannels), nSamplesPerSec as f32)
        };
        // SAFETY: the client is initialized.
        let (sound, size): (IAudioRenderClient, u32) =
            unsafe { (client.GetService()?, client.GetBufferSize()?) };
        let mut turns = 0.0f32;
        loop {
            // SAFETY: there is room for this many frames, of one floating-point number per
            // channel, until the buffer is released.
            unsafe {
                let frames = size - client.GetCurrentPadding()?;
                let data = sound.GetBuffer(frames)?.cast::<f32>();
                for n in 0..frames as usize * channels {
                    if n % channels == 0 {
                        turns = (turns + frequency / rate).fract();
                    }
                    let value = (turns * std::f32::consts::TAU).sin() * 0.3;
                    data.add(n).write_unaligned(value);
                }
                sound.ReleaseBuffer(frames, 0)?;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Until it is dropped.
    fn open_sound() -> Result<IAudioClient> {
        const BUFFER: i64 = SECOND / 5;
        // SAFETY: the format comes from the system, which copies it before it is freed.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let result = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER, 0, format, None);
            CoTaskMemFree(Some(format.cast()));
            result?;
            client.Start()?;
            Ok(client)
        }
    }

    /// Announces a song, and obeys the buttons.
    fn play(h: HWND) -> Result<SystemMediaTransportControls> {
        let interop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: the window exists, and belongs to this process.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(h) }?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.ButtonPressed(&TypedEventHandler::new(
            |controls: windows::core::Ref<SystemMediaTransportControls>,
             pressed: windows::core::Ref<ButtonPressed>| {
                let controls = controls.ok()?;
                match pressed.ok()?.Button()? {
                    Button::Pause => controls.SetPlaybackStatus(MediaPlaybackStatus::Paused),
                    Button::Play => controls.SetPlaybackStatus(MediaPlaybackStatus::Playing),
                    Button::Next => announce(controls, h!("Aerodynamic")),
                    _ => Ok(()),
                }
            },
        ))?;
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            |controls: windows::core::Ref<SystemMediaTransportControls>,
             requested: windows::core::Ref<PositionRequested>| {
                let to = requested.ok()?.RequestedPlaybackPosition()?;
                set_position(controls.ok()?, to.duration)
            },
        ))?;
        controls.SetIsEnabled(true)?;
        announce(&controls, h!("One More Time"))?;
        set_position(&controls, 30 * SECOND)?;
        controls.SetPlaybackStatus(MediaPlaybackStatus::Playing)?;
        Ok(controls)
    }

    fn announce(controls: &SystemMediaTransportControls, title: &HSTRING) -> Result<()> {
        let display = controls.DisplayUpdater()?;
        display.SetType(MediaPlaybackType::Music)?;
        let song = display.MusicProperties()?;
        song.SetTitle(title)?;
        song.SetArtist(h!("Daft Punk"))?;
        song.SetAlbumTitle(h!("Discovery"))?;
        let picture = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&picture)?;
        writer.WriteBytes(&bitmap(32, 16, [200, 40, 160]))?;
        writer.StoreAsync()?.join()?;
        // Or the stream would be closed with it, maybe before anyone read it.
        writer.DetachStream()?;
        display.SetThumbnail(&RandomAccessStreamReference::CreateFromStream(&picture)?)?;
        display.Update()
    }

    /// In ticks.
    fn set_position(controls: &SystemMediaTransportControls, position: i64) -> Result<()> {
        let length = TimeSpan { duration: 200 * SECOND };
        let timeline = Timeline::new()?;
        timeline.SetEndTime(length)?;
        timeline.SetMaxSeekTime(length)?;
        timeline.SetPosition(TimeSpan { duration: position })?;
        controls.UpdateTimelineProperties(&timeline)
    }

    /// A picture file of a single color, in BGR.
    fn bitmap(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
        const HEADERS: u32 = 54;
        assert_eq!(width % 4, 0, "lines would need padding");
        let mut file = b"BM".to_vec();
        file.extend((HEADERS + width * height * 3).to_le_bytes());
        file.extend([0; 4]);
        for value in [HEADERS, 40, width, height, 24 << 16 | 1] {
            file.extend(value.to_le_bytes());
        }
        file.extend([0; 24]);
        (0..width * height).for_each(|_| file.extend(color));
        file
    }

    unsafe extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the arguments are the ones we received, and with WM_GETMINMAXINFO
        // the last one points to a valid structure.
        unsafe {
            match m {
                WM_GETMINMAXINFO => {
                    let result = DefWindowProcW(h, m, w, l);
                    let min = &mut (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize;
                    min.x = min.x.max(MIN_WIDTH.load(Ordering::Relaxed));
                    result
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(h, m, w, l),
            }
        }
    }
}
