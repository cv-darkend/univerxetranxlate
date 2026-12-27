//! The clipboard and the keyboard for [`capture`].

use std::ptr::{null, null_mut};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{
    CF_BITMAP, CF_DSPBITMAP, CF_DSPENHMETAFILE, CF_DSPMETAFILEPICT, CF_ENHMETAFILE, CF_GDIOBJLAST,
    CF_METAFILEPICT, CF_OWNERDISPLAY, CF_PALETTE, CF_PRIVATEFIRST, CF_UNICODETEXT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_C, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_Q, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};
use windows_sys::w;

use super::{Windows, console, last_error};
use crate::capture::{CaptureSystem, Fault, capture};
use crate::{OsError, SelectionError, SelectionSource};

const TEXT: u32 = CF_UNICODETEXT as u32;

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

impl SelectionSource for Windows {
    fn selected_text(&self) -> Result<Option<String>, SelectionError> {
        // Two captures at once would each take the other's copy for the user's clipboard.
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);

        capture(&mut Session {
            window: OwnerWindow::new().map_err(SelectionError::ClipboardUnreadable)?,
            start: Instant::now(),
        })
    }
}

/// One capture.
struct Session {
    window: OwnerWindow,
    start: Instant,
}

/// The content of each format, in the order of the clipboard.
struct Snapshot(Vec<(u32, Vec<u8>)>);

impl CaptureSystem for Session {
    type Snapshot = Snapshot;

    fn hotkey_is_down(&mut self) -> bool {
        is_down(VK_Q)
    }

    fn snapshot(&mut self) -> Result<(Snapshot, u32), Fault> {
        let clipboard = Clipboard::open(&self.window)?;
        let mut contents = Vec::new();
        for format in clipboard.formats().map_err(Fault::Failed)? {
            if !is_memory(format) {
                continue;
            }
            match clipboard.bytes(format) {
                Ok(bytes) => contents.push((format, bytes)),
                // Better no translation than losing the text that the user had copied.
                Err(error) if format == TEXT => return Err(Fault::Failed(error)),
                // Some applications announce formats that they then do not deliver.
                Err(_) => {}
            }
        }
        // Reading can make the owner deliver content, which changes the number, so it goes last.
        Ok((Snapshot(contents), self.sequence()))
    }

    fn sequence(&mut self) -> u32 {
        // SAFETY: it takes nothing and only reads a counter.
        unsafe { GetClipboardSequenceNumber() }
    }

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
        sent
    }

    fn read_text(&mut self) -> Result<Option<String>, Fault> {
        let clipboard = Clipboard::open(&self.window)?;
        // SAFETY: it takes a number and only looks.
        if unsafe { IsClipboardFormatAvailable(TEXT) } == 0 {
            return Ok(None);
        }
        let bytes = clipboard.bytes(TEXT).map_err(Fault::Failed)?;
        let units: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .take_while(|unit| *unit != 0)
            .collect();
        Ok(Some(String::from_utf16_lossy(&units)))
    }

    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), Fault> {
        // Everything that can fail for lack of memory comes before the clipboard is emptied.
        let contents = snapshot
            .0
            .iter()
            .map(|(format, bytes)| Ok((*format, GlobalMemory::new(bytes)?)))
            .collect::<Result<Vec<_>, OsError>>()
            .map_err(Fault::Failed)?;
        let clipboard = Clipboard::open(&self.window)?;
        clipboard.replace(contents).map_err(Fault::Failed)
    }

    fn now(&mut self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&mut self, time: Duration) {
        thread::sleep(time);
    }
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
    // SAFETY: both names are constants that end in zero.
    let ole = unsafe {
        [
            RegisterClipboardFormatW(w!("DataObject")),
            RegisterClipboardFormatW(w!("Ole Private Data")),
        ]
    };
    // From the first private format to the last GDI object, only the owner knows what they are.
    let private = u32::from(CF_PRIVATEFIRST)..=u32::from(CF_GDIOBJLAST);
    !HANDLES.map(u32::from).contains(&format)
        && !private.contains(&format)
        && !ole.contains(&format)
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
struct Clipboard;

impl Clipboard {
    fn open(window: &OwnerWindow) -> Result<Self, Fault> {
        // SAFETY: the window belongs to this thread and outlives the call.
        if unsafe { OpenClipboard(window.0) } == 0 {
            return Err(Fault::Busy);
        }
        Ok(Self)
    }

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
    fn replace(&self, contents: Vec<(u32, GlobalMemory)>) -> Result<(), OsError> {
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

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: this thread opened it.
        unsafe { CloseClipboard() };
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
    use windows_sys::Win32::System::Ole::{
        CF_DIB, CF_DIBV5, CF_GDIOBJFIRST, CF_HDROP, CF_LOCALE, CF_PRIVATELAST, CF_TEXT,
    };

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
        // SAFETY: both names are constants that end in zero.
        let (html, ole) = unsafe {
            (
                RegisterClipboardFormatW(w!("HTML Format")),
                RegisterClipboardFormatW(w!("DataObject")),
            )
        };
        assert!(is_memory(html));
        assert!(!is_memory(ole));
    }
}
