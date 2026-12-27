//! The program without `--demo`: it waits for the hotkey until the user quits it.

use std::panic;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, QuitMode};
use univerxetranxlate_core::mymemory::MyMemory;
use univerxetranxlate_core::translate::Language;
use univerxetranxlate_platform::{HOTKEY, native};

use crate::popup;
use crate::screen::GpuiScreen;
use crate::session::Session;

/// Runs until the user ends the process. It only returns if the program could not start.
pub fn run(target: Language) -> Result<(), String> {
    let platform = native().map_err(|error| format!("{error}. Here only --demo works."))?;
    let (pressed, presses) = async_channel::unbounded();
    let _registration = platform
        .register_hotkey(Box::new(move || {
            // It only fails when the program is ending.
            let _ = pressed.try_send(());
        }))
        .map_err(|error| error.to_string())?;

    let started = Arc::new(AtomicBool::new(false));
    report_panics(Arc::clone(&started));
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            popup::bind_keys(cx);
            let screen = GpuiScreen {
                cx: cx.to_async(),
                platform: Arc::clone(&platform),
            };
            let translator = Arc::new(MyMemory::new());
            println!(
                "univerxetranxlate is ready: select text in any application and press {HOTKEY}.\n\
                 It is translated into \"{target}\" by MyMemory (https://mymemory.translated.net), \
                 which gets the text.\n\
                 To quit, press Ctrl+C here or close this window."
            );
            let session = Rc::new(Session::new(screen, platform, translator, target));
            started.store(true, Ordering::Relaxed);
            cx.spawn(async move |cx| {
                while presses.recv().await.is_ok() {
                    let session = Rc::clone(&session);
                    cx.spawn(async move |_| {
                        if let Err(error) = session.press().await {
                            eprintln!("error: the popup could not open: {error}");
                        }
                    })
                    .detach();
                }
            })
            .detach();
        });
    Ok(())
}

/// GPUI panics if it cannot start, for example without a graphics device; that is shown like any
/// other start-up failure. Later on a panic can quote the text that was being drawn, which must
/// not reach the console.
fn report_panics(started: Arc<AtomicBool>) {
    panic::set_hook(Box::new(move |panic| {
        if started.load(Ordering::Relaxed) {
            let place = panic.location().map(ToString::to_string);
            eprintln!("error: internal failure at {}", place.unwrap_or_default());
        } else {
            let reason = panic.payload_as_str().unwrap_or("internal failure");
            crate::report_failure(reason);
        }
    }));
}
