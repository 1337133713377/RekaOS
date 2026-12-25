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
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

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
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, COLOR_WINDOW, HBRUSH,
        PAINTSTRUCT,
    };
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
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
    use windows::Win32::UI::WindowsAndMessaging::*;

    const SECOND: i64 = 10_000_000;

    static MIN_WIDTH: AtomicI32 = AtomicI32::new(0);
    /// It writes in its title what is typed with Ctrl.
    static SHOWS_KEYS: AtomicBool = AtomicBool::new(false);
    /// It draws its title bar itself, like browsers do.
    static OWN_FRAME: AtomicBool = AtomicBool::new(false);
    /// Of this title bar, and of each of its three buttons.
    const BAR: i32 = 34;
    const BUTTON: i32 = 46;
    const BAR_COLOR: COLORREF = COLORREF(0x00_60_30_20);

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
        OWN_FRAME.store(has("own-frame"), Ordering::Relaxed);
        SHOWS_KEYS.store(has("keys"), Ordering::Relaxed);
        // SAFETY: the class and the procedure live as long as the program, and the
        // message is writable.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: w!("RekaTestWindow"),
                // As the system does, one more than the color.
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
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

    /// What is at a point of the screen, for a window that draws its title bar.
    fn own_hit(h: HWND, l: LPARAM) -> Option<u32> {
        let mut frame = RECT::default();
        // SAFETY: `frame` is writable.
        unsafe { GetWindowRect(h, &mut frame) }.ok()?;
        let (x, y) = (i32::from(l.0 as i16), i32::from((l.0 >> 16) as i16));
        if !(frame.top..frame.top + BAR).contains(&y) {
            return None;
        }
        Some(match (frame.right - 1 - x) / BUTTON {
            0 => HTCLOSE,
            1 => HTMAXBUTTON,
            2 => HTMINBUTTON,
            _ => HTCAPTION,
        })
    }

    /// The bar, with lighter buttons on its right.
    fn paint_bar(h: HWND) {
        // SAFETY: the structures are writable, and the brushes are released after their use.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut paint);
            let mut area = RECT::default();
            let _ = GetClientRect(h, &mut area);
            let light = COLORREF(0x00_c0_c0_c0);
            for (left, right, color) in
                [(0, area.right, BAR_COLOR), (area.right - 3 * BUTTON + 6, area.right - 6, light)]
            {
                let brush = CreateSolidBrush(color);
                let inset = if color == light { 8 } else { 0 };
                let part = RECT { left, top: inset, right, bottom: BAR - inset };
                FillRect(dc, &part, brush);
                let _ = DeleteObject(brush.into());
            }
            let _ = EndPaint(h, &paint);
        }
    }

    unsafe extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the arguments are the ones we received, and with WM_GETMINMAXINFO
        // the last one points to a valid structure.
        unsafe {
            match m {
                WM_KEYDOWN if SHOWS_KEYS.load(Ordering::Relaxed) => {
                    let is_letter = (0x30..0x5B).contains(&w.0);
                    if is_letter && GetKeyState(VK_CONTROL.0.into()) < 0 {
                        let letter = char::from(w.0 as u8);
                        let _ = SetWindowTextW(h, &HSTRING::from(format!("ctrl+{letter}")));
                    }
                    LRESULT(0)
                }
                // Nothing for the system to draw.
                WM_NCCALCSIZE if OWN_FRAME.load(Ordering::Relaxed) => LRESULT(0),
                WM_NCHITTEST if OWN_FRAME.load(Ordering::Relaxed) => own_hit(h, l)
                    .map_or_else(|| DefWindowProcW(h, m, w, l), |hit| LRESULT(hit as isize)),
                WM_PAINT if OWN_FRAME.load(Ordering::Relaxed) => {
                    paint_bar(h);
                    LRESULT(0)
                }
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
