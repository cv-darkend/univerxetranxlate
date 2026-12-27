//! The Ctrl+C of a capture when the focus is on the console of this program, where it would end
//! the program instead of copying.

use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FALSE, TRUE};
use windows_sys::Win32::System::Console::{CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows_sys::core::BOOL;

use super::last_error;
use crate::OsError;

/// How long the console may take to deliver it.
const DELIVERY: Duration = Duration::from_secs(2);

/// When the capture sent a Ctrl+C that has not come back.
static OWN_COPY: Mutex<Option<Instant>> = Mutex::new(None);

/// Ignores the next Ctrl+C of the console. Call it right before sending the keys.
pub(super) fn expect_own_copy() -> Result<(), OsError> {
    static INSTALL: Once = Once::new();
    let mut result = Ok(());
    INSTALL.call_once(|| {
        // SAFETY: the function has the signature that Windows expects and exists forever.
        if unsafe { SetConsoleCtrlHandler(Some(on_control), TRUE) } == 0 {
            result = Err(last_error("SetConsoleCtrlHandler"));
        }
    });
    *OWN_COPY.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    result
}

/// Windows calls it on a thread of its own. `FALSE` leaves the event to the next handler, and in
/// the end to Windows, which ends the program.
unsafe extern "system" fn on_control(event: u32) -> BOOL {
    if event != CTRL_C_EVENT {
        return FALSE;
    }
    let sent = OWN_COPY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    sent.is_some_and(|sent| sent.elapsed() < DELIVERY).into()
}
