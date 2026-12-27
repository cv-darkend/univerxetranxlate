//! The user interface of the running program, on GPUI.

use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, AsyncApp, Task, Window, WindowHandle, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use univerxetranxlate_platform::{CursorMonitor, OsError, PhysicalRect, Platform};

use crate::popup::{self, Copier, Popup};
use crate::session::{Content, Screen, copy_translation, popup_rect, try_until};

#[derive(Clone)]
pub struct GpuiScreen {
    pub cx: AsyncApp,
    pub platform: Arc<dyn Platform>,
}

/// How long Windows may deny the focus to a new popup, for example while a menu is open. After
/// that a click on the popup still gives it the focus.
const FOCUS_ATTEMPTS: u32 = 20;
const FOCUS_PAUSE: Duration = Duration::from_millis(100);
/// How long the window of a closed popup may take to go. GPUI destroys it in a later task.
const CLOSE_ATTEMPTS: u32 = 50;
const CLOSE_PAUSE: Duration = Duration::from_millis(10);

#[derive(Clone, Copy)]
pub struct OpenPopup {
    window: WindowHandle<Popup>,
    /// Nothing if GPUI had to show it.
    shown: Option<Shown>,
}

/// A window that was shown without GPUI.
#[derive(Clone, Copy)]
struct Shown {
    handle: isize,
    rect: PhysicalRect,
    focused: bool,
}

impl Screen for GpuiScreen {
    type Popup = OpenPopup;

    async fn background<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static) -> R {
        self.cx.background_spawn(async move { work() }).await
    }

    async fn open(
        &self,
        content: Content,
        monitor: Option<CursorMonitor>,
        on_close: impl FnOnce() + 'static,
    ) -> Result<OpenPopup, String> {
        let screen = self.clone();
        let copier: Copier = Box::new(move |text| {
            let screen = screen.clone();
            Box::pin(
                async move { copy_translation(&screen, Arc::clone(&screen.platform), text).await },
            )
        });
        // It stays hidden until it is in its place.
        let window = self.cx.update(|cx| {
            let size = size(px(popup::WIDTH), px(popup::HEIGHT));
            popup::open(size, false, cx, |window, cx| {
                cx.new(|cx| Popup::new(content, copier, on_close, window, cx))
            })
        });
        let window = window.await.map_err(|error| format!("{error:#}"))?;

        let mut cx = self.cx.clone();
        let handle = window.update(&mut cx, |_, window, _| native_handle(window));
        let shown = handle
            .ok()
            .flatten()
            .zip(monitor)
            .and_then(|(handle, monitor)| {
                let rect = popup_rect(&monitor, popup::WIDTH, popup::HEIGHT);
                self.show_at(handle, rect).ok()
            });
        match shown {
            Some(shown) if shown.focused => {}
            Some(shown) => self.ask_for_focus_again(window, shown.handle),
            None => {
                // GPUI shows it in the middle of the main monitor. An error means that it is
                // closed.
                let _ = window.update(&mut cx, |_, window, _| window.activate_window());
            }
        }
        Ok(OpenPopup { window, shown })
    }

    fn show(&self, popup: OpenPopup, content: Content) {
        // An error means that the user has closed it.
        let _ = popup
            .window
            .update(&mut self.cx.clone(), |popup, _, cx| popup.show(content, cx));
    }

    async fn close(&self, popup: OpenPopup) {
        let _ = popup
            .window
            .update(&mut self.cx.clone(), |_, window, _| window.remove_window());
        let is_gone = || {
            // Leaving it where it is changes nothing, and fails once the window does not exist.
            popup.shown.is_none_or(|Shown { handle, rect, .. }| {
                self.platform.set_window_rect(handle, rect).is_err()
            })
        };
        try_until(CLOSE_ATTEMPTS, || self.pause(CLOSE_PAUSE), is_gone).await;
    }
}

impl GpuiScreen {
    /// Places and shows a window without GPUI, which puts borderless windows a bit off and can
    /// scale them twice. The window's procedure runs meanwhile, so nothing of GPUI may be borrowed.
    fn show_at(&self, handle: isize, rect: PhysicalRect) -> Result<Shown, OsError> {
        self.platform.set_window_rect(handle, rect)?;
        let focused = self.platform.show_in_front(handle)?;
        // A window that was hidden may only now take the scale of its monitor, and resize itself.
        let rect = self.platform.set_window_rect(handle, rect)?;
        Ok(Shown {
            handle,
            rect,
            focused,
        })
    }

    /// Without the focus, Esc and a click elsewhere do not reach the popup; only its button does.
    fn ask_for_focus_again(&self, window: WindowHandle<Popup>, handle: isize) {
        let screen = self.clone();
        let task = async move |cx: &mut AsyncApp| {
            let pause = || screen.pause(FOCUS_PAUSE);
            let is_closed_or_focused = || {
                window.update(cx, |_, _, _| ()).is_err()
                    || screen.platform.show_in_front(handle).unwrap_or(true)
            };
            try_until(FOCUS_ATTEMPTS, pause, is_closed_or_focused).await;
        };
        self.cx.spawn(task).detach();
    }

    fn pause(&self, duration: Duration) -> Task<()> {
        self.cx.background_executor().timer(duration)
    }
}

/// The `HWND` of a window; nothing on other systems.
fn native_handle(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}
