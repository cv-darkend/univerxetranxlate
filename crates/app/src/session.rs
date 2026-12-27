//! What happens after each press of the hotkey, apart from GPUI and the operating system so that
//! it is tested everywhere.

use std::cell::RefCell;
use std::fmt::Display;
use std::sync::Arc;

use univerxetranxlate_core::placement::{self, Point, Rect, Size};
use univerxetranxlate_core::request::{RequestId, Requests};
use univerxetranxlate_core::translate::{Language, Translator};
use univerxetranxlate_platform::{CursorMonitor, PhysicalRect, Platform};

/// The space between the cursor and the popup, in logical pixels.
const CURSOR_GAP: f32 = 12.0;

/// What the popup shows. It has no `Debug` in the program, because it holds the user's text.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Content {
    Loading,
    /// The translation as it arrived.
    Translation(String),
    /// Why there is no translation.
    Message(String),
}

/// What the session needs from the user interface. Everything runs on the UI thread, except the
/// work given to [`Screen::background`].
pub trait Screen {
    type Popup;

    /// Runs blocking work on another thread.
    fn background<R: Send + 'static>(
        &self,
        work: impl FnOnce() -> R + Send + 'static,
    ) -> impl Future<Output = R>;

    /// Opens a popup with the focus, next to the cursor if its monitor is known.
    fn open(
        &self,
        content: Content,
        monitor: Option<CursorMonitor>,
    ) -> impl Future<Output = Result<Self::Popup, String>>;

    /// Replaces the content, unless the user has closed the popup.
    fn show(&self, popup: &Self::Popup, content: Content);

    fn close(&self, popup: Self::Popup);
}

/// The state of the running program. It lives on the UI thread.
pub struct Session<S: Screen> {
    screen: S,
    platform: Arc<dyn Platform>,
    translator: Arc<dyn Translator>,
    target: Language,
    requests: RefCell<Requests>,
    /// The popup of the current request; the user may have closed it.
    popup: RefCell<Option<S::Popup>>,
}

impl<S: Screen> Session<S> {
    pub fn new(
        screen: S,
        platform: Arc<dyn Platform>,
        translator: Arc<dyn Translator>,
        target: Language,
    ) -> Self {
        Self {
            screen,
            platform,
            translator,
            target,
            requests: RefCell::default(),
            popup: RefCell::default(),
        }
    }

    /// Handles one press of the hotkey, up to the answer in the popup. The next presses can come
    /// while this one is under way; then it stops at the first point where it sees that.
    ///
    /// It fails if the popup cannot open.
    pub async fn press(&self) -> Result<(), String> {
        let request = self.requests.borrow_mut().begin();
        // It goes before the capture, which copies from whatever application has the focus.
        if let Some(previous) = self.popup.take() {
            self.screen.close(previous);
        }
        let platform = Arc::clone(&self.platform);
        let (selection, monitor) = self
            .screen
            .background(move || (platform.selected_text(), platform.cursor_monitor().ok()))
            .await;
        if !self.is_current(request) {
            return Ok(());
        }
        let (content, text) = match selection {
            Ok(Some(text)) => (Content::Loading, Some(text)),
            Ok(None) => (message("No text was selected."), None),
            Err(error) => (message(error), None),
        };
        let popup = self.screen.open(content, monitor).await?;
        if !self.is_current(request) {
            self.screen.close(popup);
            return Ok(());
        }
        self.popup.replace(Some(popup));

        let Some(text) = text else {
            return Ok(());
        };
        let translator = Arc::clone(&self.translator);
        let target = self.target.clone();
        let answer = self
            .screen
            .background(move || translator.translate(&text, &target))
            .await;
        if self.is_current(request)
            && let Some(popup) = &*self.popup.borrow()
        {
            self.screen.show(
                popup,
                match answer {
                    Ok(text) => Content::Translation(text),
                    Err(error) => message(error),
                },
            );
        }
        Ok(())
    }

    fn is_current(&self, request: RequestId) -> bool {
        self.requests.borrow().is_current(request)
    }
}

/// Makes a sentence of an error, which can start in lower case and lack the final period.
fn message(error: impl Display) -> Content {
    let error = error.to_string();
    let mut rest = error.chars();
    let mut sentence: String = rest
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    sentence.push_str(rest.as_str());
    if !sentence.ends_with('.') {
        sentence.push('.');
    }
    Content::Message(sentence)
}

/// Tells when a popup loses the focus. One that never had it cannot lose it.
#[derive(Default)]
pub struct Focus {
    had: bool,
}

impl Focus {
    /// Takes whether the popup has the focus now, and returns whether it has just lost it.
    pub fn lost(&mut self, has_focus: bool) -> bool {
        std::mem::replace(&mut self.had, has_focus) && !has_focus
    }
}

/// Where a popup of this size, in logical pixels, goes on the monitor of the cursor.
pub fn popup_rect(monitor: &CursorMonitor, width: f32, height: f32) -> PhysicalRect {
    let scaled = |length: f32| (length * monitor.scale).round() as u32;
    let area = monitor.work_area;
    let Rect { origin, size } = placement::place_popup(
        Point {
            x: monitor.cursor.x,
            y: monitor.cursor.y,
        },
        Size {
            width: scaled(width),
            height: scaled(height),
        },
        Rect {
            origin: Point {
                x: area.x,
                y: area.y,
            },
            size: Size {
                width: area.width.unsigned_abs(),
                height: area.height.unsigned_abs(),
            },
        },
        scaled(CURSOR_GAP),
    );
    PhysicalRect {
        x: origin.x,
        y: origin.y,
        // Never larger than the work area, whose size came from an i32.
        width: size.width.cast_signed(),
        height: size.height.cast_signed(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::sync::{Mutex, mpsc};
    use std::task::{Context, Poll, Waker};
    use std::thread::{self, ThreadId};

    use univerxetranxlate_core::translate::TranslateError;
    use univerxetranxlate_platform::{
        Desktop, HotkeyError, HotkeyRegistration, HotkeySource, OsError, PhysicalPoint,
        SelectionError, SelectionSource,
    };

    use super::*;

    const MONITOR: CursorMonitor = CursorMonitor {
        cursor: PhysicalPoint { x: 100, y: 200 },
        work_area: PhysicalRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        },
        scale: 1.0,
    };

    /// Everything the fakes were asked to do, in order.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl Log {
        fn add(&self, event: impl Into<String>) {
            self.0.lock().unwrap().push(event.into());
        }

        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    struct Fakes {
        log: Log,
        ui: ThreadId,
        selections: Mutex<VecDeque<Result<Option<String>, SelectionError>>>,
        answers: Mutex<VecDeque<Result<String, TranslateError>>>,
    }

    impl Fakes {
        fn work(&self, event: String) {
            assert_ne!(thread::current().id(), self.ui, "{event} on the UI thread");
            self.log.add(event);
        }
    }

    impl HotkeySource for Fakes {
        fn register_hotkey(
            &self,
            _: Box<dyn FnMut() + Send>,
        ) -> Result<HotkeyRegistration, HotkeyError> {
            unreachable!("the session starts after the hotkey was registered")
        }
    }

    impl SelectionSource for Fakes {
        fn selected_text(&self) -> Result<Option<String>, SelectionError> {
            self.work("capture".to_owned());
            self.selections.lock().unwrap().pop_front().unwrap()
        }
    }

    impl Desktop for Fakes {
        fn cursor_monitor(&self) -> Result<CursorMonitor, OsError> {
            Ok(MONITOR)
        }

        fn set_window_rect(&self, _: isize, _: PhysicalRect) -> Result<PhysicalRect, OsError> {
            unreachable!("only the screen moves windows")
        }

        fn show_in_front(&self, _: isize) -> Result<bool, OsError> {
            unreachable!("only the screen shows windows")
        }
    }

    impl Translator for Fakes {
        fn translate(&self, text: &str, target: &Language) -> Result<String, TranslateError> {
            self.work(format!("translate {text} into {target}"));
            self.answers.lock().unwrap().pop_front().unwrap()
        }
    }

    type Job = Box<dyn FnOnce() + Send>;
    type Press = Pin<Box<dyn Future<Output = Result<(), String>>>>;

    /// Popups are numbers. Background work waits until the test runs it, in any order.
    #[derive(Default)]
    struct FakeScreen {
        log: Log,
        jobs: RefCell<VecDeque<Job>>,
        opened: RefCell<u32>,
        cannot_open: bool,
    }

    impl Screen for FakeScreen {
        type Popup = u32;

        async fn background<R: Send + 'static>(
            &self,
            work: impl FnOnce() -> R + Send + 'static,
        ) -> R {
            let (done, result) = mpsc::channel();
            self.jobs.borrow_mut().push_back(Box::new(move || {
                let _ = done.send(work());
            }));
            std::future::poll_fn(|_| match result.try_recv() {
                Ok(result) => Poll::Ready(result),
                Err(_) => Poll::Pending,
            })
            .await
        }

        async fn open(
            &self,
            content: Content,
            monitor: Option<CursorMonitor>,
        ) -> Result<u32, String> {
            if self.cannot_open {
                return Err("no window".to_owned());
            }
            assert_eq!(monitor, Some(MONITOR));
            *self.opened.borrow_mut() += 1;
            let popup = *self.opened.borrow();
            self.log.add(format!("open {popup}: {content:?}"));
            // As with a real window, other presses can arrive before it is there.
            let mut opened = false;
            std::future::poll_fn(|_| match std::mem::replace(&mut opened, true) {
                true => Poll::Ready(()),
                false => Poll::Pending,
            })
            .await;
            Ok(popup)
        }

        fn show(&self, popup: &u32, content: Content) {
            self.log.add(format!("show {popup}: {content:?}"));
        }

        fn close(&self, popup: u32) {
            self.log.add(format!("close {popup}"));
        }
    }

    /// The UI thread: polls the presses that are under way.
    struct Ui {
        session: Rc<Session<FakeScreen>>,
        presses: Vec<Press>,
        log: Log,
    }

    impl Ui {
        fn new(
            selections: impl IntoIterator<Item = Result<Option<&'static str>, SelectionError>>,
            answers: impl IntoIterator<Item = Result<&'static str, TranslateError>>,
        ) -> Self {
            Self::with_screen(FakeScreen::default(), selections, answers)
        }

        fn with_screen(
            screen: FakeScreen,
            selections: impl IntoIterator<Item = Result<Option<&'static str>, SelectionError>>,
            answers: impl IntoIterator<Item = Result<&'static str, TranslateError>>,
        ) -> Self {
            let log = screen.log.clone();
            let fakes = Arc::new(Fakes {
                log: log.clone(),
                ui: thread::current().id(),
                selections: Mutex::new(
                    selections
                        .into_iter()
                        .map(|selection| selection.map(|text| text.map(str::to_owned)))
                        .collect(),
                ),
                answers: Mutex::new(
                    answers
                        .into_iter()
                        .map(|answer| answer.map(str::to_owned))
                        .collect(),
                ),
            });
            let target = "en".parse().unwrap();
            Self {
                session: Rc::new(Session::new(screen, fakes.clone(), fakes, target)),
                presses: Vec::new(),
                log,
            }
        }

        /// Presses the hotkey and returns what the program did at once.
        fn press(&mut self) -> Vec<String> {
            let session = Rc::clone(&self.session);
            // It goes first: a press starts at once, whatever the older ones wait for.
            self.presses
                .insert(0, Box::pin(async move { session.press().await }));
            self.settle()
        }

        /// Runs one of the waiting jobs on another thread and lets the UI react.
        fn run_job(&mut self, index: usize) -> Vec<String> {
            let job = self.session.screen.jobs.borrow_mut().remove(index);
            thread::spawn(job.expect("a waiting job")).join().unwrap();
            self.settle()
        }

        fn poll(&mut self) {
            let mut context = Context::from_waker(Waker::noop());
            self.presses
                .retain_mut(|press| match press.as_mut().poll(&mut context) {
                    Poll::Ready(result) => {
                        assert_eq!(result, Ok(()));
                        false
                    }
                    Poll::Pending => true,
                });
        }

        fn settle(&mut self) -> Vec<String> {
            self.poll();
            self.poll();
            self.log.take()
        }

        fn waiting_jobs(&self) -> usize {
            self.session.screen.jobs.borrow().len()
        }
    }

    #[test]
    fn a_press_captures_then_opens_loading_and_then_shows_the_translation() {
        let mut ui = Ui::new([Ok(Some("hola"))], [Ok("hello")]);
        assert_eq!(ui.press(), [""; 0], "nothing may appear before the capture");
        assert_eq!(ui.run_job(0), ["capture", "open 1: Loading"]);
        assert_eq!(
            ui.run_job(0),
            ["translate hola into en", "show 1: Translation(\"hello\")"]
        );
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn without_a_selection_the_popup_says_so_and_nothing_is_requested() {
        let mut ui = Ui::new([Ok(None)], []);
        ui.press();
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 1: Message(\"No text was selected.\")"]
        );
        assert_eq!(ui.waiting_jobs(), 0);
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn a_failed_capture_is_explained_and_nothing_is_requested() {
        let mut ui = Ui::new([Err(SelectionError::ClipboardBusy)], []);
        ui.press();
        assert_eq!(
            ui.run_job(0),
            [
                "capture",
                "open 1: Message(\"Another program is using the clipboard; try again in a \
                 moment.\")"
            ]
        );
        assert_eq!(ui.waiting_jobs(), 0);
    }

    #[test]
    fn a_failed_translation_shows_the_message_of_the_error() {
        let mut ui = Ui::new([Ok(Some("hola"))], [Err(TranslateError::Quota)]);
        ui.press();
        ui.run_job(0);
        assert_eq!(
            ui.run_job(0),
            [
                "translate hola into en".to_owned(),
                format!("show 1: Message(\"{}\")", TranslateError::Quota)
            ]
        );
    }

    #[test]
    fn a_new_press_replaces_the_popup_and_a_late_answer_is_dropped() {
        let mut ui = Ui::new(
            [Ok(Some("uno")), Ok(Some("dos"))],
            [Ok("two"), Ok("one, late")],
        );
        ui.press();
        ui.run_job(0);
        // The first translation (job 0) keeps waiting from here.
        assert_eq!(ui.press(), ["close 1"]);
        assert_eq!(ui.run_job(1), ["capture", "open 2: Loading"]);
        assert_eq!(
            ui.run_job(1),
            ["translate dos into en", "show 2: Translation(\"two\")"]
        );
        assert_eq!(ui.run_job(0), ["translate uno into en"]);
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn a_press_during_a_capture_keeps_the_older_popup_from_opening() {
        let mut ui = Ui::new([Ok(Some("uno")), Ok(None)], []);
        ui.press();
        assert_eq!(ui.press(), [""; 0]);
        assert_eq!(ui.run_job(0), ["capture"]);
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 1: Message(\"No text was selected.\")"]
        );
        assert_eq!(ui.waiting_jobs(), 0);
    }

    #[test]
    fn a_popup_that_was_opening_during_a_press_closes_without_a_request() {
        let mut ui = Ui::new([Ok(Some("uno")), Ok(None)], []);
        ui.press();
        let capture = ui.session.screen.jobs.borrow_mut().remove(0).unwrap();
        thread::spawn(capture).join().unwrap();
        ui.poll();
        assert_eq!(ui.log.take(), ["capture", "open 1: Loading"]);
        assert_eq!(ui.press(), ["close 1"]);
        assert_eq!(ui.waiting_jobs(), 1, "only the second capture");
    }

    #[test]
    fn a_popup_that_cannot_open_is_reported_and_nothing_is_requested() {
        let screen = FakeScreen {
            cannot_open: true,
            ..Default::default()
        };
        let mut ui = Ui::with_screen(screen, [Ok(Some("hola"))], []);
        ui.press();
        let capture = ui.session.screen.jobs.borrow_mut().remove(0).unwrap();
        thread::spawn(capture).join().unwrap();
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(
            ui.presses[0].as_mut().poll(&mut context),
            Poll::Ready(Err("no window".to_owned()))
        );
        assert_eq!(ui.waiting_jobs(), 0);
    }

    #[test]
    fn only_a_popup_that_had_the_focus_can_lose_it() {
        let mut focus = Focus::default();
        assert!(!focus.lost(false), "it never had the focus");
        assert!(!focus.lost(true));
        assert!(!focus.lost(true));
        assert!(focus.lost(false));
    }

    #[test]
    fn the_popup_is_scaled_and_stays_inside_the_monitor_of_the_cursor() {
        // Next to the cursor at 100 %.
        assert_eq!(
            popup_rect(&MONITOR, 460.0, 260.0),
            PhysicalRect {
                x: 112,
                y: 212,
                width: 460,
                height: 260
            }
        );
        // On a monitor at 150 % left of the main one, with the cursor in its last corner.
        let monitor = CursorMonitor {
            cursor: PhysicalPoint { x: -1, y: 1030 },
            work_area: PhysicalRect {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1040,
            },
            scale: 1.5,
        };
        assert_eq!(
            popup_rect(&monitor, 460.0, 260.0),
            PhysicalRect {
                x: -1 - 18 - 690,
                y: 1030 - 18 - 390,
                width: 690,
                height: 390
            }
        );
    }
}
