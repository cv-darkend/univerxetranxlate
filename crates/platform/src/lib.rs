//! Operating system integration of univerxetranxlate: the global hotkey, the text selected in
//! another application, and where to put a window.
//!
//! [`native`] gives the implementation for the running system. Windows is the first supported one;
//! every other one gets [`UnsupportedPlatform`].
//!
//! Selected and clipboard text is only ever returned by [`SelectionSource::selected_text`]: this
//! crate writes no logs, and no error can carry it.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

#[cfg(any(windows, test))]
mod capture;
#[cfg(windows)]
mod windows;

/// The hotkey as people read it.
pub const HOTKEY: &str = "Ctrl+Q";

/// Everything this crate offers, for [`native`].
pub trait Platform: HotkeySource + SelectionSource + Desktop {}

impl<T: HotkeySource + SelectionSource + Desktop> Platform for T {}

/// Registers the global hotkey.
pub trait HotkeySource: Send + Sync {
    /// Makes [`HOTKEY`] call `on_press` from any application, until the result is dropped.
    ///
    /// `on_press` runs once per press (holding the keys does not repeat it) on a thread of its own.
    /// It should only hand the press over, for example to a channel: while it runs, the next
    /// presses wait. A panic in it is reported as usual and does not end the registration.
    fn register_hotkey(
        &self,
        on_press: Box<dyn FnMut() + Send>,
    ) -> Result<HotkeyRegistration, HotkeyError>;
}

/// Reads the text selected in the application that has the focus.
pub trait SelectionSource: Send + Sync {
    /// Copies the selected text through the clipboard and puts the clipboard back.
    ///
    /// `Ok(None)` means that no text was selected. It is also the result when the application does
    /// not react to Ctrl+C, as elevated windows do not. The text is returned as it was copied,
    /// surrounding whitespace included.
    ///
    /// Call it before showing any window, because the focused application gets the Ctrl+C. Never
    /// call it on the UI thread, because it blocks: up to 2 s until the user has released every
    /// key, 600 ms for the application to copy, about 0.8 s for each of the two times it reads the
    /// clipboard and 3.3 s to restore it, if other programs keep it locked. There is one exception
    /// to these limits: a program that answers but takes long to deliver what it had copied.
    /// Simultaneous calls run one after the other.
    ///
    /// For 5 s after the answer, a thread of this crate undoes copies that the application makes
    /// late. It stops when the user works in that application or another program copies something,
    /// because that content is theirs. It ends with the process.
    ///
    /// The previous text comes back, or the call fails with
    /// [`SelectionError::ClipboardNotRestored`]. So do images, copied files, HTML, RTF and the
    /// private formats of other applications. These do not:
    /// - metafiles, palettes, and formats that only their owner can draw or free;
    /// - the link to the application that copied, so pasting a live OLE object pastes its content;
    /// - content that is not a block of memory, such as files inside an archive or a remote session.
    fn selected_text(&self) -> Result<Option<String>, SelectionError>;
}

/// Finds the cursor and places windows. All coordinates are physical pixels of the virtual screen,
/// whatever DPI awareness the process has; they are negative left of or above the main monitor.
pub trait Desktop: Send + Sync {
    /// The cursor and the monitor it is on.
    fn cursor_monitor(&self) -> Result<CursorMonitor, OsError>;

    /// Moves and resizes a window, frame included, without activating it or changing its order.
    ///
    /// `window` is the raw `HWND` value. The result is the rectangle the window really has now,
    /// which differs from `rect` only if the window itself limits its size.
    ///
    /// The window's procedure runs during the call. From another thread it blocks until the thread
    /// of the window answers; on that thread, call it when no state that the procedure needs is
    /// borrowed.
    fn set_window_rect(&self, window: isize, rect: PhysicalRect) -> Result<PhysicalRect, OsError>;
}

/// A point in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalPoint {
    pub x: i32,
    pub y: i32,
}

/// A rectangle in physical pixels, from its top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The monitor under the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorMonitor {
    pub cursor: PhysicalPoint,
    /// The monitor without the taskbar and other docked bars.
    pub work_area: PhysicalRect,
    /// Physical pixels per logical pixel: 1.0 at 96 DPI, 1.5 at 144 DPI.
    pub scale: f32,
}

/// Keeps the hotkey registered; dropping it frees the hotkey for other programs.
///
/// Dropping waits for a running `on_press` to return, so `on_press` must not wait for the thread
/// that drops this.
#[must_use = "dropping it unregisters the hotkey"]
pub struct HotkeyRegistration {
    _guard: Box<dyn Any + Send>,
}

impl HotkeyRegistration {
    /// Wraps whatever unregisters the hotkey when it is dropped.
    pub fn new(guard: impl Any + Send) -> Self {
        Self {
            _guard: Box::new(guard),
        }
    }
}

impl fmt::Debug for HotkeyRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HotkeyRegistration")
    }
}

/// An operating system call failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsError {
    operation: &'static str,
    code: u32,
}

impl OsError {
    pub fn new(operation: &'static str, code: u32) -> Self {
        Self { operation, code }
    }
}

impl fmt::Display for OsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} failed with system error {}",
            self.operation, self.code
        )
    }
}

impl std::error::Error for OsError {}

/// The hotkey could not be registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyError {
    /// Another program, or another copy of this one, has it.
    AlreadyOwned,
    Os(OsError),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyOwned => write!(
                f,
                "{HOTKEY} is already used by another program; close that program or change its \
                 shortcut, then start univerxetranxlate again"
            ),
            Self::Os(error) => write!(f, "{HOTKEY} could not be registered: {error}"),
        }
    }
}

impl std::error::Error for HotkeyError {}

/// The selected text could not be read. Not selecting any text is not an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionError {
    /// The user kept the letter or a modifier down. Copying then could type over the selection.
    HotkeyHeld,
    /// Another program kept the clipboard locked.
    ClipboardBusy,
    ClipboardUnreadable(OsError),
    CopyNotSent(OsError),
    /// The user's earlier clipboard content is lost.
    ClipboardNotRestored,
}

impl fmt::Display for SelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HotkeyHeld => write!(
                f,
                "{HOTKEY} was held down for too long; release the keys and try again"
            ),
            Self::ClipboardBusy => {
                f.write_str("another program is using the clipboard; try again in a moment")
            }
            Self::ClipboardUnreadable(error) => {
                write!(f, "the clipboard could not be read: {error}")
            }
            Self::CopyNotSent(error) => write!(f, "the selection could not be copied: {error}"),
            Self::ClipboardNotRestored => f.write_str(
                "the clipboard could not be restored; what you had copied before may be lost",
            ),
        }
    }
}

impl std::error::Error for SelectionError {}

/// The operating system has no integration yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedPlatform {
    os: String,
}

impl fmt::Display for UnsupportedPlatform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} is not supported yet; only Windows is", self.os)
    }
}

impl std::error::Error for UnsupportedPlatform {}

/// The implementation for the running system.
pub fn native() -> Result<Arc<dyn Platform>, UnsupportedPlatform> {
    ensure_supported()?;
    #[cfg(windows)]
    return Ok(Arc::new(windows::Windows));
    #[cfg(not(windows))]
    unreachable!("only Windows is supported")
}

/// Checks that this system can run the hotkey and read the selected text.
pub fn ensure_supported() -> Result<(), UnsupportedPlatform> {
    support_for(std::env::consts::OS)
}

fn support_for(os: &str) -> Result<(), UnsupportedPlatform> {
    match os {
        "windows" => Ok(()),
        _ => Err(UnsupportedPlatform { os: os.to_owned() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_supported() {
        assert_eq!(support_for("windows"), Ok(()));
    }

    #[test]
    fn other_systems_say_they_are_not_supported_yet() {
        for os in ["linux", "macos"] {
            let error = support_for(os).expect_err(os);
            assert_eq!(
                error.to_string(),
                format!("{os} is not supported yet; only Windows is")
            );
        }
    }

    #[test]
    fn the_running_system_is_the_one_checked() {
        assert_eq!(ensure_supported().is_ok(), cfg!(windows));
        assert_eq!(native().err(), ensure_supported().err());
    }

    #[test]
    fn a_hotkey_owned_by_another_program_has_its_own_message() {
        assert_eq!(
            HotkeyError::AlreadyOwned.to_string(),
            "Ctrl+Q is already used by another program; close that program or change its \
             shortcut, then start univerxetranxlate again"
        );
        assert_eq!(
            HotkeyError::Os(OsError::new("RegisterHotKey", 5)).to_string(),
            "Ctrl+Q could not be registered: RegisterHotKey failed with system error 5"
        );
    }
}
