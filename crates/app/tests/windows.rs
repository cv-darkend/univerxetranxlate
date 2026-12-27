//! The running program on Windows, as a user sees it.
//!
//! These tests press keys and take the focus, so run them only on a desktop that nobody is using,
//! one at a time.
#![cfg(windows)]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use univerxetranxlate_platform::native;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, SetFocus, VIRTUAL_KEY,
    VK_C, VK_CONTROL, VK_ESCAPE, VK_Q,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, FindWindowExW, FindWindowW, GWL_EXSTYLE,
    GetClassNameW, GetDlgItem, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
    SendMessageW, SetForegroundWindow, TranslateMessage, WM_CLOSE, WM_GETTEXT, WM_GETTEXTLENGTH,
    WM_KEYDOWN, WM_SETTEXT, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows_sys::w;

static DESKTOP: Mutex<()> = Mutex::new(());

thread_local! {
    /// How many times a window of this thread got the C of a Ctrl+C.
    static COPIES: Cell<u32> = const { Cell::new(0) };
    /// Each window that had the focus while this thread waited, and since when.
    static FOCUS: RefCell<Vec<(Instant, isize, String)>> = const { RefCell::new(Vec::new()) };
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
        if thread::panicking()
            && let Some(mut stderr) = self.0.stderr.take()
        {
            let mut errors = String::new();
            let _ = stderr.read_to_string(&mut errors);
            eprintln!("Error output of the program: {errors:?}");
        }
    }
}

/// Tells what a window is, without its title.
fn describe(window: HWND) -> String {
    if window.is_null() {
        return "none".to_owned();
    }
    let mut class = [0; 256];
    let mut program = [0; 1024];
    let (mut process, mut program_length) = (0, program.len() as u32);
    let mut rect = RECT::default();
    // SAFETY: Windows checks the handles, null included. The buffers are as long as stated, and the
    // rest are locals that the calls fill in.
    let (class_length, visible) = unsafe {
        GetWindowThreadProcessId(window, &mut process);
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        let found =
            QueryFullProcessImageNameW(handle, 0, program.as_mut_ptr(), &mut program_length);
        if found == 0 {
            program_length = 0;
        }
        if !handle.is_null() {
            CloseHandle(handle);
        }
        GetWindowRect(window, &mut rect);
        (
            GetClassNameW(window, class.as_mut_ptr(), class.len() as i32),
            IsWindowVisible(window) != 0,
        )
    };
    let class = String::from_utf16_lossy(&class[..class_length as usize]);
    let program = String::from_utf16_lossy(&program[..program_length as usize]);
    let place = (rect.left, rect.top, rect.right, rect.bottom);
    format!(
        "{window:?} class {class:?}, process {process} {program:?}, visible: {visible}, {place:?}"
    )
}

/// Notes the window that has the focus, if it is another one than the last time.
fn note_focus() {
    // SAFETY: it takes nothing.
    let window = unsafe { GetForegroundWindow() };
    FOCUS.with_borrow_mut(|history| {
        if history.last().is_none_or(|last| last.1 != window as isize) {
            history.push((Instant::now(), window as isize, describe(window)));
        }
    });
}

/// Says what is on the screen if the test fails. Make it last, so that it goes first.
struct ExplainFailure;

impl Drop for ExplainFailure {
    fn drop(&mut self) {
        if !thread::panicking() {
            return;
        }
        // SAFETY: it takes nothing.
        let focused = unsafe { GetForegroundWindow() };
        eprintln!("Window with the focus: {}", describe(focused));
        eprintln!("Popups, hidden ones included:");
        for window in popups() {
            eprintln!("- {}", describe(window));
        }
        eprintln!("The focus until now:");
        FOCUS.with_borrow(|history| {
            for (since, _, window) in history {
                eprintln!("- {:.3} s ago: {window}", since.elapsed().as_secs_f32());
            }
        });
    }
}

/// Handles the messages of this thread's windows until `condition` holds.
fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        note_focus();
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
    note_focus();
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
    // Windows gives this identifier to the text of a message box.
    const TEXT: i32 = 0xFFFF;
    let (mut window, mut text) = (null_mut(), null_mut());
    wait_until("the error window with its text", || {
        let title = w!("univerxetranxlate could not start");
        // It has its title before its controls, and it only shows once it is complete.
        // SAFETY: the title is a constant that ends in zero, and the class may be null. Windows
        // checks the handles, null included.
        unsafe {
            window = FindWindowW(null(), title);
            text = GetDlgItem(window, TEXT);
            IsWindowVisible(window) != 0 && !text.is_null()
        }
    });
    let mut shown = [0u16; 512];
    // SAFETY: the buffer is as long as stated, and Windows checks the handle.
    let length =
        unsafe { SendMessageW(text, WM_GETTEXT, shown.len(), shown.as_mut_ptr() as isize) };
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
            // Shorter text would be sent to the translation service.
            assert_eq!(SendMessageW(self.0, WM_GETTEXTLENGTH, 0, 0), 2001);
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

/// Every popup, also those that are hidden before they open and after they close.
fn popups() -> Vec<HWND> {
    let mut found = Vec::new();
    let mut last = null_mut();
    loop {
        // SAFETY: the name is that of GPUI's window class and ends in zero. Windows looks from the
        // last window on, or from the start if it is null.
        last = unsafe { FindWindowExW(null_mut(), last, w!("Zed::Window"), null()) };
        if last.is_null() || found.contains(&last) {
            return found;
        }
        found.push(last);
    }
}

/// The popup on the screen.
fn popup() -> Option<HWND> {
    // SAFETY: Windows checks the handle.
    let is_visible = |window: &HWND| unsafe { IsWindowVisible(*window) } != 0;
    popups().into_iter().find(is_visible)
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
    let _explain = ExplainFailure;

    let press = |previous: Option<HWND>| {
        tap(&[VK_CONTROL, VK_Q]);
        wait_until("a new popup with the focus", || {
            // SAFETY: it takes nothing.
            let focused = unsafe { GetForegroundWindow() };
            popup().is_some_and(|window| window == focused && Some(window) != previous)
        });
        popup().unwrap()
    };
    // As a person does, who first has to see the popup.
    let look_at_it = || thread::sleep(Duration::from_millis(100));
    let open = || {
        other.take_focus();
        press(None)
    };

    let window = open();
    // SAFETY: Windows checks the handle.
    let style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) }.cast_unsigned();
    assert_ne!(style & WS_EX_TOPMOST, 0, "always on top");
    let monitor = native().unwrap().cursor_monitor().unwrap();
    let size = (
        (460.0 * monitor.scale).round() as i32,
        (260.0 * monitor.scale).round() as i32,
    );
    let mut rect = RECT::default();
    // It is corrected once more after it shows, if its monitor has another scale.
    wait_until("the size of the popup", || {
        // SAFETY: the rectangle is a local, and Windows checks the handle.
        assert_ne!(unsafe { GetWindowRect(window, &mut rect) }, 0);
        (rect.right - rect.left, rect.bottom - rect.top) == size
    });
    let area = monitor.work_area;
    let place = (rect.left, rect.top, rect.right, rect.bottom);
    assert!(
        rect.left >= area.x
            && rect.top >= area.y
            && rect.right <= area.x + area.width
            && rect.bottom <= area.y + area.height,
        "{place:?} is outside {monitor:?}"
    );
    look_at_it();
    tap(&[VK_ESCAPE]);
    wait_until("Esc closes the popup", || popup().is_none());

    open();
    look_at_it();
    other.take_focus();
    wait_until("losing the focus closes the popup", || popup().is_none());
    // SAFETY: it takes nothing.
    let focused = unsafe { GetForegroundWindow() };
    assert_eq!(focused, other.0, "the popup took the focus back");

    // The focus has to go back to the application by itself, before the next capture.
    let previous = open();
    other.select_long_text();
    let copies = COPIES.get();
    press(Some(previous));
    assert_eq!(COPIES.get(), copies + 1, "the application gets the Ctrl+C");
    assert!(program.is_running(), "closing a popup must not end it");
}
