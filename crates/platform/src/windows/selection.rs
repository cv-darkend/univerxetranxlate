//! The clipboard, the keyboard and the processes for [`capture`].

use std::ptr::{null, null_mut};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_WINDOW_HANDLE, ERROR_SUCCESS, GetLastError, GlobalFree,
    HANDLE, HGLOBAL, HWND, LPARAM, SetLastError, TRUE,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{
    CF_BITMAP, CF_DIB, CF_DIBV5, CF_DSPBITMAP, CF_DSPENHMETAFILE, CF_DSPMETAFILEPICT,
    CF_ENHMETAFILE, CF_GDIOBJLAST, CF_HDROP, CF_METAFILEPICT, CF_OWNERDISPLAY, CF_PALETTE,
    CF_PRIVATEFIRST, CF_UNICODETEXT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_C, VK_LBUTTON,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_Q, VK_RBUTTON, VK_RCONTROL, VK_RETURN, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SPACE, VK_Z,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumChildWindows, GetForegroundWindow,
    GetWindowThreadProcessId, HWND_MESSAGE, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL,
};
use windows_sys::core::{BOOL, PCWSTR};
use windows_sys::w;

use super::process::{gets_our_keys, program_of};
use super::{Windows, console, last_error};
use crate::capture::{
    self, CaptureSystem, Fault, Guard, POLL, Target, capture, copy, tend, wait_for_keys,
};
use crate::{CopyTextError, OsError, SelectionError, SelectionSource, TextClipboard};

const TEXT: u32 = CF_UNICODETEXT as u32;
const FILES: u32 = CF_HDROP as u32;
/// The formats that hold what the user sees as the content. The others are variants or extras.
const MAIN: [u32; 4] = [TEXT, FILES, CF_DIB as u32, CF_DIBV5 as u32];

/// How long the program that copied last may take to answer, in milliseconds.
const OWNER_TIMEOUT: u32 = 250;

const MODIFIERS: [VIRTUAL_KEY; 8] = [
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
];

/// What the last capture left for its thread, or for the next capture.
struct Guarded {
    guard: Option<Guard<Snapshot>>,
    /// Counts the captures, so that each thread only serves its own.
    capture: u64,
}

static GUARDED: Mutex<Guarded> = Mutex::new(Guarded {
    guard: None,
    capture: 0,
});

impl SelectionSource for Windows {
    fn selected_text(&self) -> Result<Option<String>, SelectionError> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = lock(&ONE_AT_A_TIME);

        // The guard of the previous capture goes on while the user releases the keys.
        wait_for_keys(&mut Session)?;
        let mut guarded = lock(&GUARDED);
        let answer = capture(&mut Session, &mut guarded.guard);
        guarded.capture += 1;
        if guarded.guard.is_some() {
            let own = guarded.capture;
            let thread = thread::Builder::new()
                .name("clipboard guard".to_owned())
                .spawn(move || keep_clipboard(own));
            if thread.is_err() {
                guarded.guard = None;
            }
        }
        answer
    }
}

impl TextClipboard for Windows {
    fn copy_text(&self, text: &str) -> Result<(), CopyTextError> {
        let units = text.encode_utf16().chain([0]);
        let content = Snapshot(vec![(TEXT, units.flat_map(u16::to_le_bytes).collect())]);
        copy(&mut Session, &mut lock(&GUARDED).guard, content)
    }
}

/// Undoes late copies until the guard ends or a new capture takes it over.
fn keep_clipboard(own: u64) {
    loop {
        {
            let mut guarded = lock(&GUARDED);
            if guarded.capture != own {
                return;
            }
            let Some(guard) = &mut guarded.guard else {
                return;
            };
            if !tend(&mut Session, guard) {
                guarded.guard = None;
                return;
            }
        }
        thread::sleep(POLL);
    }
}

/// Nothing here leaves the data half changed if it panics.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The desktop that the user is working on.
struct Session;

/// The content of each format, in the order of the clipboard.
struct Snapshot(Vec<(u32, Vec<u8>)>);

impl CaptureSystem for Session {
    type Snapshot = Snapshot;
    type Clipboard<'a> = Clipboard;

    fn keys_are_down(&mut self) -> bool {
        is_down(VK_Q) || MODIFIERS.into_iter().any(is_down)
    }

    fn user_input(&mut self) -> Vec<String> {
        if keys_pressed()
            && let Target::Programs(programs) = self.target()
        {
            programs
        } else {
            Vec::new()
        }
    }

    /// The program of the focused window and those of the windows inside it. A packaged application
    /// has its window inside one of ApplicationFrameHost.exe, and an embedded browser has its own
    /// process.
    fn target(&mut self) -> Target {
        unsafe extern "system" fn add(window: HWND, processes: LPARAM) -> BOOL {
            // SAFETY: it is the vector below, which nobody else uses during the enumeration.
            let processes = unsafe { &mut *(processes as *mut Vec<u32>) };
            processes.extend(process_of(window));
            TRUE
        }

        // SAFETY: it takes nothing. The window is null while the focus changes.
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return Target::Nobody;
        }
        // Without a process the window has just closed.
        let Some(process) = process_of(window) else {
            return Target::Nobody;
        };
        if !gets_our_keys(process) {
            return Target::Refuses;
        }
        let mut processes = vec![process];
        // SAFETY: `add` only runs during this call, while the vector is alive.
        unsafe { EnumChildWindows(window, Some(add), &raw mut processes as LPARAM) };
        processes.sort_unstable();
        processes.dedup();
        Target::Programs(processes.into_iter().map(program_of).collect())
    }

    /// The user holds none, or [`wait_for_keys`] would not have ended. This is for one pressed in
    /// the last moment.
    fn release_modifiers(&mut self) -> Result<(), OsError> {
        let held: Vec<INPUT> = MODIFIERS
            .into_iter()
            .filter(|key| is_down(*key))
            .map(|key| key_event(key, KEYEVENTF_KEYUP))
            .collect();
        send(&held)
    }

    fn send_copy(&mut self) -> Result<(), OsError> {
        console::expect_own_copy()?;
        let sent = send(&[
            key_event(VK_LCONTROL, 0),
            key_event(VK_C, 0),
            key_event(VK_C, KEYEVENTF_KEYUP),
            key_event(VK_LCONTROL, KEYEVENTF_KEYUP),
        ]);
        if sent.is_err() {
            // Part of the keys may have arrived; none may stay down.
            let _ = send(&[
                key_event(VK_C, KEYEVENTF_KEYUP),
                key_event(VK_LCONTROL, KEYEVENTF_KEYUP),
            ]);
        }
        // Forgets our own C and what the user pressed before.
        keys_pressed();
        sent
    }

    fn sequence(&mut self) -> u32 {
        sequence()
    }

    fn open(&mut self) -> Result<Clipboard, Fault> {
        // Reading and emptying the clipboard can both wait for its owner, without a limit.
        if !owner_answers() {
            return Err(Fault::Busy);
        }
        let window = OwnerWindow::new()?;
        // SAFETY: the window belongs to this thread and outlives the open clipboard.
        if unsafe { OpenClipboard(window.0) } == 0 {
            return Err(Fault::Busy);
        }
        Ok(Clipboard { open: Open, window })
    }

    fn now(&mut self) -> Duration {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        START.elapsed()
    }

    fn sleep(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

fn sequence() -> u32 {
    // SAFETY: it takes nothing and only reads a counter.
    unsafe { GetClipboardSequenceNumber() }
}

fn owner_window() -> HWND {
    // SAFETY: it takes nothing and only reads a handle, which is null if there is no owner.
    unsafe { GetClipboardOwner() }
}

fn process_of(window: HWND) -> Option<u32> {
    let mut process = 0;
    // SAFETY: Windows checks the handle, and the number is a local that the call fills in.
    let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
    (thread != 0).then_some(process)
}

/// The program that copied last can deliver what it promised, or there is none.
fn owner_answers() -> bool {
    let window = owner_window();
    if window.is_null() {
        return true;
    }
    // SAFETY: Windows checks the handle, and this message carries nothing and asks for nothing.
    let answered = unsafe {
        SendMessageTimeoutW(
            window,
            WM_NULL,
            0,
            0,
            SMTO_ABORTIFHUNG,
            OWNER_TIMEOUT,
            null_mut(),
        )
    };
    // A window that is gone, or that belongs to a program with more rights, does not hang.
    // SAFETY: it only reads the error of this thread.
    answered != 0
        || matches!(
            unsafe { GetLastError() },
            ERROR_INVALID_WINDOW_HANDLE | ERROR_ACCESS_DENIED
        )
}

/// The format is a block of memory that can be copied and still means something afterwards.
fn is_memory(format: u32) -> bool {
    // Windows rebuilds the bitmap from the image format that always accompanies it.
    const HANDLES: [u16; 8] = [
        CF_BITMAP,
        CF_METAFILEPICT,
        CF_PALETTE,
        CF_ENHMETAFILE,
        CF_OWNERDISPLAY,
        CF_DSPBITMAP,
        CF_DSPMETAFILEPICT,
        CF_DSPENHMETAFILE,
    ];
    // OLE's own notes refer to an object that its application drops with the first change.
    let ole = [
        registered(w!("DataObject")),
        registered(w!("Ole Private Data")),
    ];
    // From the first private format to the last GDI object, only the owner knows what they are.
    let private = u32::from(CF_PRIVATEFIRST)..=u32::from(CF_GDIOBJLAST);
    !HANDLES.map(u32::from).contains(&format)
        && !private.contains(&format)
        && !ole.contains(&format)
}

/// The number of a named format. The name must come from `w!`.
fn registered(name: PCWSTR) -> u32 {
    // SAFETY: `w!` makes constants that end in zero.
    unsafe { RegisterClipboardFormatW(name) }
}

fn has(format: u32) -> bool {
    // SAFETY: it takes a number and only looks.
    unsafe { IsClipboardFormatAvailable(format) != 0 }
}

/// An invisible window. The clipboard only accepts content from a window.
struct OwnerWindow(HWND);

impl OwnerWindow {
    fn new() -> Result<Self, OsError> {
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
        if window.is_null() {
            return Err(last_error("CreateWindowExW"));
        }
        Ok(Self(window))
    }
}

impl Drop for OwnerWindow {
    fn drop(&mut self) {
        // SAFETY: this thread created the window, whose handle never leaves it.
        unsafe { DestroyWindow(self.0) };
    }
}

/// The open clipboard, locked for every other program until it is dropped.
struct Clipboard {
    // The order matters: the clipboard closes first.
    open: Open,
    window: OwnerWindow,
}

/// Closes the clipboard.
struct Open;

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened it.
        unsafe { CloseClipboard() };
    }
}

impl capture::OpenClipboard for Clipboard {
    type Snapshot = Snapshot;

    fn sequence(&self) -> u32 {
        sequence()
    }

    fn owner(&self) -> Option<String> {
        process_of(owner_window()).map(program_of)
    }

    fn is_private(&self) -> bool {
        // The first is Microsoft's; the second is an older convention.
        [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("Clipboard Viewer Ignore"),
        ]
        .into_iter()
        .any(|name| has(registered(name)))
    }

    fn text(&self) -> Result<Option<String>, OsError> {
        if !has(TEXT) {
            return Ok(None);
        }
        let bytes = self.bytes(TEXT)?;
        let units: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .take_while(|unit| *unit != 0)
            .collect();
        Ok(Some(String::from_utf16_lossy(&units)))
    }

    fn snapshot(&self) -> Result<Snapshot, OsError> {
        let mut contents = Vec::new();
        let mut failure = None;
        for format in self.formats()? {
            if !is_memory(format) {
                continue;
            }
            match self.bytes(format) {
                Ok(bytes) => contents.push((format, bytes)),
                // Better no translation than losing the text or the files that the user had copied.
                Err(error) if [TEXT, FILES].contains(&format) => return Err(error),
                Err(error) => failure = Some(error),
            }
        }
        // Some applications announce formats that they then do not deliver. That is no loss next to
        // the text, the files or the image itself.
        match failure {
            Some(error) if !contents.iter().any(|(format, _)| MAIN.contains(format)) => Err(error),
            _ => Ok(Snapshot(contents)),
        }
    }

    fn replace(self, snapshot: &Snapshot) -> Result<u32, OsError> {
        // Everything that can fail for lack of memory comes before the clipboard is emptied.
        let contents = snapshot
            .0
            .iter()
            .map(|(format, bytes)| Ok((*format, GlobalMemory::new(bytes)?)))
            .collect::<Result<Vec<_>, OsError>>()?;
        self.put(contents)?;

        // Closing may still change the number. While our window is the owner, the content is ours.
        let Self { open, window } = self;
        let inside = sequence();
        drop(open);
        let outside = sequence();
        Ok(if owner_window() == window.0 {
            outside
        } else {
            inside
        })
    }
}

impl Clipboard {
    fn formats(&self) -> Result<Vec<u32>, OsError> {
        let mut formats = Vec::new();
        let mut format = 0;
        loop {
            // The end of the list and a failure look the same, except for the error.
            // SAFETY: the clipboard is open, and both calls take plain numbers.
            format = unsafe {
                SetLastError(ERROR_SUCCESS);
                EnumClipboardFormats(format)
            };
            if format != 0 {
                formats.push(format);
                continue;
            }
            // SAFETY: it only reads the error of this thread.
            return match unsafe { GetLastError() } {
                ERROR_SUCCESS => Ok(formats),
                code => Err(OsError::new("EnumClipboardFormats", code)),
            };
        }
    }

    /// Copies the content of a format that is a block of memory.
    fn bytes(&self, format: u32) -> Result<Vec<u8>, OsError> {
        // SAFETY: the clipboard is open. It keeps the memory, valid until it is closed.
        let memory: HANDLE = unsafe { GetClipboardData(format) };
        if memory.is_null() {
            return Err(last_error("GetClipboardData"));
        }
        // SAFETY: the memory is a valid block of the clipboard.
        let size = unsafe { GlobalSize(memory) };
        if size == 0 {
            // A format can be a mere mark without content.
            return Ok(Vec::new());
        }
        // SAFETY: as above.
        let source = unsafe { GlobalLock(memory) };
        if source.is_null() {
            return Err(last_error("GlobalLock"));
        }
        // SAFETY: the locked block has `size` bytes, and nobody can change it while the clipboard
        // is open.
        let bytes = unsafe { std::slice::from_raw_parts(source.cast::<u8>(), size) }.to_vec();
        // SAFETY: it was locked above, and `bytes` is a copy.
        unsafe { GlobalUnlock(memory) };
        Ok(bytes)
    }

    /// Replaces the whole content. It puts every format it can, even if one fails.
    fn put(&self, contents: Vec<(u32, GlobalMemory)>) -> Result<(), OsError> {
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(last_error("EmptyClipboard"));
        }
        let mut result = Ok(());
        for (format, memory) in contents {
            // SAFETY: the clipboard is open and empty, and the memory is a movable, unlocked block.
            if unsafe { SetClipboardData(format, memory.0) }.is_null() {
                result = Err(last_error("SetClipboardData"));
            } else {
                // The clipboard owns it now.
                std::mem::forget(memory);
            }
        }
        result
    }
}

/// A block of memory in the form that the clipboard takes.
struct GlobalMemory(HGLOBAL);

impl GlobalMemory {
    fn new(bytes: &[u8]) -> Result<Self, OsError> {
        // The clipboard rejects blocks without content, so a mark gets one zero.
        // SAFETY: it takes plain numbers.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len().max(1)) };
        if memory.is_null() {
            return Err(last_error("GlobalAlloc"));
        }
        let memory = Self(memory);
        // SAFETY: the block was just allocated.
        let target = unsafe { GlobalLock(memory.0) };
        if target.is_null() {
            return Err(last_error("GlobalLock"));
        }
        // SAFETY: the block has room for all the bytes and is new, so they cannot overlap.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast(), bytes.len()) };
        // SAFETY: it was locked above.
        unsafe { GlobalUnlock(memory.0) };
        Ok(memory)
    }
}

impl Drop for GlobalMemory {
    fn drop(&mut self) {
        // SAFETY: the block is still ours, because giving it to the clipboard forgets this value.
        unsafe { GlobalFree(self.0) };
    }
}

/// The user pressed something since the last call, or holds it, that could make an application copy:
/// a mouse button, Enter, or a key from the space bar to Z, which are the arrows, Insert, Delete,
/// digits and letters. The letter of the hotkey does not count.
fn keys_pressed() -> bool {
    let mut pressed = false;
    for key in [VK_LBUTTON, VK_RBUTTON, VK_RETURN]
        .into_iter()
        .chain(VK_SPACE..=VK_Z)
    {
        // Every key is looked at, because that is what makes Windows forget the press. The top bit
        // means "down" and the lowest one "pressed since the last look", also by injected input
        // too short to be seen while down.
        // SAFETY: it takes a number and only reads the state of that key.
        let state = unsafe { GetAsyncKeyState(key.into()) };
        pressed |= key != VK_Q && state != 0;
    }
    pressed
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: it takes a number and only reads the state of that key; the top bit means "down".
    unsafe { GetAsyncKeyState(key.into()) < 0 }
}

fn key_event(key: VIRTUAL_KEY, flags: u32) -> INPUT {
    let extended = matches!(key, VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN);
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                // Remote desktops and virtual machines look at the scan code.
                // SAFETY: it takes plain numbers.
                wScan: unsafe { MapVirtualKeyW(key.into(), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 },
                ..Default::default()
            },
        },
    }
}

/// Sends the events together, so that no other input gets between them.
fn send(events: &[INPUT]) -> Result<(), OsError> {
    if events.is_empty() {
        return Ok(());
    }
    // SAFETY: the pointer, the count and the size describe the slice.
    let sent = unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent as usize == events.len() {
        Ok(())
    } else {
        Err(last_error("SendInput"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Ole::{CF_GDIOBJFIRST, CF_LOCALE, CF_PRIVATELAST, CF_TEXT};

    #[test]
    fn only_formats_that_are_memory_are_kept() {
        for format in [
            CF_TEXT,
            CF_UNICODETEXT,
            CF_LOCALE,
            CF_DIB,
            CF_DIBV5,
            CF_HDROP,
        ] {
            assert!(is_memory(format.into()), "{format}");
        }
        for format in [
            CF_BITMAP,
            CF_ENHMETAFILE,
            CF_OWNERDISPLAY,
            CF_PRIVATEFIRST,
            CF_PRIVATELAST,
            CF_GDIOBJFIRST,
            CF_GDIOBJLAST,
        ] {
            assert!(!is_memory(format.into()), "{format}");
        }
        assert!(is_memory(registered(w!("HTML Format"))));
        assert!(!is_memory(registered(w!("DataObject"))));
    }
}
