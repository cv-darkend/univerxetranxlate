//! The popup window. For now it only shows the demo samples.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, Task, Window, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, actions, div, prelude::*, px, rgb, size,
};
use univerxetranxlate_core::demo::{SAMPLES, Sample};

actions!(popup, [Close]);

const KEY_CONTEXT: &str = "Popup";

/// Shows the demo popup and returns once it is closed.
pub fn run_demo() -> Result<(), String> {
    let failure = Rc::new(RefCell::new(None));
    let reported = failure.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        cx.bind_keys([KeyBinding::new("escape", Close, Some(KEY_CONTEXT))]);
        let window = open_demo(cx);
        // `quit` only works once the event loop runs, so failures wait for this task.
        cx.spawn(async move |cx| {
            if let Err(error) = window.await {
                *reported.borrow_mut() = Some(format!("{error:#}"));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    failure.take().map_or(Ok(()), Err)
}

fn open_demo(cx: &mut App) -> Task<gpui::Result<WindowHandle<DemoPopup>>> {
    if cx.displays().is_empty() {
        // GPUI would open an invisible window and wait forever.
        return Task::ready(Err(std::io::Error::other(
            "no display found (on Linux it needs Wayland)",
        )
        .into()));
    }
    let bounds = Bounds::centered(None, size(px(480.), px(400.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        |window, cx| {
            let focus_handle = cx.focus_handle();
            focus_handle.focus(window, cx);
            cx.new(|_| DemoPopup { focus_handle })
        },
    )
}

struct DemoPopup {
    focus_handle: FocusHandle,
}

impl Render for DemoPopup {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(|_: &Close, window, _| window.remove_window())
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x1e1f29))
            .border_1()
            .border_color(rgb(0x4b4d63))
            .text_color(rgb(0xf2f2f7))
            .children(SAMPLES.iter().map(sample_row))
            .child(
                div()
                    .id("close")
                    .mt_auto()
                    .ml_auto()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(0x3a3c52))
                    .hover(|style| style.bg(rgb(0x4b4d63)))
                    .cursor_pointer()
                    .text_sm()
                    .child("Close (Esc)")
                    .on_click(|_, window, _| window.remove_window()),
            )
    }
}

fn sample_row(sample: &Sample) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .when(sample.right_to_left, |row| row.text_right())
        .child(
            div()
                .text_xs()
                .text_color(rgb(0x9a9cb5))
                .child(sample.label),
        )
        .child(div().text_xl().child(sample.text))
}
