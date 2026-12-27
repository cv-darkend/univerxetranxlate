//! The running program on Windows, as a user sees it.
//!
//! These tests press keys and take the focus, so run them only on a desktop that nobody is using,
//! one at a time.
#![cfg(windows)]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::cell::Cell;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use univerxetranxlate_platform::native;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, SetFocus, VIRTUAL_KEY,
    VK_C, VK_CONTROL, VK_ESCAPE, VK_Q,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, FindWindowW, GWL_EXSTYLE, GetDlgItem,
    GetForegroundWindow, GetWindowLongW, GetWindowRect, IsWindowVisible, MSG, PM_REMOVE,
    PeekMessageW, PostMessageW, SendMessageW, SetForegroundWindow, TranslateMessage, WM_CLOSE,
    WM_GETTEXT, WM_KEYDOWN, WM_SETTEXT, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows_sys::w;

static DESKTOP: Mutex<()> = Mutex::new(());

thread_local! {
    /// How many times a window of this thread got the C of a Ctrl+C.
    static COPIES: Cell<u32> = const { Cell::new(0) };
}

/// The program, ended even if the test fails.
struct Program(Child);

impl Program {
    fn start() -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_univerxetranxlate"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary runs");
        Self(child)
    }

    fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Handles the messages of this thread's windows until `condition` holds.
fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < deadline, "timeout: {what}");
        let mut message = MSG::default();
        // SAFETY: the message is a local that these calls fill in and read.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if message.message == WM_KEYDOWN && message.wParam == VK_C.into() {
                    COPIES.set(COPIES.get() + 1);
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn tap(keys: &[VIRTUAL_KEY]) {
    let down = keys.iter().map(|key| (*key, 0));
    let up = keys.iter().rev().map(|key| (*key, KEYEVENTF_KEYUP));
    let inputs: Vec<INPUT> = down
        .chain(up)
        .map(|(key, flags)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        })
        .collect();
    let size = size_of::<INPUT>() as i32;
    // SAFETY: the pointer, the count and the size describe the vector.
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size) };
    assert_eq!(sent as usize, inputs.len(), "this desktop takes no input");
}

#[test]
fn an_owned_hotkey_is_reported_on_stderr_and_in_a_window() {
    let _desktop = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner);
    const ERROR: &str = "Ctrl+Q is already used by another program; close that program or change \
                         its shortcut, then start univerxetranxlate again";
    let _owner = native()
        .unwrap()
        .register_hotkey(Box::new(|| {}))
        .expect("nobody else has the hotkey here");
    let mut program = Program::start();
    let mut window = null_mut();
    wait_until("the error window", || {
        let title = w!("univerxetranxlate could not start");
        // SAFETY: the title is a constant that ends in zero, and the class may be null.
        window = unsafe { FindWindowW(null(), title) };
        !window.is_null()
    });
    // Windows gives this identifier to the text of a message box.
    const TEXT: i32 = 0xFFFF;
    let mut shown = [0u16; 512];
    // SAFETY: the buffer is as long as stated, and Windows checks the handles.
    let length = unsafe {
        let text = GetDlgItem(window, TEXT);
        SendMessageW(text, WM_GETTEXT, shown.len(), shown.as_mut_ptr() as isize)
    };
    assert_eq!(String::from_utf16_lossy(&shown[..length as usize]), ERROR);
    assert!(program.is_running(), "it waits until the user has read it");

    // SAFETY: the message carries no pointers.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    let status = program.0.wait().unwrap();
    assert_eq!(status.code(), Some(1));
    let (mut stdout, mut stderr) = (String::new(), String::new());
    program
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    program
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(stdout, "");
    assert_eq!(stderr, format!("error: {ERROR}\n"));
}

/// Another application, without any text selected.
struct OtherApplication(HWND);

impl OtherApplication {
    fn new() -> Self {
        // SAFETY: the class exists in every process and the title ends in zero.
        let window = unsafe {
            CreateWindowExW(
                0,
                w!("EDIT"),
                w!("some text"),
                WS_POPUP | WS_VISIBLE,
                10,
                10,
                200,
                40,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!window.is_null());
        Self(window)
    }

    /// Selects text that is too long to translate, so a press sends nothing to the network.
    fn select_long_text(&self) {
        const EM_SETSEL: u32 = 0x00B1;
        let text: Vec<u16> = "a".repeat(2001).encode_utf16().chain([0]).collect();
        // SAFETY: the text ends in zero and outlives the call; the window is ours. From 0 to -1 is
        // everything.
        unsafe {
            SendMessageW(self.0, WM_SETTEXT, 0, text.as_ptr() as isize);
            SendMessageW(self.0, EM_SETSEL, 0, -1);
        }
    }

    fn take_focus(&self) {
        wait_until("the focus of the other application", || {
            // Windows lets a process take the foreground once it has sent the last input.
            // SAFETY: a zeroed input is a mouse event without movement; the window is ours.
            unsafe {
                SendInput(1, &INPUT::default(), size_of::<INPUT>() as i32);
                SetForegroundWindow(self.0);
                SetFocus(self.0);
                GetForegroundWindow() == self.0
            }
        });
    }
}

impl Drop for OtherApplication {
    fn drop(&mut self) {
        // SAFETY: the window belongs to this thread.
        unsafe { DestroyWindow(self.0) };
    }
}

/// The popup on the screen. The name is that of GPUI's window class.
fn popup() -> Option<HWND> {
    // SAFETY: the class name is a constant that ends in zero, and Windows checks the handle.
    unsafe {
        let window = FindWindowW(w!("Zed::Window"), null());
        (!window.is_null() && IsWindowVisible(window) != 0).then_some(window)
    }
}

/// Nothing is selected, or too much, so this needs no network.
#[test]
fn each_press_opens_a_popup_with_the_focus_until_esc_or_another_window_closes_it() {
    if std::env::var_os("WINEHOMEDIR").is_some() {
        eprintln!("NOT TESTED: Wine cannot open GPUI's window");
        return;
    }
    let _desktop = DESKTOP.lock().unwrap_or_else(PoisonError::into_inner);
    let mut program = Program::start();
    let mut ready = String::new();
    BufReader::new(program.0.stdout.as_mut().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert!(
        ready.starts_with("univerxetranxlate is ready"),
        "{ready:?}, running: {}",
        program.is_running()
    );
    let other = OtherApplication::new();

    let press = |previous: Option<HWND>| {
        tap(&[VK_CONTROL, VK_Q]);
        wait_until("a new popup with the focus", || {
            // SAFETY: it takes nothing.
            let focused = unsafe { GetForegroundWindow() };
            popup().is_some_and(|window| window == focused && Some(window) != previous)
        });
        popup().unwrap()
    };
    let open = || {
        other.take_focus();
        press(None)
    };

    let window = open();
    let mut rect = RECT::default();
    // SAFETY: the rectangle is a local, and Windows checks the handle.
    let style = unsafe {
        assert_ne!(GetWindowRect(window, &mut rect), 0);
        GetWindowLongW(window, GWL_EXSTYLE).cast_unsigned()
    };
    assert_ne!(style & WS_EX_TOPMOST, 0, "always on top");
    let monitor = native().unwrap().cursor_monitor().unwrap();
    let area = monitor.work_area;
    let place = (rect.left, rect.top, rect.right, rect.bottom);
    assert!(
        rect.left >= area.x
            && rect.top >= area.y
            && rect.right <= area.x + area.width
            && rect.bottom <= area.y + area.height,
        "{place:?} is outside {monitor:?}"
    );
    assert_eq!(
        (rect.right - rect.left, rect.bottom - rect.top),
        (
            (460.0 * monitor.scale).round() as i32,
            (260.0 * monitor.scale).round() as i32
        )
    );
    tap(&[VK_ESCAPE]);
    wait_until("Esc closes the popup", || popup().is_none());

    open();
    other.take_focus();
    wait_until("losing the focus closes the popup", || popup().is_none());

    // The focus has to go back to the application by itself, before the next capture.
    let previous = open();
    other.select_long_text();
    let copies = COPIES.get();
    press(Some(previous));
    assert_eq!(COPIES.get(), copies + 1, "the application gets the Ctrl+C");
    assert!(program.is_running(), "closing a popup must not end it");
}
