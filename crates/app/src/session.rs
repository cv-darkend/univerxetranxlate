//! What happens after each press of the hotkey, apart from GPUI and the operating system so that
//! it is tested everywhere.

use std::cell::Cell;
use std::fmt::Display;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use univerxetranxlate_core::placement::{self, Point, Rect, Size};
use univerxetranxlate_core::request::Requests;
use univerxetranxlate_core::translate::{Language, Translator};
use univerxetranxlate_platform::{
    CursorMonitor, Desktop, Foreground, OsError, PhysicalRect, Platform,
};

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
    type Popup: Copy;

    /// Runs blocking work on another thread.
    fn background<R: Send + 'static>(
        &self,
        work: impl FnOnce() -> R + Send + 'static,
    ) -> impl Future<Output = R>;

    /// Opens a popup with the focus, next to the cursor if its monitor is known. `on_close` runs
    /// once it closes, whoever closes it. If `is_wanted` says no when it is ready, it stays hidden.
    fn open(
        &self,
        content: Content,
        monitor: Option<CursorMonitor>,
        on_close: impl FnOnce() + 'static,
        is_wanted: impl Fn() -> bool,
    ) -> impl Future<Output = Result<Self::Popup, String>>;

    /// Replaces the content, unless the user has closed the popup.
    fn show(&self, popup: Self::Popup, content: Content);

    /// Closes a popup, unless the user did, and waits until it no longer has the focus. It gives
    /// up after a moment.
    fn close(&self, popup: Self::Popup) -> impl Future<Output = ()>;
}

/// The state of the running program. It lives on the UI thread.
pub struct Session<S: Screen> {
    screen: S,
    platform: Arc<dyn Platform>,
    translator: Arc<dyn Translator>,
    target: Language,
    /// Also read by the background work, to stop when it is no longer wanted.
    requests: Arc<Mutex<Requests>>,
    /// Held during a capture. The next one checks that it is still wanted once it has its turn.
    captures: Arc<Mutex<()>>,
    /// The last popup; the user may have closed it.
    popup: Cell<Option<S::Popup>>,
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
            requests: Arc::default(),
            captures: Arc::default(),
            popup: Cell::default(),
        }
    }

    /// Handles one press of the hotkey, up to the answer in the popup. The next presses can come
    /// while this one is under way; then it stops at the first point where it sees that.
    ///
    /// It fails if the popup cannot open.
    pub async fn press(&self) -> Result<(), String> {
        let request = lock(&self.requests).begin();
        let is_wanted = {
            let requests = Arc::clone(&self.requests);
            move || lock(&requests).is_current(request)
        };
        // The capture copies from whatever has the focus, which must not be the previous popup.
        // Until that is gone it stays here, so that the presses that come meanwhile wait as well.
        if let Some(previous) = self.popup.get() {
            self.screen.close(previous).await;
            if !is_wanted() {
                return Ok(());
            }
            self.popup.set(None);
        }

        let platform = Arc::clone(&self.platform);
        let captures = Arc::clone(&self.captures);
        let still_wanted = is_wanted.clone();
        let captured = self
            .screen
            .background(move || {
                let _turn = lock(&captures);
                still_wanted().then(|| (platform.selected_text(), platform.cursor_monitor().ok()))
            })
            .await;
        let Some((selection, monitor)) = captured.filter(|_| is_wanted()) else {
            return Ok(());
        };
        let (content, text) = match selection {
            Ok(Some(text)) => (Content::Loading, Some(text)),
            Ok(None) => (message("No text was selected."), None),
            Err(error) => (message(error), None),
        };
        let on_close = {
            let requests = Arc::clone(&self.requests);
            move || {
                let mut requests = lock(&requests);
                // A newer press may be what closed it.
                if requests.is_current(request) {
                    requests.cancel();
                }
            }
        };
        let popup = self
            .screen
            .open(content, monitor, on_close, &is_wanted)
            .await?;
        if !is_wanted() {
            self.screen.close(popup).await;
            return Ok(());
        }
        self.popup.set(Some(popup));

        let Some(text) = text else {
            return Ok(());
        };
        let translator = Arc::clone(&self.translator);
        let target = self.target.clone();
        let still_wanted = is_wanted.clone();
        let answer = self
            .screen
            .background(move || translator.translate_while_wanted(&text, &target, &still_wanted))
            .await;
        if is_wanted() {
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
}

/// Puts a translation on the clipboard, and says in a few words whether it is there.
pub async fn copy_translation(
    screen: &impl Screen,
    platform: Arc<dyn Platform>,
    text: String,
) -> &'static str {
    let copied = screen.background(move || platform.copy_text(&text)).await;
    match copied {
        Ok(()) => "Copied",
        Err(_) => "Not copied, try again",
    }
}

/// A panic elsewhere leaves nothing half done in what the session shares between threads.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

/// Pauses and tries, up to `attempts` times, until `done` says that it is done. Tells whether it
/// did.
pub async fn try_until<P: Future<Output = ()>>(
    attempts: u32,
    pause: impl Fn() -> P,
    mut done: impl FnMut() -> bool,
) -> bool {
    for _ in 0..attempts {
        pause().await;
        if done() {
            return true;
        }
    }
    false
}

/// How often a popup that never had the focus may ask for it again.
const FOCUS_REQUESTS: u32 = 20;

/// What to do with an open popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Wait,
    AskForFocus,
    Close,
    /// It is closed already.
    Stop,
}

/// Decides when an open popup closes because the user went elsewhere, from regular looks at the
/// window that has the focus.
pub struct Watch {
    had_focus: bool,
    /// The window that had the focus when the popup opened, or got it next if none had it.
    before: Foreground,
    requests_left: u32,
}

impl Watch {
    /// `has_focus` tells whether the popup got the focus when it was shown. If that is not known, it
    /// never asks, because the user may have left it already.
    pub fn new(before: Foreground, has_focus: Option<bool>) -> Self {
        Self {
            had_focus: has_focus == Some(true),
            before,
            requests_left: if has_focus.is_some() {
                FOCUS_REQUESTS
            } else {
                0
            },
        }
    }

    pub fn look(&mut self, now: Foreground) -> Next {
        match now {
            Foreground::Gone => Next::Stop,
            Foreground::Nobody => Next::Wait,
            Foreground::This => {
                self.had_focus = true;
                Next::Wait
            }
            Foreground::Other(_) if self.had_focus => Next::Close,
            Foreground::Other(_) => {
                if self.before == Foreground::Nobody {
                    // The focus was on its way there when the popup opened.
                    self.before = now;
                }
                if now != self.before {
                    Next::Close
                } else if self.requests_left == 0 {
                    Next::Wait
                } else {
                    self.requests_left -= 1;
                    Next::AskForFocus
                }
            }
        }
    }
}

/// Tells when a popup loses the focus, where the system only says it as it happens. One that never
/// had it cannot lose it.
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

/// Places and shows a window without GPUI, which puts borderless windows a bit off and can scale
/// them twice. The window's procedure runs meanwhile, so nothing of GPUI may be borrowed.
///
/// Tells whether it got the focus. After an error GPUI has to show it.
pub fn show_at(
    desktop: &(impl Desktop + ?Sized),
    window: isize,
    rect: PhysicalRect,
) -> Result<bool, OsError> {
    desktop.set_window_rect(window, rect)?;
    let focused = desktop.show_in_front(window)?;
    // A window that was hidden may only now take the scale of its monitor, and resize itself. If
    // this fails it is on the screen all the same.
    let _ = desktop.set_window_rect(window, rect);
    Ok(focused)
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
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::task::{Context, Poll, Waker};
    use std::thread::{self, ThreadId};
    use std::time::Duration;

    use univerxetranxlate_core::translate::TranslateError;
    use univerxetranxlate_platform::{
        CopyTextError, Desktop, HotkeyError, HotkeyRegistration, HotkeySource, OsError,
        PhysicalPoint, SelectionError, SelectionSource, TextClipboard,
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
        copy_error: Mutex<Option<CopyTextError>>,
        /// Makes the next capture last until something arrives.
        slow_capture: Mutex<Option<mpsc::Receiver<()>>>,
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
            let slow = self.slow_capture.lock().unwrap().take();
            if let Some(end) = slow {
                end.recv().unwrap();
            }
            self.selections.lock().unwrap().pop_front().unwrap()
        }
    }

    impl TextClipboard for Fakes {
        fn copy_text(&self, text: &str) -> Result<(), CopyTextError> {
            self.work(format!("copy {text}"));
            self.copy_error.lock().unwrap().take().map_or(Ok(()), Err)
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

        fn foreground(&self, _: isize) -> Foreground {
            unreachable!("only the screen looks at windows")
        }
    }

    impl Translator for Fakes {
        fn translate_while_wanted(
            &self,
            text: &str,
            target: &Language,
            is_wanted: &dyn Fn() -> bool,
        ) -> Result<String, TranslateError> {
            if !is_wanted() {
                self.work("translate nothing".to_owned());
                return Err(TranslateError::Cancelled);
            }
            self.work(format!("translate {text} into {target}"));
            self.answers.lock().unwrap().pop_front().unwrap()
        }
    }

    type Job = Box<dyn FnOnce() + Send>;
    type OnClose = Box<dyn FnOnce()>;
    type Press = Pin<Box<dyn Future<Output = Result<(), String>>>>;

    /// Popups are numbers. Background work waits until the test runs it, in any order.
    #[derive(Default)]
    struct FakeScreen {
        log: Log,
        jobs: RefCell<VecDeque<Job>>,
        /// What runs when each popup closes.
        opened: RefCell<Vec<Option<OnClose>>>,
        cannot_open: bool,
        /// Closing a popup lasts while this is set.
        slow_to_close: Cell<bool>,
    }

    impl FakeScreen {
        /// What happens when a popup closes, by the program or by the user.
        fn closed(&self, popup: u32) {
            let on_close = self.opened.borrow_mut()[popup as usize - 1].take();
            if let Some(on_close) = on_close {
                on_close();
            }
        }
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
            on_close: impl FnOnce() + 'static,
            is_wanted: impl Fn() -> bool,
        ) -> Result<u32, String> {
            if self.cannot_open {
                return Err("no window".to_owned());
            }
            assert_eq!(monitor, Some(MONITOR));
            self.opened.borrow_mut().push(Some(Box::new(on_close)));
            let popup = self.opened.borrow().len() as u32;
            // As with a real window, other presses can arrive before it is there.
            let mut opened = false;
            std::future::poll_fn(|_| match std::mem::replace(&mut opened, true) {
                true => Poll::Ready(()),
                false => Poll::Pending,
            })
            .await;
            if is_wanted() {
                self.log.add(format!("open {popup}: {content:?}"));
            }
            Ok(popup)
        }

        fn show(&self, popup: u32, content: Content) {
            self.log.add(format!("show {popup}: {content:?}"));
        }

        async fn close(&self, popup: u32) {
            self.log.add(format!("close {popup}"));
            self.closed(popup);
            std::future::poll_fn(|_| match self.slow_to_close.get() {
                true => Poll::Pending,
                false => Poll::Ready(()),
            })
            .await;
        }
    }

    /// The UI thread: polls the presses that are under way.
    struct Ui {
        session: Rc<Session<FakeScreen>>,
        fakes: Arc<Fakes>,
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
                copy_error: Mutex::default(),
                slow_capture: Mutex::default(),
            });
            let target = "en".parse().unwrap();
            Self {
                session: Rc::new(Session::new(screen, fakes.clone(), fakes.clone(), target)),
                fakes,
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
            self.start_job(index).join().unwrap();
            self.settle()
        }

        /// Runs one of the waiting jobs on another thread, without the UI noticing its end.
        fn start_job(&mut self, index: usize) -> thread::JoinHandle<()> {
            let job = self.session.screen.jobs.borrow_mut().remove(index);
            thread::spawn(job.expect("a waiting job"))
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
            [Ok("one, late"), Ok("two")],
        );
        ui.press();
        ui.run_job(0);
        // The first answer is there, but the UI only sees it after the second press.
        ui.start_job(0).join().unwrap();
        assert_eq!(ui.press(), ["translate uno into en", "close 1"]);
        assert_eq!(ui.run_job(0), ["capture", "open 2: Loading"]);
        assert_eq!(
            ui.run_job(0),
            ["translate dos into en", "show 2: Translation(\"two\")"]
        );
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn a_new_press_stops_the_translation_of_the_older_one() {
        let mut ui = Ui::new([Ok(Some("uno")), Ok(Some("dos"))], [Ok("two")]);
        ui.press();
        ui.run_job(0);
        assert_eq!(ui.press(), ["close 1"]);
        assert_eq!(ui.run_job(0), ["translate nothing"]);
        assert_eq!(ui.run_job(0), ["capture", "open 2: Loading"]);
        assert_eq!(
            ui.run_job(0),
            ["translate dos into en", "show 2: Translation(\"two\")"]
        );
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn closing_the_popup_stops_its_translation_and_the_next_press_works() {
        let mut ui = Ui::new([Ok(Some("uno")), Ok(None)], []);
        ui.press();
        ui.run_job(0);
        ui.session.screen.closed(1);
        assert_eq!(ui.run_job(0), ["translate nothing"]);
        assert!(ui.presses.is_empty());

        // Its window can still be there for a moment.
        assert_eq!(ui.press(), ["close 1"]);
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 2: Message(\"No text was selected.\")"]
        );
    }

    #[test]
    fn a_press_waits_until_the_older_popup_is_gone_before_it_captures() {
        let mut ui = Ui::new([Ok(None), Ok(None)], []);
        ui.press();
        ui.run_job(0);
        ui.session.screen.slow_to_close.set(true);
        assert_eq!(ui.press(), ["close 1"]);
        // One more press must not overtake the popup either.
        assert_eq!(ui.press(), ["close 1"]);
        assert_eq!(ui.waiting_jobs(), 0, "the popup would get the Ctrl+C");
        ui.session.screen.slow_to_close.set(false);
        assert_eq!(ui.settle(), [""; 0]);
        assert_eq!(ui.waiting_jobs(), 1, "only the newest press captures");
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 2: Message(\"No text was selected.\")"]
        );
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn a_press_during_a_capture_keeps_the_older_popup_from_opening() {
        let mut ui = Ui::new([Ok(Some("uno")), Ok(None)], []);
        ui.press();
        ui.start_job(0).join().unwrap();
        assert_eq!(ui.press(), ["capture"]);
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 1: Message(\"No text was selected.\")"]
        );
        assert_eq!(ui.waiting_jobs(), 0);
    }

    #[test]
    fn a_press_that_was_replaced_before_its_capture_captures_nothing() {
        let mut ui = Ui::new([Ok(None)], []);
        ui.press();
        ui.press();
        ui.press();
        assert_eq!(ui.run_job(0), [""; 0]);
        assert_eq!(ui.run_job(0), [""; 0]);
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 1: Message(\"No text was selected.\")"]
        );
        assert!(ui.presses.is_empty());
    }

    #[test]
    fn a_press_that_was_replaced_while_it_waited_for_a_slow_capture_captures_nothing() {
        let mut ui = Ui::new([Ok(None), Ok(None)], []);
        let (end, slow) = mpsc::channel();
        ui.fakes.slow_capture.lock().unwrap().replace(slow);
        ui.press();
        let first = ui.start_job(0);
        while ui.log.0.lock().unwrap().is_empty() {
            thread::yield_now();
        }
        assert_eq!(ui.press(), ["capture"], "the first one");
        let second = ui.start_job(0);
        // Enough for the second one to get as far as it can.
        thread::sleep(Duration::from_millis(50));
        ui.press();
        end.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();
        assert_eq!(ui.settle(), [""; 0], "not the second one");
        assert_eq!(
            ui.run_job(0),
            ["capture", "open 1: Message(\"No text was selected.\")"]
        );
    }

    #[test]
    fn a_popup_that_was_opening_during_a_press_closes_without_a_request() {
        let mut ui = Ui::new([Ok(Some("uno")), Ok(None)], []);
        ui.press();
        ui.start_job(0).join().unwrap();
        ui.poll();
        assert_eq!(ui.log.take(), ["capture"]);
        assert_eq!(
            ui.press(),
            ["close 1"],
            "it never shows, or the next capture could copy from it"
        );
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
        ui.start_job(0).join().unwrap();
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(
            ui.presses[0].as_mut().poll(&mut context),
            Poll::Ready(Err("no window".to_owned()))
        );
        assert_eq!(ui.waiting_jobs(), 0);
    }

    #[test]
    fn copying_happens_off_the_ui_thread_and_says_copied_only_once_it_has_worked() {
        for (error, message) in [
            (None, "Copied"),
            (Some(CopyTextError::ClipboardBusy), "Not copied, try again"),
            (
                Some(CopyTextError::Os(OsError::new("SetClipboardData", 8))),
                "Not copied, try again",
            ),
        ] {
            let mut ui = Ui::new([], []);
            *ui.fakes.copy_error.lock().unwrap() = error;
            let session = Rc::clone(&ui.session);
            let platform = Arc::clone(&session.platform);
            let copy = copy_translation(&session.screen, platform, "hello".to_owned());
            let mut copy = std::pin::pin!(copy);
            let mut context = Context::from_waker(Waker::noop());
            assert_eq!(copy.as_mut().poll(&mut context), Poll::Pending);
            assert_eq!(ui.run_job(0), ["copy hello"]);
            assert_eq!(copy.as_mut().poll(&mut context), Poll::Ready(message));
        }
    }

    /// Runs `try_until` with an answer for each attempt; returns its result and the attempts.
    fn attempts(answers: &[bool]) -> (bool, usize) {
        let (pauses, tried) = (Cell::new(0), Cell::new(0));
        let pause = || {
            pauses.set(pauses.get() + 1);
            std::future::ready(())
        };
        let done = || {
            tried.set(tried.get() + 1);
            assert_eq!(
                pauses.get(),
                tried.get(),
                "a pause goes before each attempt"
            );
            answers[tried.get() - 1]
        };
        let result = std::pin::pin!(try_until(3, pause, done));
        match result.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => (result, tried.get()),
            Poll::Pending => unreachable!("nothing makes it wait"),
        }
    }

    #[test]
    fn what_needs_a_moment_is_tried_again_but_not_forever() {
        assert_eq!(attempts(&[true]), (true, 1));
        assert_eq!(attempts(&[false, true]), (true, 2));
        assert_eq!(attempts(&[false, false, false]), (false, 3));
    }

    const APPLICATION: Foreground = Foreground::Other(1);
    const ANOTHER: Foreground = Foreground::Other(2);

    #[test]
    fn a_popup_closes_once_another_window_has_the_focus_it_had() {
        for other in [APPLICATION, ANOTHER] {
            let mut watch = Watch::new(APPLICATION, Some(true));
            assert_eq!(watch.look(Foreground::This), Next::Wait);
            assert_eq!(watch.look(other), Next::Close);
            // It can lose it before the first look.
            let mut watch = Watch::new(APPLICATION, Some(true));
            assert_eq!(watch.look(other), Next::Close);
        }
    }

    #[test]
    fn a_popup_without_the_focus_asks_for_it_while_the_user_stays_where_they_were() {
        let mut watch = Watch::new(APPLICATION, Some(false));
        assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
        assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
        assert_eq!(watch.look(ANOTHER), Next::Close);

        // Once it has it, it never takes it back.
        let mut watch = Watch::new(APPLICATION, Some(false));
        assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
        assert_eq!(watch.look(Foreground::This), Next::Wait);
        assert_eq!(watch.look(APPLICATION), Next::Close);
    }

    #[test]
    fn a_popup_that_never_gets_the_focus_stops_asking_and_still_closes() {
        let mut watch = Watch::new(APPLICATION, Some(false));
        for _ in 0..FOCUS_REQUESTS {
            assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
        }
        assert_eq!(watch.look(APPLICATION), Next::Wait);
        assert_eq!(watch.look(APPLICATION), Next::Wait);
        assert_eq!(watch.look(ANOTHER), Next::Close);
    }

    #[test]
    fn a_moment_without_any_focus_changes_nothing() {
        let mut watch = Watch::new(APPLICATION, Some(true));
        assert_eq!(watch.look(Foreground::Nobody), Next::Wait);
        assert_eq!(watch.look(Foreground::This), Next::Wait);
        assert_eq!(watch.look(Foreground::Nobody), Next::Wait);
        assert_eq!(watch.look(APPLICATION), Next::Close);

        let mut watch = Watch::new(APPLICATION, Some(false));
        assert_eq!(watch.look(Foreground::Nobody), Next::Wait);
        assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
    }

    #[test]
    fn an_application_that_gets_the_focus_back_after_the_popup_opened_is_where_the_user_was() {
        let mut watch = Watch::new(Foreground::Nobody, Some(false));
        assert_eq!(watch.look(Foreground::Nobody), Next::Wait);
        assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
        assert_eq!(watch.look(Foreground::Nobody), Next::Wait);
        assert_eq!(watch.look(APPLICATION), Next::AskForFocus);
        assert_eq!(watch.look(ANOTHER), Next::Close);

        // Once the popup had the focus, that no longer matters.
        let mut watch = Watch::new(Foreground::Nobody, Some(true));
        assert_eq!(watch.look(APPLICATION), Next::Close);
    }

    #[test]
    fn a_popup_that_may_have_had_the_focus_never_takes_it() {
        for before in [APPLICATION, Foreground::Nobody] {
            let mut watch = Watch::new(before, None);
            assert_eq!(watch.look(APPLICATION), Next::Wait);
            assert_eq!(watch.look(ANOTHER), Next::Close);

            let mut watch = Watch::new(before, None);
            assert_eq!(watch.look(Foreground::This), Next::Wait);
            assert_eq!(watch.look(APPLICATION), Next::Close);
        }
    }

    /// A desktop whose steps can fail.
    struct Steps {
        places: Mutex<VecDeque<Result<(), OsError>>>,
        shown: Result<bool, OsError>,
    }

    impl Desktop for Steps {
        fn cursor_monitor(&self) -> Result<CursorMonitor, OsError> {
            unreachable!("the place is known")
        }

        fn set_window_rect(&self, _: isize, rect: PhysicalRect) -> Result<PhysicalRect, OsError> {
            self.places
                .lock()
                .unwrap()
                .pop_front()
                .unwrap()
                .map(|()| rect)
        }

        fn show_in_front(&self, _: isize) -> Result<bool, OsError> {
            self.shown
        }

        fn foreground(&self, _: isize) -> Foreground {
            unreachable!("showing a window does not look")
        }
    }

    #[test]
    fn a_popup_that_is_shown_keeps_its_focus_result_even_if_it_cannot_be_placed_again() {
        let error = OsError::new("SetWindowPos", 5);
        let show = |places: [Result<(), OsError>; 2], shown| {
            let steps = Steps {
                places: Mutex::new(places.into()),
                shown,
            };
            show_at(&steps, 1, MONITOR.work_area)
        };
        for focused in [true, false] {
            assert_eq!(show([Ok(()), Ok(())], Ok(focused)), Ok(focused));
            assert_eq!(show([Ok(()), Err(error)], Ok(focused)), Ok(focused));
        }
        // It is not on the screen.
        assert_eq!(show([Err(error), Ok(())], Ok(true)), Err(error));
        assert_eq!(show([Ok(()), Ok(())], Err(error)), Err(error));
    }

    #[test]
    fn nothing_is_left_to_do_for_a_popup_that_is_gone() {
        for has_focus in [true, false] {
            let mut watch = Watch::new(APPLICATION, Some(has_focus));
            assert_eq!(watch.look(Foreground::Gone), Next::Stop);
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
