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
pub trait Platform: HotkeySource + SelectionSource + TextClipboard + Desktop {}

impl<T: HotkeySource + SelectionSource + TextClipboard + Desktop> Platform for T {}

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
    /// not react to Ctrl+C or lets an unrelated program copy for it, whose copy then stays on the
    /// clipboard; when the copy carries the mark that password managers use; and when nothing is
    /// sent, because the focus moves meanwhile or the application runs with more rights than this
    /// process, as administrator for example. The text is returned as it was copied, surrounding
    /// whitespace included.
    ///
    /// Call it before showing any window, because the focused application gets the Ctrl+C. Never
    /// call it on the UI thread, because it blocks: up to 2 s until the user has released every
    /// key, 0.3 s for a window to get the focus, 600 ms for the application to copy, about 0.8 s
    /// for each of the two times it reads the clipboard and 3.3 s to restore it, if other programs
    /// keep it locked. There is one exception to these limits: a program that answers but takes
    /// long to deliver what it had copied. Simultaneous calls run one after the other.
    ///
    /// For 5 s after the answer, a thread of this crate undoes copies that the application makes
    /// late. It stops when the user works in that application, because the next copy may be theirs.
    /// What other programs copy meanwhile stays; this program copies with
    /// [`TextClipboard::copy_text`]. The thread ends with the process.
    ///
    /// If the focus is on the console of this program, the Ctrl+C reaches the program itself. The
    /// first Ctrl+C within two seconds is therefore ignored; any other one still ends the program.
    ///
    /// The previous text comes back, or the call fails with
    /// [`SelectionError::ClipboardNotRestored`]. So do images, copied files, HTML, RTF and the
    /// private formats of other applications. These do not:
    /// - metafiles, palettes, and formats that only their owner can draw or free;
    /// - the link to the application that copied, so pasting a live OLE object pastes its content;
    /// - content that is not a block of memory, such as files inside an archive or a remote session.
    ///
    /// Nothing is sent, and the call fails with [`SelectionError::ClipboardUnreadable`], if the text
    /// or the files that are there cannot be read, or if something else cannot and there is no
    /// text, file list or image that can.
    fn selected_text(&self) -> Result<Option<String>, SelectionError>;
}

/// Puts text of this program on the clipboard.
pub trait TextClipboard: Send + Sync {
    /// Replaces the clipboard content with `text`, as the user's own copy.
    ///
    /// Copy with this and not in another way while [`SelectionSource`] is in use. In the 5 s after
    /// a capture, `text` takes the place of what the user had copied: if the application copies
    /// late, `text` comes back. What the user copies afterwards stays. A copy made in another way
    /// could be undone, if it equals the selection.
    ///
    /// After a failure within those 5 s, the earlier content is still protected.
    ///
    /// It waits for a running capture to end, and up to about 0.8 s for other programs that keep
    /// the clipboard locked, so do not call it on the UI thread.
    fn copy_text(&self, text: &str) -> Result<(), CopyTextError>;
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

    /// Shows a hidden window above all the others and gives it the focus, without moving it.
    ///
    /// The result tells whether it got the focus, which Windows can deny while the user works in
    /// another application. `window` and the thread follow the rules of [`Desktop::set_window_rect`].
    ///
    /// If the user goes to a third window meanwhile, the focus stays there.
    fn show_in_front(&self, window: isize) -> Result<bool, OsError>;

    /// Tells which window has the focus, compared with `window`, one of this process. It only
    /// looks, and any thread can call it.
    fn foreground(&self, window: isize) -> Foreground;
}

/// Which window has the focus, as seen from one of this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground {
    /// That window itself.
    This,
    /// Another one, of any program, by its raw `HWND` value.
    Other(isize),
    /// None for the moment, as while the focus moves or the screen is locked.
    Nobody,
    /// That window does not exist any more.
    Gone,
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
                "{HOTKEY} was held down for too long; release the keys and try again. If you are \
                 not holding any, press and release Ctrl, Shift, Alt and Windows first"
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

/// The text could not be put on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyTextError {
    /// Another program kept the clipboard locked. Its content has not changed.
    ClipboardBusy,
    /// The earlier content may be gone too, unless a capture has just ended.
    Os(OsError),
}

impl fmt::Display for CopyTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClipboardBusy => {
                f.write_str("another program is using the clipboard; try again in a moment")
            }
            Self::Os(error) => write!(f, "the text could not be copied: {error}"),
        }
    }
}

impl std::error::Error for CopyTextError {}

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

/// Shows an error in a window of its own and waits until the user closes it.
///
/// It needs nothing but the system, so it also works when the user interface cannot start. On
/// systems without an integration it does nothing.
pub fn show_error(title: &str, message: &str) {
    #[cfg(windows)]
    windows::show_error(title, message);
    #[cfg(not(windows))]
    let _ = (title, message);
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
