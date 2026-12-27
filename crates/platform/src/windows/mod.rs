//! The Windows implementation, on plain Win32 calls.
#![warn(clippy::undocumented_unsafe_blocks)]

mod desktop;
mod hotkey;
mod process;
mod selection;

use windows_sys::Win32::Foundation::GetLastError;

use crate::OsError;

pub(crate) struct Windows;

/// The error of the Win32 call that just failed on this thread.
fn last_error(operation: &'static str) -> OsError {
    // SAFETY: it takes nothing and only reads a value of this thread.
    OsError::new(operation, unsafe { GetLastError() })
}
