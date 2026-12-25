//! Placing windows, on a desktop that this test makes and nobody sees: the windows of
//! the user are on another one, and nothing here gets the focus or any input.

#![cfg(windows)]

use std::path::Path;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, DESKTOP_CONTROL_FLAGS, HDESK, SetThreadDesktop,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MINMAXINFO, MSG,
    RegisterClassW, SW_SHOWMINNOACTIVE, SW_SHOWNA, ShowWindow, WINDOW_EX_STYLE, WM_ACTIVATE,
    WM_GETMINMAXINFO, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::w;
use wsf_core::desktop::{Area, Placed};

const DESKTOP_ALL_ACCESS: u32 = 0x1ff;
/// The least width the window accepts.
static LEAST: AtomicI32 = AtomicI32::new(0);
/// How often it became the active one.
static ACTIVATED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn proc(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_GETMINMAXINFO => {
            // SAFETY: Windows gives a MINMAXINFO with this message.
            unsafe {
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize.x = LEAST.load(Ordering::Relaxed)
            };
            return LRESULT(0);
        }
        WM_ACTIVATE if wp.0 & 0xffff != 0 => {
            ACTIVATED.fetch_add(1, Ordering::Relaxed);
        }
        _ => {}
    }
    // SAFETY: the default handling of a message of this window.
    unsafe { DefWindowProcW(window, message, wp, lp) }
}

/// Moves this thread to `desktop`. It has no window yet.
fn enter(desktop: isize) {
    // SAFETY: a desktop this process made and never closes.
    unsafe { SetThreadDesktop(HDESK(desktop as *mut _)) }.expect("move to it");
}

#[test]
fn a_window_with_a_least_size_is_placed_each_time_and_not_activated() {
    // SAFETY: plain calls with constant names.
    let desktop = unsafe {
        let access = DESKTOP_ALL_ACCESS;
        CreateDesktopW(
            w!("wsf-place-test"),
            None,
            None,
            DESKTOP_CONTROL_FLAGS(0),
            access,
            None,
        )
    };
    let desktop = desktop.expect("a desktop of its own").0 as isize;
    enter(desktop);
    let screen = wsf_platform::screens().unwrap()[0];
    LEAST.store(screen.width as i32 / 4 * 3, Ordering::Relaxed);

    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        enter(desktop);
        // The window has a moment to follow, also on a busy computer.
        // SAFETY: the handle of this thread, always valid.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }.unwrap();
        // SAFETY: a class and a window of this thread, which serves them until the
        // process ends.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                lpszClassName: w!("wsf-place-test"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let (style, class) = (WS_OVERLAPPEDWINDOW, w!("wsf-place-test"));
            let ex = WINDOW_EX_STYLE(0);
            let window = CreateWindowExW(
                ex, class, class, style, 90, 80, 300, 200, None, None, None, None,
            );
            let window = window.expect("a window");
            // The first call follows what the program was started with.
            let _ = ShowWindow(window, SW_SHOWNA);
            let _ = ShowWindow(window, SW_SHOWMINNOACTIVE);
            tell.send(()).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
    });
    told.recv().unwrap();
    let before = ACTIVATED.load(Ordering::Relaxed);

    let mut placing = wsf_platform::desktop(Path::new("."));
    let program = std::env::current_exe().unwrap();
    let mut place = |area| placing.place(&program, &screen, area).unwrap();
    for area in [Area::Left, Area::Left, Area::Right, Area::Right] {
        // It is wider than the half.
        let there = Placed::Moved {
            windows: 1,
            not_sized: 1,
        };
        assert_eq!(place(area), there, "{area:?}");
    }
    assert_eq!(
        ACTIVATED.load(Ordering::Relaxed),
        before,
        "it came to the front"
    );
    let there = Placed::Moved {
        windows: 1,
        not_sized: 0,
    };
    assert_eq!(place(Area::Full), there);
}
