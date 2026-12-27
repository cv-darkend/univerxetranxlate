//! The Windows implementation, on plain Win32 calls.
#![warn(clippy::undocumented_unsafe_blocks)]

mod console;
mod desktop;
mod hotkey;
mod process;
mod selection;

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
};

use crate::OsError;

pub(crate) struct Windows;

/// The error of the Win32 call that just failed on this thread.
fn last_error(operation: &'static str) -> OsError {
    // SAFETY: it takes nothing and only reads a value of this thread.
    OsError::new(operation, unsafe { GetLastError() })
}

pub(crate) fn show_error(title: &str, message: &str) {
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (title, message) = (wide(title), wide(message));
    // SAFETY: both texts end in zero and outlive the call, and the box needs no owner.
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
}
