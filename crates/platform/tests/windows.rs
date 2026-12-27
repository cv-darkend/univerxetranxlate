//! The Windows integration against the real system: clipboard, keyboard, windows and monitors.
//!
//! These tests replace the clipboard and press keys, so run them only on a desktop that nobody is
//! using: a CI runner, or Wine inside its own X server. They take turns, because there is one
//! clipboard, one keyboard and one focused window.
#![cfg(windows)]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use univerxetranxlate_platform::{
    HotkeyError, HotkeyRegistration, PhysicalPoint, PhysicalRect, Platform, SelectionError, native,
};
use windows_sys::Win32::Foundation::{FALSE, GetLastError, HWND, RECT, STATUS_CONTROL_C_EXIT};
use windows_sys::Win32::System::Console::{
    CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetFocus, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    SendInput, SetFocus, VIRTUAL_KEY, VK_LCONTROL, VK_LSHIFT, VK_Q,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetForegroundWindow, GetWindowRect,
    GetWindowTextW, HWND_MESSAGE, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, SendMessageW,
    SetCursorPos, SetForegroundWindow, TranslateMessage, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows_sys::w;

const OLD: &str = "lo que había copiado 以前 🙂";
const SELECTED: &str = "selección 翻訳 مرحبا 🚀";
const EM_SETSEL: u32 = 0x00B1;

static DESKTOP: Mutex<()> = Mutex::new(());

fn desktop() -> MutexGuard<'static, ()> {
    DESKTOP.lock().unwrap_or_else(PoisonError::into_inner)
}

fn platform() -> Arc<dyn Platform> {
    native().expect("Windows is supported")
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn text(old: &str) -> Vec<(u32, Vec<u8>)> {
    vec![(CF_UNICODETEXT.into(), wide(old))]
}

/// A window that never shows, to own the clipboard with.
struct ClipboardOwner(HWND);

impl ClipboardOwner {
    /// Opens the clipboard, which stays locked for everybody else until this is dropped.
    fn open() -> Self {
        // SAFETY: the class exists in every process, and the other pointers may be null.
        let window = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!window.is_null());
        let owner = Self(window);
        let deadline = Instant::now() + Duration::from_secs(5);
        // SAFETY: the window belongs to this thread.
        while unsafe { OpenClipboard(window) } == 0 {
            assert!(Instant::now() < deadline, "the clipboard stays locked");
            thread::sleep(Duration::from_millis(10));
        }
        owner
    }
}

impl Drop for ClipboardOwner {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard and created the window.
        unsafe {
            CloseClipboard();
            DestroyWindow(self.0);
        }
    }
}

fn set_clipboard(content: &[(u32, Vec<u8>)]) {
    let _owner = ClipboardOwner::open();
    // SAFETY: the clipboard is open.
    assert_ne!(unsafe { EmptyClipboard() }, 0);
    for (format, bytes) in content {
        // SAFETY: the memory is as large as the bytes, and the clipboard takes ownership of it.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            let target = GlobalLock(memory);
            assert!(!target.is_null());
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast(), bytes.len());
            GlobalUnlock(memory);
            assert!(!SetClipboardData(*format, memory).is_null());
        }
    }
}

/// The content of one clipboard format, cut to `length` because Windows may round sizes up.
fn clipboard_bytes(format: u32, length: usize) -> Option<Vec<u8>> {
    let _owner = ClipboardOwner::open();
    // SAFETY: the clipboard is open, so its memory stays valid; it is read within its size.
    unsafe {
        let memory = GetClipboardData(format);
        if memory.is_null() {
            return None;
        }
        let size = GlobalSize(memory).min(length);
        let source = GlobalLock(memory);
        assert!(!source.is_null());
        let bytes = std::slice::from_raw_parts(source.cast::<u8>(), size).to_vec();
        GlobalUnlock(memory);
        Some(bytes)
    }
}

fn assert_clipboard_has(content: &[(u32, Vec<u8>)]) {
    for (format, bytes) in content {
        assert_eq!(
            clipboard_bytes(*format, bytes.len()).as_ref(),
            Some(bytes),
            "clipboard format {format}"
        );
    }
}

fn sequence() -> u32 {
    // SAFETY: it takes nothing and only reads a counter.
    unsafe { GetClipboardSequenceNumber() }
}

fn press(keys: &[(VIRTUAL_KEY, bool)]) {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|(key, down)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: *key,
                    dwFlags: if *down { 0 } else { KEYEVENTF_KEYUP },
                    ..Default::default()
                },
            },
        })
        .collect();
    // SAFETY: the pointer, the count and the size describe the vector.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    assert_eq!(sent as usize, inputs.len(), "this desktop takes no input");
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: it only reads the state of a key.
    unsafe { GetAsyncKeyState(key.into()) < 0 }
}

/// Holds keys down and lets them go even if the test fails.
struct Held(&'static [VIRTUAL_KEY]);

impl Held {
    fn new(keys: &'static [VIRTUAL_KEY]) -> Self {
        press(&keys.iter().map(|key| (*key, true)).collect::<Vec<_>>());
        Self(keys)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        press(&self.0.iter().map(|key| (*key, false)).collect::<Vec<_>>());
    }
}

/// Another application, as far as the capture can tell: a focused text field on its own thread.
struct TextField {
    window: isize,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl TextField {
    fn new(content: &'static str, select_all: bool) -> Self {
        let (ready, is_ready) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let thread = thread::spawn(move || run_text_field(content, select_all, &ready, &stopped));
        // The receiver fails if the thread panics, which prints the reason.
        let window = is_ready.recv().expect("the text field got no focus");
        Self {
            window,
            stop,
            thread: Some(thread),
        }
    }

    fn content(&self) -> String {
        let mut buffer = [0u16; 256];
        // SAFETY: the buffer is as long as stated. The window's thread answers the message.
        let length = unsafe { GetWindowTextW(self.window as HWND, buffer.as_mut_ptr(), 256) };
        String::from_utf16_lossy(&buffer[..length as usize])
    }
}

impl Drop for TextField {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_text_field(
    content: &str,
    select_all: bool,
    ready: &mpsc::Sender<isize>,
    stopped: &Receiver<()>,
) {
    let title: Vec<u16> = content.encode_utf16().chain([0]).collect();
    // SAFETY: the class exists in every process and the title ends in zero.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("EDIT"),
            title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            100,
            100,
            400,
            40,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    // SAFETY: it only reads the error of this thread.
    assert!(!window.is_null(), "error {}", unsafe { GetLastError() });
    // SAFETY: the window belongs to this thread and the message carries two numbers.
    unsafe { SendMessageW(window, EM_SETSEL, 0, if select_all { -1 } else { 0 }) };

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut focused = false;
    while stopped.try_recv() == Err(mpsc::TryRecvError::Empty) {
        let mut message = MSG::default();
        // SAFETY: the message is a local that these calls fill in and read.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if !focused {
            // Windows lets a process take the foreground once it has sent the last input.
            // SAFETY: a zeroed input is a mouse event without movement; the window is ours.
            unsafe {
                SendInput(1, &INPUT::default(), size_of::<INPUT>() as i32);
                SetForegroundWindow(window);
                SetFocus(window);
                focused = GetForegroundWindow() == window && GetFocus() == window;
            }
            if focused {
                let _ = ready.send(window as isize);
            }
            assert!(Instant::now() < deadline, "the text field got no focus");
        }
        thread::sleep(Duration::from_millis(2));
    }
    // SAFETY: the window belongs to this thread.
    unsafe { DestroyWindow(window) };
}

#[test]
fn the_selected_text_is_read_and_the_clipboard_text_restored() {
    let _desktop = desktop();
    set_clipboard(&text(OLD));
    let _field = TextField::new(SELECTED, true);
    assert_eq!(platform().selected_text(), Ok(Some(SELECTED.to_owned())));
    assert_clipboard_has(&text(OLD));
}

#[test]
fn every_block_of_memory_on_the_clipboard_is_restored() {
    let _desktop = desktop();
    // SAFETY: the name is a constant that ends in zero.
    let private = unsafe { RegisterClipboardFormatW(w!("univerxetranxlate test format")) };
    // A 1x1 image: BITMAPINFOHEADER and one pixel.
    let mut image = vec![0; 44];
    image[0] = 40;
    image[4] = 1;
    image[8] = 1;
    image[12] = 1;
    image[14] = 32;
    image[40..].copy_from_slice(&[1, 2, 3, 0]);
    // One copied file: DROPFILES, then a list of paths.
    let mut files = vec![0; 20];
    files[0] = 20;
    files[16] = 1;
    files.extend(wide("C:\\señal.txt"));
    files.extend([0, 0]);
    let content = [
        (private, b"\0private\xff".to_vec()),
        (CF_UNICODETEXT.into(), wide(OLD)),
        (CF_DIB.into(), image),
        (CF_HDROP.into(), files),
    ];
    set_clipboard(&content);
    let _field = TextField::new(SELECTED, true);
    assert_eq!(platform().selected_text(), Ok(Some(SELECTED.to_owned())));
    assert_clipboard_has(&content);
}

#[test]
fn an_empty_clipboard_is_left_empty() {
    let _desktop = desktop();
    set_clipboard(&[]);
    let _field = TextField::new(SELECTED, true);
    assert_eq!(platform().selected_text(), Ok(Some(SELECTED.to_owned())));
    let _owner = ClipboardOwner::open();
    // SAFETY: the clipboard is open.
    assert_eq!(unsafe { EnumClipboardFormats(0) }, 0);
}

#[test]
fn nothing_selected_is_not_an_error_and_leaves_the_clipboard_alone() {
    let _desktop = desktop();
    set_clipboard(&text(OLD));
    let _field = TextField::new(SELECTED, false);
    let (before, start) = (sequence(), Instant::now());
    assert_eq!(platform().selected_text(), Ok(None));
    assert!(start.elapsed() >= Duration::from_millis(600));
    assert_eq!(sequence(), before);
    assert_clipboard_has(&text(OLD));
}

#[test]
fn modifiers_that_the_user_holds_do_not_spoil_the_copy() {
    let _desktop = desktop();
    set_clipboard(&text(OLD));
    let field = TextField::new(SELECTED, true);
    let _held = Held::new(&[VK_LCONTROL, VK_LSHIFT]);
    assert_eq!(platform().selected_text(), Ok(Some(SELECTED.to_owned())));
    assert!(!is_down(VK_LCONTROL) && !is_down(VK_LSHIFT));
    assert_eq!(field.content(), SELECTED);
}

#[test]
fn a_locked_clipboard_is_reported_and_nothing_is_copied() {
    let _desktop = desktop();
    set_clipboard(&text(OLD));
    let _field = TextField::new(SELECTED, true);
    let before = sequence();
    let lock = ClipboardOwner::open();
    let result = thread::spawn(|| platform().selected_text()).join().unwrap();
    assert_eq!(result, Err(SelectionError::ClipboardBusy));
    drop(lock);
    assert_eq!(sequence(), before);
    assert_clipboard_has(&text(OLD));
}

#[test]
fn a_clipboard_locked_for_a_moment_does_not_matter() {
    let _desktop = desktop();
    set_clipboard(&text(OLD));
    let _field = TextField::new(SELECTED, true);
    let lock = ClipboardOwner::open();
    let capture = thread::spawn(|| platform().selected_text());
    thread::sleep(Duration::from_millis(150));
    drop(lock);
    assert_eq!(capture.join().unwrap(), Ok(Some(SELECTED.to_owned())));
    assert_clipboard_has(&text(OLD));
}

fn register() -> (Result<HotkeyRegistration, HotkeyError>, Receiver<()>) {
    let (pressed, presses) = mpsc::channel();
    let registration = platform().register_hotkey(Box::new(move || {
        let _ = pressed.send(());
    }));
    (registration, presses)
}

#[test]
fn a_hotkey_that_is_taken_says_so_until_its_owner_drops_it() {
    let _desktop = desktop();
    let (first, _) = register();
    let first = first.expect("nobody else has the hotkey here");
    assert_eq!(register().0.err(), Some(HotkeyError::AlreadyOwned));
    drop(first);
    let (again, _) = register();
    assert!(again.is_ok(), "dropping did not free the hotkey: {again:?}");
}

#[test]
fn each_press_of_the_hotkey_arrives_until_it_is_dropped() {
    let _desktop = desktop();
    let (registration, presses) = register();
    let registration = registration.unwrap();
    for _ in 0..2 {
        drop(Held::new(&[VK_LCONTROL, VK_Q]));
        let arrived = presses.recv_timeout(Duration::from_secs(5));
        assert_eq!(arrived, Ok(()));
    }
    drop(registration);
    assert_eq!(presses.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn a_press_can_drop_the_registration() {
    let _desktop = desktop();
    let slot: Arc<Mutex<Option<HotkeyRegistration>>> = Arc::default();
    let (dropped, is_dropped) = mpsc::channel();
    let own = Arc::clone(&slot);
    let registration = platform().register_hotkey(Box::new(move || {
        drop(own.lock().unwrap().take());
        let _ = dropped.send(());
    }));
    *slot.lock().unwrap() = Some(registration.unwrap());
    drop(Held::new(&[VK_LCONTROL, VK_Q]));
    assert_eq!(is_dropped.recv_timeout(Duration::from_secs(5)), Ok(()));
    // The thread drops the closure, and with it the sender, once the hotkey is free.
    assert_eq!(
        is_dropped.recv_timeout(Duration::from_secs(5)),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn holding_the_hotkey_is_one_press() {
    if std::env::var_os("WINEHOMEDIR").is_some() {
        eprintln!("NOT TESTED: Wine ignores MOD_NOREPEAT");
        return;
    }
    let _desktop = desktop();
    let (registration, presses) = register();
    let _registration = registration.unwrap();
    let _held = Held::new(&[VK_LCONTROL, VK_Q]);
    // The keyboard repeats the last key while it is down.
    press(&[(VK_Q, true), (VK_Q, true)]);
    assert_eq!(presses.recv_timeout(Duration::from_secs(5)), Ok(()));
    assert_eq!(
        presses.recv_timeout(Duration::from_millis(200)),
        Err(RecvTimeoutError::Timeout)
    );
}

#[test]
fn a_press_reads_the_selection_once_the_user_lets_the_key_go() {
    let _desktop = desktop();
    set_clipboard(&text(OLD));
    let field = TextField::new(SELECTED, true);
    let (registration, presses) = register();
    let _registration = registration.unwrap();
    let _control = Held::new(&[VK_LCONTROL]);
    let letter = Held::new(&[VK_Q]);
    presses.recv_timeout(Duration::from_secs(5)).unwrap();
    let start = Instant::now();
    let capture = thread::spawn(|| platform().selected_text());
    thread::sleep(Duration::from_millis(300));
    assert!(is_down(VK_LCONTROL), "a key was sent while Q was down");
    drop(letter);
    assert_eq!(capture.join().unwrap(), Ok(Some(SELECTED.to_owned())));
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert_eq!(field.content(), SELECTED);
    assert_clipboard_has(&text(OLD));
}

#[test]
fn the_cursor_is_on_or_next_to_the_work_area_of_its_monitor() {
    let _desktop = desktop();
    // SAFETY: it takes two numbers.
    assert_ne!(unsafe { SetCursorPos(321, 234) }, 0);
    let found = platform().cursor_monitor().unwrap();
    assert!((1.0..=5.0).contains(&found.scale), "{found:?}");
    if found.scale == 1.0 {
        assert_eq!(found.cursor, PhysicalPoint { x: 321, y: 234 });
    }
    let area = found.work_area;
    assert!(area.width > 0 && area.height > 0, "{found:?}");
    // Docked bars are at most this thick.
    let bar = (200.0 * found.scale) as i32;
    assert!(
        (area.x - bar..area.x + area.width + bar).contains(&found.cursor.x),
        "{found:?}"
    );
    assert!(
        (area.y - bar..area.y + area.height + bar).contains(&found.cursor.y),
        "{found:?}"
    );
}

#[test]
fn a_window_gets_exactly_the_rectangle_asked_for() {
    let _desktop = desktop();
    // SAFETY: the class exists in every process, and the other pointers may be null.
    let window = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null());
    let platform = platform();
    for (x, y) in [(50, 60), (-40, -30)] {
        let rect = PhysicalRect {
            x,
            y,
            width: 301,
            height: 123,
        };
        assert_eq!(platform.set_window_rect(window as isize, rect), Ok(rect));
        let mut real = RECT::default();
        // SAFETY: the window is ours and the rectangle is a local.
        assert_ne!(unsafe { GetWindowRect(window, &mut real) }, 0);
        assert_eq!(
            (real.left, real.top, real.right, real.bottom),
            (x, y, x + 301, y + 123)
        );
    }
    // SAFETY: the window belongs to this thread.
    unsafe { DestroyWindow(window) };
    let gone = platform.set_window_rect(
        window as isize,
        PhysicalRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
    );
    assert_eq!(
        gone.unwrap_err().to_string(),
        "SetWindowPos failed with system error 1400"
    );
}

#[test]
fn a_hidden_window_is_shown_in_its_place_and_takes_the_focus() {
    let _desktop = desktop();
    let field = TextField::new(SELECTED, false);
    // SAFETY: the class exists in every process, and the other pointers may be null.
    let window = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            40,
            50,
            300,
            120,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null());
    // SAFETY: these only look at windows.
    unsafe {
        assert_eq!(IsWindowVisible(window), 0);
        assert_eq!(GetForegroundWindow(), field.window as HWND);
    }
    assert_eq!(platform().show_in_front(window as isize), Ok(true));
    let mut rect = RECT::default();
    // SAFETY: as above, and the rectangle is a local.
    unsafe {
        assert_ne!(IsWindowVisible(window), 0);
        assert_eq!(GetForegroundWindow(), window);
        assert_ne!(GetWindowRect(window, &mut rect), 0);
        DestroyWindow(window);
    }
    assert_eq!(
        (rect.left, rect.top, rect.right, rect.bottom),
        (40, 50, 340, 170)
    );
    assert!(platform().show_in_front(window as isize).is_err());
}

/// The Ctrl+C of a console reaches every program on it, so this runs in a process with a console
/// of its own.
#[test]
fn the_ctrl_c_of_a_capture_does_not_end_the_program_but_the_next_one_does() {
    let _desktop = desktop();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "program_on_its_own_console"])
        .arg("--nocapture")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .unwrap();
    let steps = String::from_utf8_lossy(&output.stdout);
    assert!(steps.contains("captured"), "{output:?}");
    assert!(steps.contains("survived the capture"), "{output:?}");
    assert!(!steps.contains("survived the user"), "{output:?}");
    assert_eq!(output.status.code(), Some(STATUS_CONTROL_C_EXIT));
}

#[test]
#[ignore = "the test above runs it as another process"]
fn program_on_its_own_console() {
    let step = |step: &str| {
        println!("{step}");
        std::io::stdout().flush().unwrap();
    };
    let ctrl_c = || {
        // SAFETY: both take plain values; group 0 is every process on this console.
        unsafe { assert_ne!(GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0), 0) };
        thread::sleep(Duration::from_millis(500));
    };
    // SAFETY: without a function it only undoes an inherited "ignore Ctrl+C".
    unsafe { SetConsoleCtrlHandler(None, FALSE) };
    let _field = TextField::new(SELECTED, true);
    assert_eq!(platform().selected_text(), Ok(Some(SELECTED.to_owned())));
    step("captured");
    ctrl_c();
    step("survived the capture");
    ctrl_c();
    step("survived the user");
}
