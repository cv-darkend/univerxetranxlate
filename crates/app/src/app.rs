//! The program without `--demo`: it waits for the hotkey until the user quits it.

use std::panic::{self, Location};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use gpui::{App, QuitMode};
use univerxetranxlate_core::mymemory::MyMemory;
use univerxetranxlate_core::translate::Language;
#[cfg(target_os = "linux")]
use univerxetranxlate_platform::HOTKEY;
use univerxetranxlate_platform::{UnsupportedPlatform, native, show_error};

use crate::popup;
use crate::screen::GpuiScreen;
use crate::session::Session;

/// Runs until the user ends the process. It only returns if the program could not start.
pub fn run(target: Language) -> Result<(), String> {
    let platform = native().map_err(|error| match error {
        UnsupportedPlatform::NoWayland => error.to_string(),
        _ => format!("{error}. Here only --demo works."),
    })?;
    let (pressed, presses) = async_channel::unbounded();
    #[cfg(target_os = "linux")]
    println!("Asking the desktop for {HOTKEY}. If it opens a window, accept the keys there.");
    let registration = platform
        .register_hotkey(Box::new(move || {
            // It only fails when the program is ending.
            let _ = pressed.try_send(());
        }))
        .map_err(|error| error.to_string())?;

    let keys = registration.keys().to_owned();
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
                "univerxetranxlate is ready: select text in any application and press {keys}.\n\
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
/// other start-up failure. Later on a panic can quote the text that was being drawn, so only its
/// place is told.
fn report_panics(started: Arc<AtomicBool>) {
    panic::set_hook(Box::new(move |panic| {
        if !started.load(Ordering::Relaxed) {
            crate::report_failure(panic.payload_as_str().unwrap_or("internal failure"));
            return;
        }
        let message = describe_panic(panic.location());
        eprintln!("error: {message}");
        if ends_program(thread::current().name()) {
            // A thread of its own, because a window on this one would run the user interface that
            // has just failed.
            let window = thread::Builder::new()
                .spawn(move || show_error("univerxetranxlate has to close", &message));
            if let Ok(window) = window {
                let _ = window.join();
            }
        }
    }));
}

fn describe_panic(place: Option<&Location<'_>>) -> String {
    match place {
        Some(place) => format!("internal failure at {place}"),
        None => "internal failure".to_owned(),
    }
}

/// Whether a panic on the thread with this name ends the program. It does on the main one and on
/// those of the Windows thread pool, which have no name. Those that Rust code starts, such as the
/// one of the hotkey, have one and end alone.
fn ends_program(thread: Option<&str>) -> bool {
    matches!(thread, None | Some("main"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_internal_failure_names_its_place() {
        let place = Location::caller();
        assert_eq!(
            describe_panic(Some(place)),
            format!(
                "internal failure at {}:{}:{}",
                file!(),
                place.line(),
                place.column()
            )
        );
        assert_eq!(describe_panic(None), "internal failure");
    }

    #[test]
    fn a_panic_ends_the_program_except_on_threads_with_a_name_of_their_own() {
        assert!(ends_program(Some("main")));
        assert!(ends_program(None), "the thread pool of Windows");
        assert!(!ends_program(Some("hotkey")));
        assert!(!ends_program(Some("VSyncProvider")));
    }
}
