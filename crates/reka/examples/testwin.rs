//! A bare window for the end-to-end tests.
//!
//! `testwin <title> <x> <y> <width> <height> [option...]`, where options are
//! `fixed` (not resizable), `tool`, `popup`, `maximized` or `min=<width>`.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    imp::main()
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicI32, Ordering};

    use windows::core::{w, Result, HSTRING};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;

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
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
        Ok(())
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
