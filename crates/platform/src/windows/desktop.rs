//! The cursor, its monitor, and the place of a window.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor,
    MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, SendInput};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, USER_DEFAULT_SCREEN_DPI,
};

use super::{Windows, last_error};
use crate::{CursorMonitor, Desktop, Foreground, OsError, PhysicalPoint, PhysicalRect};

impl Desktop for Windows {
    fn cursor_monitor(&self) -> Result<CursorMonitor, OsError> {
        let _pixels = PhysicalPixels::enter()?;
        let mut cursor = POINT::default();
        // SAFETY: the point is a local that the call fills in.
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return Err(last_error("GetCursorPos"));
        }
        // SAFETY: it takes plain values. With this flag there is always a monitor.
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure is a local that states its own size.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return Err(last_error("GetMonitorInfoW"));
        }
        let (mut dpi, mut dpi_y) = (0, 0);
        // SAFETY: both numbers are locals that the call fills in.
        let result = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) };
        if result < 0 {
            return Err(OsError::new("GetDpiForMonitor", result.cast_unsigned()));
        }
        Ok(CursorMonitor {
            name: None,
            cursor: PhysicalPoint {
                x: cursor.x,
                y: cursor.y,
            },
            work_area: rect_from(info.rcWork),
            // Windows always gives the same value for both axes.
            scale: dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32,
        })
    }

    fn set_window_rect(&self, window: isize, rect: PhysicalRect) -> Result<PhysicalRect, OsError> {
        let _pixels = PhysicalPixels::enter()?;
        let window = window as HWND;
        let mut actual = move_window(window, rect)?;
        // Arriving at a monitor with another DPI makes a window resize itself. Once it is there,
        // the same rectangle stays.
        if actual != rect {
            actual = move_window(window, rect)?;
        }
        Ok(actual)
    }

    fn show_in_front(&self, window: isize) -> Result<bool, OsError> {
        let window = window as HWND;
        let mut before = Before::now();
        // It gets the focus only afterwards: showing it runs its procedure, which can draw, and the
        // user may go elsewhere meanwhile.
        // SAFETY: Windows checks the handle and fails if it is not a window.
        let shown = unsafe {
            SetWindowPos(
                window,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            )
        };
        if shown == 0 {
            return Err(last_error("SetWindowPos"));
        }
        if before.is_left(Before::now().0, window) {
            return Ok(false);
        }
        if take_focus(window) {
            return Ok(true);
        }
        if before.is_left(Before::now().0, window) {
            return Ok(false);
        }
        // Windows lets a process take the foreground once it has sent the last input.
        // SAFETY: a zeroed input is a mouse event without movement, and the size describes it.
        unsafe { SendInput(1, &INPUT::default(), size_of::<INPUT>() as i32) };
        Ok(take_focus(window))
    }

    fn foreground(&self, window: isize) -> Foreground {
        let window = window as HWND;
        let mut process = 0;
        // SAFETY: Windows checks the handle and gives no thread if it is not a window. The number
        // is a local, and the last call takes nothing.
        let (thread, now) = unsafe {
            (
                GetWindowThreadProcessId(window, &mut process),
                GetForegroundWindow(),
            )
        };
        // Windows can give the handle to a window of another program later.
        if thread == 0 || process != std::process::id() {
            Foreground::Gone
        } else if now.is_null() {
            Foreground::Nobody
        } else if now == window {
            Foreground::This
        } else {
            Foreground::Other(now as isize)
        }
    }
}

/// Where the focus was before a window shows, to notice when the user goes elsewhere meanwhile.
struct Before(HWND);

impl Before {
    fn now() -> Self {
        // SAFETY: it takes nothing.
        Self(unsafe { GetForegroundWindow() })
    }

    /// Whether the focus `now` is neither there nor on the new `window`. While it moves there is
    /// none, so that counts as well. If there was none before, the first window that gets it is
    /// where the user was.
    fn is_left(&mut self, now: HWND, window: HWND) -> bool {
        if self.0.is_null() && now != window {
            self.0 = now;
        }
        now != self.0 && now != window
    }
}

fn take_focus(window: HWND) -> bool {
    // SAFETY: Windows checks the handle; the second call takes nothing.
    unsafe {
        SetForegroundWindow(window);
        GetForegroundWindow() == window
    }
}

/// Moves the window once and returns where it ended up.
fn move_window(window: HWND, rect: PhysicalRect) -> Result<PhysicalRect, OsError> {
    // SAFETY: Windows checks the handle and fails if it is not a window.
    let moved = unsafe {
        SetWindowPos(
            window,
            null_mut(),
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
        )
    };
    if moved == 0 {
        return Err(last_error("SetWindowPos"));
    }
    let mut actual = RECT::default();
    // SAFETY: Windows checks the handle, and the rectangle is a local that the call fills in.
    if unsafe { GetWindowRect(window, &mut actual) } == 0 {
        return Err(last_error("GetWindowRect"));
    }
    Ok(rect_from(actual))
}

fn rect_from(rect: RECT) -> PhysicalRect {
    PhysicalRect {
        x: rect.left,
        y: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

/// Makes this thread use physical pixels, whatever the process is set to, until it is dropped.
struct PhysicalPixels {
    previous: DPI_AWARENESS_CONTEXT,
}

impl PhysicalPixels {
    fn enter() -> Result<Self, OsError> {
        // SAFETY: the argument is one of the constants that Windows defines.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.is_null() {
            return Err(last_error("SetThreadDpiAwarenessContext"));
        }
        Ok(Self { previous })
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        // SAFETY: the value came from the same function on this thread.
        unsafe { SetThreadDpiAwarenessContext(self.previous) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_is_elsewhere_only_in_a_third_window_or_while_the_focus_moves() {
        let [window, application, another] = [1, 2, 3].map(|handle: isize| handle as HWND);
        let is_left = |before, now| Before(before).is_left(now, window);
        assert!(!is_left(application, application));
        assert!(!is_left(application, window));
        assert!(is_left(application, another));
        assert!(is_left(application, null_mut()));
    }

    #[test]
    fn without_a_focus_the_first_window_that_gets_it_is_where_the_user_was() {
        let [window, application, another] = [1, 2, 3].map(|handle: isize| handle as HWND);
        let mut before = Before(null_mut());
        assert!(!before.is_left(null_mut(), window));
        assert!(!before.is_left(window, window));
        assert!(!before.is_left(application, window));
        assert!(!before.is_left(application, window));
        assert!(before.is_left(another, window));
    }
}
