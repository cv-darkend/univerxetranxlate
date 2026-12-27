//! The user interface of the running program, on GPUI.

use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, AsyncApp, Task, Window, WindowHandle, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use univerxetranxlate_platform::{CursorMonitor, Foreground, OsError, PhysicalRect, Platform};

use crate::popup::{self, Copier, Popup};
use crate::session::{Content, Next, Screen, Watch, copy_translation, popup_rect, try_until};

#[derive(Clone)]
pub struct GpuiScreen {
    pub cx: AsyncApp,
    pub platform: Arc<dyn Platform>,
}

/// How often an open popup looks at which window has the focus.
const WATCH_PAUSE: Duration = Duration::from_millis(100);
/// How long the window of a closed popup may take to go. GPUI destroys it in a later task.
const CLOSE_ATTEMPTS: u32 = 50;
const CLOSE_PAUSE: Duration = Duration::from_millis(10);

#[derive(Clone, Copy)]
pub struct OpenPopup {
    window: WindowHandle<Popup>,
    /// Nothing on systems without them.
    handle: Option<isize>,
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
        is_wanted: impl Fn() -> bool,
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
        let popup = OpenPopup {
            window,
            handle: handle.ok().flatten(),
        };
        // Nothing waits from here on, so no press can come between this and the end.
        if !is_wanted() {
            return Ok(popup);
        }
        let before = popup
            .handle
            .map(|handle| (handle, self.platform.foreground(handle)));
        let focused = popup.handle.zip(monitor).and_then(|(handle, monitor)| {
            let rect = popup_rect(&monitor, popup::WIDTH, popup::HEIGHT);
            self.show_at(handle, rect).ok()
        });
        if focused.is_none() {
            // GPUI shows it in the middle of the main monitor. An error means that it is closed.
            let _ = window.update(&mut cx, |_, window, _| window.activate_window());
        }
        if let Some((handle, before)) = before {
            self.watch(window, handle, Watch::new(before, focused == Some(true)));
        }
        Ok(popup)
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
            popup
                .handle
                .is_none_or(|handle| self.platform.foreground(handle) == Foreground::Gone)
        };
        try_until(CLOSE_ATTEMPTS, || self.pause(CLOSE_PAUSE), is_gone).await;
    }
}

impl GpuiScreen {
    /// Places and shows a window without GPUI, which puts borderless windows a bit off and can
    /// scale them twice. The window's procedure runs meanwhile, so nothing of GPUI may be borrowed.
    ///
    /// Tells whether it got the focus.
    fn show_at(&self, handle: isize, rect: PhysicalRect) -> Result<bool, OsError> {
        self.platform.set_window_rect(handle, rect)?;
        let focused = self.platform.show_in_front(handle)?;
        // A window that was hidden may only now take the scale of its monitor, and resize itself.
        self.platform.set_window_rect(handle, rect)?;
        Ok(focused)
    }

    /// Closes the popup once the user goes elsewhere. It asks the system, because GPUI's events
    /// tell about the activation inside this program, and can miss a focus that is lost at once.
    fn watch(&self, window: WindowHandle<Popup>, handle: isize, mut watch: Watch) {
        let screen = self.clone();
        let task = async move |cx: &mut AsyncApp| {
            loop {
                screen.pause(WATCH_PAUSE).await;
                // Its window can outlive it for a moment, and must not show again.
                if window.update(cx, |_, _, _| ()).is_err() {
                    return;
                }
                match watch.look(screen.platform.foreground(handle)) {
                    Next::Wait => {}
                    Next::AskForFocus => {
                        if screen.platform.show_in_front(handle) == Ok(true) {
                            watch.look(Foreground::This);
                        }
                    }
                    Next::Close => {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                        return;
                    }
                    Next::Stop => return,
                }
            }
        };
        self.cx.spawn(task).detach();
    }

    fn pause(&self, duration: Duration) -> Task<()> {
        self.cx.background_executor().timer(duration)
    }
}

/// The `HWND` of a window; nothing on other systems.
pub fn native_handle(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}
