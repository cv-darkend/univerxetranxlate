//! The windows of the program: the popup with a translation and the one of `--demo`.

use std::{cell::RefCell, pin::Pin, rc::Rc};

use gpui::{
    App, Bounds, ClickEvent, Context, Div, Entity, FocusHandle, KeyBinding, Pixels, Rems,
    SharedString, Size, Stateful, Task, Window, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, actions, div, prelude::*, px, rems, rgb, size,
};
use univerxetranxlate_core::demo::{SAMPLES, Sample};

use crate::direction::{paragraphs, right_to_left_rows};
use crate::screen::native_handle;
use crate::session::{Content, Focus};

actions!(popup, [Close]);

const KEY_CONTEXT: &str = "Popup";
/// The size of the popup with a translation, in logical pixels.
pub const WIDTH: f32 = 460.;
pub const HEIGHT: f32 = 260.;
/// The space between the edge of a window and its content.
const PADDING: Pixels = px(16.);
const BORDER: Pixels = px(1.);
const TEXT_SIZE: Rems = rems(1.);
const DEMO_TEXT_SIZE: Rems = rems(1.25);

/// Makes Esc close the popups.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Close, Some(KEY_CONTEXT))]);
}

/// Opens a borderless window above the others.
pub fn open<V: Render>(
    size: Size<Pixels>,
    show: bool,
    cx: &mut App,
    view: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<gpui::Result<WindowHandle<V>>> {
    if cx.displays().is_empty() {
        // GPUI would open an invisible window and wait forever.
        return Task::ready(Err(std::io::Error::other(
            "no display found (on Linux it needs Wayland)",
        )
        .into()));
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        titlebar: None,
        kind: WindowKind::PopUp,
        show,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    cx.open_window(options, view)
}

/// Puts a text on the clipboard and says in a few words whether it is there.
pub type Copier = Box<dyn Fn(String) -> Pin<Box<dyn Future<Output = &'static str>>>>;

/// The popup of one press of the hotkey.
pub struct Popup {
    content: Content,
    copier: Copier,
    /// The displayed form of the content, once it is laid out for the width of the window.
    lines: Option<(Pixels, Vec<Line>)>,
    /// What the last use of the Copy button did.
    copied: Option<&'static str>,
    focus: Focus,
    focus_handle: FocusHandle,
}

impl Popup {
    /// `on_close` runs once the popup closes, for whatever reason.
    pub fn new(
        content: Content,
        copier: Copier,
        on_close: impl FnOnce() + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|_, _| on_close()).detach();
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        // With a system window, `GpuiScreen` watches the focus.
        if native_handle(window).is_none() {
            cx.observe_window_activation(window, |popup, window, _| {
                if popup.focus.lost(window.is_window_active()) {
                    window.remove_window();
                }
            })
            .detach();
        }
        let mut focus = Focus::default();
        focus.lost(window.is_window_active());
        Self {
            content,
            copier,
            lines: None,
            copied: None,
            focus,
            focus_handle,
        }
    }

    pub fn show(&mut self, content: Content, cx: &mut Context<Self>) {
        self.content = content;
        self.lines = None;
        self.copied = None;
        cx.notify();
    }

    fn copy(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Content::Translation(text) = &self.content else {
            return;
        };
        let copied = (self.copier)(text.clone());
        self.copied = None;
        cx.notify();
        // It goes on if the user closes the popup meanwhile.
        cx.spawn(async move |popup, cx| {
            let copied = copied.await;
            let _ = popup.update(cx, |popup, cx| {
                popup.copied = Some(copied);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (text, color) = match &self.content {
            Content::Loading => ("Translating…", 0x9a9cb5),
            Content::Translation(text) => (text.as_str(), 0xf2f2f7),
            Content::Message(message) => (message.as_str(), 0xf5c97a),
        };
        let width = window.viewport_size().width;
        if self
            .lines
            .as_ref()
            .is_none_or(|(laid_out, _)| *laid_out != width)
        {
            self.lines = Some((width, lay_out(text, TEXT_SIZE, window)));
        }
        let lines = self.lines.iter().flat_map(|(_, lines)| lines);
        let is_translation = matches!(self.content, Content::Translation(_));
        frame(&self.focus_handle)
            .child(
                div()
                    .id("text")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_color(rgb(color))
                    .text_size(TEXT_SIZE)
                    .children(lines.map(Line::element)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(is_translation, |row| {
                        row.children(
                            self.copied.map(|copied| {
                                div().text_sm().text_color(rgb(0x9a9cb5)).child(copied)
                            }),
                        )
                        .child(button("copy", "Copy").on_click(cx.listener(Self::copy)))
                    })
                    .child(close_button()),
            )
    }
}

/// Shows the demo popup and returns once it is closed.
pub fn run_demo() -> Result<(), String> {
    let failure = Rc::new(RefCell::new(None));
    let reported = failure.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        bind_keys(cx);
        let window = open(size(px(480.), px(400.)), true, cx, |window, cx| {
            let focus_handle = cx.focus_handle();
            focus_handle.focus(window, cx);
            cx.new(|_| DemoPopup { focus_handle })
        });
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

struct DemoPopup {
    focus_handle: FocusHandle,
}

impl Render for DemoPopup {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        frame(&self.focus_handle)
            .children(SAMPLES.iter().map(|sample| sample_row(sample, window)))
            .child(close_button().mt_auto().ml_auto())
    }
}

fn sample_row(sample: &Sample, window: &Window) -> impl IntoElement {
    let lines = lay_out(sample.text, DEMO_TEXT_SIZE, window);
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
        .child(
            div()
                .text_size(DEMO_TEXT_SIZE)
                .children(lines.iter().map(Line::element)),
        )
}

/// One paragraph as it is displayed.
struct Line {
    text: SharedString,
    right_to_left: bool,
}

impl Line {
    fn element(&self) -> Div {
        div()
            .when(self.right_to_left, |line| line.text_right())
            .child(self.text.clone())
    }
}

/// Prepares a text for the width of the window. GPUI wraps the left-to-right paragraphs itself.
fn lay_out(text: &str, text_size: Rems, window: &Window) -> Vec<Line> {
    let font_size = text_size.to_pixels(window.rem_size());
    let style = window.text_style();
    // One pixel less, so that rounding never makes GPUI wrap a row again.
    let width = window.viewport_size().width - (PADDING + BORDER) * 2. - px(1.);
    let fits = |row: &str| {
        let run = style.to_run(row.len());
        let line = window
            .text_system()
            .shape_line(row.to_owned().into(), font_size, &[run], None);
        line.width() <= width
    };
    paragraphs(text)
        .into_iter()
        .map(|paragraph| Line {
            text: if paragraph.right_to_left {
                right_to_left_rows(paragraph.text, fits).join("\n").into()
            } else {
                paragraph.text.to_owned().into()
            },
            right_to_left: paragraph.right_to_left,
        })
        .collect()
}

/// The background, the border and the keys that every popup has.
fn frame(focus_handle: &FocusHandle) -> Div {
    div()
        .key_context(KEY_CONTEXT)
        .track_focus(focus_handle)
        .on_action(|_: &Close, window, _| window.remove_window())
        .size_full()
        .flex()
        .flex_col()
        .gap_3()
        .p(PADDING)
        .bg(rgb(0x1e1f29))
        .border(BORDER)
        .border_color(rgb(0x4b4d63))
        .text_color(rgb(0xf2f2f7))
}

fn close_button() -> Stateful<Div> {
    button("close", "Close (Esc)").on_click(|_, window, _| window.remove_window())
}

fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(0x3a3c52))
        .hover(|style| style.bg(rgb(0x4b4d63)))
        .cursor_pointer()
        .text_sm()
        .child(label)
}
