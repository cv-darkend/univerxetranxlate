//! The user interface of the running program, on GPUI.

use std::sync::Arc;

use gpui::{AppContext, AsyncApp, Window, WindowHandle, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use univerxetranxlate_platform::{CursorMonitor, OsError, PhysicalRect, Platform};

use crate::popup::{self, Popup};
use crate::session::{Content, Screen, popup_rect};

pub struct GpuiScreen {
    pub cx: AsyncApp,
    pub platform: Arc<dyn Platform>,
}

impl Screen for GpuiScreen {
    type Popup = WindowHandle<Popup>;

    async fn background<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static) -> R {
        self.cx.background_spawn(async move { work() }).await
    }

    async fn open(
        &self,
        content: Content,
        monitor: Option<CursorMonitor>,
    ) -> Result<Self::Popup, String> {
        // It stays hidden until it is in its place.
        let window = self.cx.update(|cx| {
            let size = size(px(popup::WIDTH), px(popup::HEIGHT));
            popup::open(size, false, cx, |window, cx| {
                cx.new(|cx| Popup::new(content, window, cx))
            })
        });
        let window = window.await.map_err(|error| format!("{error:#}"))?;

        let mut cx = self.cx.clone();
        let handle = window.update(&mut cx, |_, window, _| native_handle(window));
        let placed = match (handle, monitor) {
            (Ok(Some(handle)), Some(monitor)) => {
                let rect = popup_rect(&monitor, popup::WIDTH, popup::HEIGHT);
                self.show_at(handle, rect).is_ok()
            }
            _ => false,
        };
        if !placed {
            // GPUI shows it in the middle of the main monitor. An error means that it is closed.
            let _ = window.update(&mut cx, |_, window, _| window.activate_window());
        }
        Ok(window)
    }

    fn show(&self, popup: &Self::Popup, content: Content) {
        // An error means that the user has closed it.
        let _ = popup.update(&mut self.cx.clone(), |popup, _, cx| popup.show(content, cx));
    }

    fn close(&self, popup: Self::Popup) {
        let _ = popup.update(&mut self.cx.clone(), |_, window, _| window.remove_window());
    }
}

impl GpuiScreen {
    /// Places and shows a window without GPUI, which puts borderless windows a bit off and can
    /// scale them twice. The window's procedure runs meanwhile, so nothing of GPUI may be borrowed.
    fn show_at(&self, window: isize, rect: PhysicalRect) -> Result<(), OsError> {
        self.platform.set_window_rect(window, rect)?;
        self.platform.show_in_front(window)?;
        // A window that was hidden may only now take the scale of its monitor, and resize itself.
        self.platform.set_window_rect(window, rect)?;
        Ok(())
    }
}

/// The `HWND` of a window; nothing on other systems.
fn native_handle(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}
