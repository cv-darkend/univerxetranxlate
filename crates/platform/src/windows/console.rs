//! The Ctrl+C of a capture when the focus is on the console of this program, where it would end
//! the program instead of copying.

use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FALSE, HWND, TRUE};
use windows_sys::Win32::System::Console::{CTRL_C_EVENT, GetConsoleWindow, SetConsoleCtrlHandler};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOTOWNER, GetAncestor, GetClassNameW, GetForegroundWindow,
};
use windows_sys::core::BOOL;

use super::last_error;
use crate::OsError;

/// How long the console may take to deliver it.
const DELIVERY: Duration = Duration::from_secs(2);

/// When the capture sent a Ctrl+C that has not come back.
static OWN_COPY: Mutex<Option<Instant>> = Mutex::new(None);

/// Ignores the next Ctrl+C of the console, if the keys can reach it. Call it right before sending
/// them.
pub(super) fn expect_own_copy() -> Result<(), OsError> {
    if !Focus::now().may_be_on_console() {
        return Ok(());
    }
    install_handler()?;
    *lock(&OWN_COPY) = Some(Instant::now());
    Ok(())
}

/// Does nothing once it has worked.
fn install_handler() -> Result<(), OsError> {
    static INSTALLED: Mutex<bool> = Mutex::new(false);
    let mut installed = lock(&INSTALLED);
    if !*installed {
        // SAFETY: the function has the signature that Windows expects and exists forever.
        if unsafe { SetConsoleCtrlHandler(Some(on_control), TRUE) } == 0 {
            return Err(last_error("SetConsoleCtrlHandler"));
        }
        *installed = true;
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Which window gets the keys, and which one shows the console of this program.
struct Focus {
    foreground: HWND,
    /// Null if it is not known.
    console: HWND,
}

impl Focus {
    fn now() -> Self {
        // SAFETY: none of these calls takes a pointer from here, except for the buffer, which is
        // as long as stated. Windows checks the handles, null included.
        unsafe {
            // In Windows Terminal this is a stand-in that is never seen, and the window of the
            // terminal owns it. A classic console window owns itself.
            let mut console = GetAncestor(GetConsoleWindow(), GA_ROOTOWNER);
            let mut class = [0; 32];
            let length = GetClassNameW(console, class.as_mut_ptr(), class.len() as i32);
            // Other terminals can leave the stand-in without an owner.
            if String::from_utf16_lossy(&class[..length as usize]) == "PseudoConsoleWindow" {
                console = null_mut();
            }
            Self {
                foreground: GetForegroundWindow(),
                console,
            }
        }
    }

    /// When in doubt it says yes: ignoring one Ctrl+C of the user is better than ending the
    /// program because of a capture.
    fn may_be_on_console(&self) -> bool {
        self.console.is_null() || self.console == self.foreground
    }
}

/// Windows calls it on a thread of its own. `FALSE` leaves the event to the next handler, and in
/// the end to Windows, which ends the program.
unsafe extern "system" fn on_control(event: u32) -> BOOL {
    if event != CTRL_C_EVENT {
        return FALSE;
    }
    let sent = lock(&OWN_COPY).take();
    sent.is_some_and(|sent| sent.elapsed() < DELIVERY).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_capture_that_can_reach_the_console_is_expected_there() {
        let (console, other) = (1 as HWND, 2 as HWND);
        let may_be_on_console = |foreground, console| {
            Focus {
                foreground,
                console,
            }
            .may_be_on_console()
        };
        assert!(may_be_on_console(console, console));
        assert!(!may_be_on_console(other, console));
        assert!(!may_be_on_console(null_mut(), console));
        assert!(may_be_on_console(other, null_mut()), "it is not known");
    }
}
