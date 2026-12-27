//! The global hotkey: a thread that owns the registration and its message loop.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_Q,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

use super::{Windows, last_error};
use crate::{HotkeyError, HotkeyRegistration, HotkeySource, OsError};

/// Identifies the hotkey within its thread.
const HOTKEY_ID: i32 = 1;

impl HotkeySource for Windows {
    fn register_hotkey(
        &self,
        on_press: Box<dyn FnMut() + Send>,
    ) -> Result<HotkeyRegistration, HotkeyError> {
        let (ready, is_ready) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopped);
        let thread = thread::Builder::new()
            .name("hotkey".to_owned())
            .spawn(move || run(on_press, &ready, &stopped))
            .map_err(|error| {
                let code = error.raw_os_error().unwrap_or_default().cast_unsigned();
                HotkeyError::Os(OsError::new("CreateThread", code))
            })?;
        let thread_id = is_ready
            .recv()
            .expect("the hotkey thread always reports before it ends")?;
        Ok(HotkeyRegistration::new(HotkeyThread {
            thread_id,
            stop,
            thread: Some(thread),
        }))
    }
}

/// Ends the thread, which unregisters the hotkey on its way out.
struct HotkeyThread {
    thread_id: u32,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for HotkeyThread {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Presses that already wait must not arrive any more, so this does not go through the queue.
        self.stop.store(true, Ordering::SeqCst);
        // `on_press` itself may drop the registration. The thread stops when it returns, and a
        // thread cannot wait for itself.
        if thread.thread().id() == thread::current().id() {
            return;
        }
        // The message only wakes the thread. Posting fails while its queue is full, which ends
        // because the thread is reading it, and once the thread has ended.
        while !thread.is_finished() {
            // SAFETY: the message carries no pointers, and the open thread handle keeps the
            // identifier from being given to another thread.
            if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = thread.join();
    }
}

/// The registration, which belongs to the thread that made it.
struct Registered;

impl Registered {
    fn new() -> Result<Self, HotkeyError> {
        // SAFETY: without a window, the presses go to the message queue of this thread.
        let registered = unsafe {
            RegisterHotKey(
                null_mut(),
                HOTKEY_ID,
                MOD_CONTROL | MOD_NOREPEAT,
                VK_Q.into(),
            )
        };
        if registered != 0 {
            return Ok(Self);
        }
        let error = last_error("RegisterHotKey");
        Err(if error.code == ERROR_HOTKEY_ALREADY_REGISTERED {
            HotkeyError::AlreadyOwned
        } else {
            HotkeyError::Os(error)
        })
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        // SAFETY: this thread registered that identifier without a window.
        unsafe { UnregisterHotKey(null_mut(), HOTKEY_ID) };
    }
}

fn run(
    mut on_press: Box<dyn FnMut() + Send>,
    ready: &mpsc::Sender<Result<u32, HotkeyError>>,
    stopped: &AtomicBool,
) {
    let mut message = MSG::default();
    // SAFETY: the message is a local. Looking for one creates the queue, so that a request to stop
    // cannot arrive before it exists.
    unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };

    let _registered = match Registered::new() {
        Ok(registered) => registered,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    // SAFETY: it takes nothing and only reads the identity of this thread.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));

    // The check comes twice: a press may drop the registration, and presses may already wait when
    // another thread drops it.
    let stopped = || stopped.load(Ordering::SeqCst);
    // SAFETY: the message is a local. The result is 0 for WM_QUIT and -1 for an error.
    while !stopped() && unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
        if message.message == WM_HOTKEY && !stopped() {
            // The panic hook has already reported a panic. The hotkey stays, because a registration
            // that looks alive and does nothing would be worse.
            let _ = catch_unwind(AssertUnwindSafe(&mut on_press));
        }
    }
}
