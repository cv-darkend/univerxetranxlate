//! The user interface of the running program on Linux, on GPUI and Wayland.
//!
//! A Wayland program cannot move its windows. The popup is a layer surface instead, which says
//! where it goes when it opens, so it never shows up in another place first.

use std::sync::Arc;
use std::time::Duration;

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, DisplayId, Pixels, Size, Task, Window,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, px, size,
};
use univerxetranxlate_platform::{CursorMonitor, PhysicalRect, Platform};
use uuid::Uuid;

use crate::popup::{self, Copier, Popup};
use crate::session::{Content, Screen, copy_translation, popup_rect, try_until};

#[derive(Clone)]
pub struct GpuiScreen {
    pub cx: AsyncApp,
    pub platform: Arc<dyn Platform>,
}

/// How long the window of a closed popup may take to go. GPUI destroys it in a later task.
const CLOSE_ATTEMPTS: u32 = 50;
const CLOSE_PAUSE: Duration = Duration::from_millis(10);

impl Screen for GpuiScreen {
    type Popup = WindowHandle<Popup>;

    async fn background<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static) -> R {
        self.cx.background_spawn(async move { work() }).await
    }

    async fn open(
        &self,
        content: Content,
        monitor: Option<CursorMonitor>,
        on_close: impl FnOnce() + 'static,
        is_wanted: impl Fn() -> bool,
    ) -> Result<WindowHandle<Popup>, String> {
        let screen = self.clone();
        let copier: Copier = Box::new(move |text| {
            let screen = screen.clone();
            Box::pin(
                async move { copy_translation(&screen, Arc::clone(&screen.platform), text).await },
            )
        });
        let window = self.cx.update(|cx| {
            if cx.displays().is_empty() {
                // GPUI would open an invisible window and wait forever.
                return Task::ready(Err(std::io::Error::other("no display found").into()));
            }
            // Without the monitor of the cursor, the desktop chooses the one in use.
            let display_id = monitor.as_ref().and_then(|monitor| display_of(monitor, cx));
            let (size, layer) = place(monitor.as_ref().filter(|_| display_id.is_some()));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size,
                })),
                titlebar: None,
                kind: WindowKind::LayerShell(layer),
                display_id,
                ..Default::default()
            };
            cx.open_window(options, |window, cx| {
                cx.new(|cx| {
                    close_without_focus(window, cx);
                    Popup::new(content, copier, on_close, window, cx)
                })
            })
        });
        let popup = window.await.map_err(|error| format!("{error:#}"))?;
        // It cannot stay hidden until this is known: GPUI draws it as soon as the desktop has
        // accepted it. But this removes it at once, before the newer press opens its own.
        if !is_wanted() {
            let _ = popup.update(&mut self.cx.clone(), |_, window, _| window.remove_window());
        }
        Ok(popup)
    }

    fn show(&self, popup: WindowHandle<Popup>, content: Content) {
        // An error means that the user has closed it.
        let _ = popup.update(&mut self.cx.clone(), |popup, _, cx| popup.show(content, cx));
    }

    async fn close(&self, popup: WindowHandle<Popup>) {
        let mut cx = self.cx.clone();
        let _ = popup.update(&mut cx, |_, window, _| window.remove_window());
        let pause = || self.cx.background_executor().timer(CLOSE_PAUSE);
        let is_gone = || popup.update(&mut cx, |_, _, _| ()).is_err();
        try_until(CLOSE_ATTEMPTS, pause, is_gone).await;
    }
}

/// Closes the popup once another window gets the focus.
fn close_without_focus(window: &mut Window, cx: &mut Context<Popup>) {
    let mut focus = Focus::default();
    focus.lost(window.is_window_active());
    cx.observe_window_activation(window, move |_, window, _| {
        if focus.lost(window.is_window_active()) {
            window.remove_window();
        }
    })
    .detach();
}

/// Tells when a popup loses the focus. One that never had it cannot lose it.
#[derive(Default)]
struct Focus {
    had: bool,
}

impl Focus {
    /// Takes whether the popup has the focus now, and returns whether it has just lost it.
    fn lost(&mut self, has_focus: bool) -> bool {
        std::mem::replace(&mut self.had, has_focus) && !has_focus
    }
}

/// The size of the popup and its place, next to the cursor or in the middle of the monitor.
fn place(monitor: Option<&CursorMonitor>) -> (Size<Pixels>, LayerShellOptions) {
    let (size, anchor, margin) = match monitor {
        Some(monitor) => {
            let PhysicalRect {
                x,
                y,
                width,
                height,
            } = popup_rect(monitor, popup::WIDTH, popup::HEIGHT);
            (
                size(px(width as f32), px(height as f32)),
                Anchor::TOP | Anchor::LEFT,
                // From the top, clockwise.
                Some((px(y as f32), px(0.), px(0.), px(x as f32))),
            )
        }
        None => (
            size(px(popup::WIDTH), px(popup::HEIGHT)),
            Anchor::empty(),
            None,
        ),
    };
    let layer = LayerShellOptions {
        namespace: "univerxetranxlate".to_owned(),
        layer: Layer::Overlay,
        anchor,
        margin,
        // The place counts from the corner of the monitor, whatever panels it has.
        exclusive_zone: Some(px(-1.)),
        // Another window can take the focus, and that closes the popup.
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
        ..Default::default()
    };
    (size, layer)
}

/// GPUI's own name for the monitor.
fn display_of(monitor: &CursorMonitor, cx: &App) -> Option<DisplayId> {
    let uuid = display_uuid(monitor.name.as_ref()?);
    cx.displays()
        .into_iter()
        .find(|display| display.uuid().is_ok_and(|other| other == uuid))
        .map(|display| display.id())
}

/// GPUI identifies a Wayland monitor by its name in this form.
fn display_uuid(name: &str) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes())
}

#[cfg(test)]
mod tests {
    use univerxetranxlate_platform::PhysicalPoint;

    use super::*;

    fn monitor(x: i32, y: i32) -> CursorMonitor {
        CursorMonitor {
            name: Some("DP-1".to_owned()),
            cursor: PhysicalPoint { x, y },
            work_area: PhysicalRect {
                x: 0,
                y: 0,
                width: 1707,
                height: 1067,
            },
            scale: 1.0,
        }
    }

    #[test]
    fn the_popup_opens_next_to_the_cursor_and_inside_the_monitor() {
        for (cursor, top, left) in [
            ((100, 200), 212., 112.),
            ((1706, 1066), 1066. - 12. - 260., 1706. - 12. - 460.),
        ] {
            let (popup_size, layer) = place(Some(&monitor(cursor.0, cursor.1)));
            assert_eq!(popup_size, size(px(460.), px(260.)));
            assert_eq!(layer.anchor, Anchor::TOP | Anchor::LEFT);
            assert_eq!(layer.margin, Some((px(top), px(0.), px(0.), px(left))));
        }
    }

    #[test]
    fn without_a_cursor_the_popup_opens_in_the_middle() {
        let (popup_size, layer) = place(None);
        assert_eq!(popup_size, size(px(460.), px(260.)));
        assert_eq!(layer.anchor, Anchor::empty());
        assert_eq!(layer.margin, None);
    }

    #[test]
    fn the_popup_is_above_everything_and_takes_the_focus_only_until_another_window_does() {
        for layer in [place(None).1, place(Some(&monitor(5, 5))).1] {
            assert_eq!(layer.layer, Layer::Overlay);
            assert_eq!(
                layer.keyboard_interactivity,
                KeyboardInteractivity::OnDemand
            );
            // Its place counts from the corner of the monitor, not from the end of a panel.
            assert_eq!(layer.exclusive_zone, Some(px(-1.)));
        }
    }

    #[test]
    fn only_a_popup_that_had_the_focus_can_lose_it() {
        let mut focus = Focus::default();
        assert!(!focus.lost(false), "it never had the focus");
        assert!(!focus.lost(true));
        assert!(!focus.lost(true));
        assert!(focus.lost(false));
    }
}
