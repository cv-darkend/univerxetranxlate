//! The order of a selection capture, apart from the system calls so that it is tested everywhere.

use std::time::Duration;

use crate::{OsError, SelectionError};

/// How long the application may take to put the selection on the clipboard.
const COPY_TIMEOUT: Duration = Duration::from_millis(600);
/// How long the user may hold the hotkey. Holding it for a second must still work.
const HOTKEY_TIMEOUT: Duration = Duration::from_secs(2);
/// How long to insist on reading a clipboard that another program has locked.
const READ_TIMEOUT: Duration = Duration::from_millis(500);
/// The same for restoring it. Longer, because giving up loses what the user had copied.
const RESTORE_TIMEOUT: Duration = Duration::from_secs(3);
/// The pause between two looks at the keyboard or the clipboard.
const POLL: Duration = Duration::from_millis(10);

/// Why a clipboard operation did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Another program has the clipboard open; it normally closes it within milliseconds.
    Busy,
    Failed(OsError),
}

/// What a capture needs from the operating system.
pub(crate) trait CaptureSystem {
    /// The clipboard content. It has no `Debug` on purpose.
    type Snapshot;

    /// The non-modifier key of the hotkey is physically down.
    fn hotkey_is_down(&mut self) -> bool;
    /// Copies the clipboard content, with the sequence number it had. Fails if there is text that
    /// cannot be copied.
    fn snapshot(&mut self) -> Result<(Self::Snapshot, u32), Fault>;
    /// A number that changes whenever the clipboard does.
    fn sequence(&mut self) -> u32;
    fn release_modifiers(&mut self) -> Result<(), OsError>;
    fn send_copy(&mut self) -> Result<(), OsError>;
    fn read_text(&mut self) -> Result<Option<String>, Fault>;
    /// Replaces the clipboard content. After a failure it can be called again.
    fn restore(&mut self, snapshot: &Self::Snapshot) -> Result<(), Fault>;
    /// Time since any fixed moment.
    fn now(&mut self) -> Duration;
    fn sleep(&mut self, time: Duration);
}

/// Reads the selected text and leaves the clipboard as it was.
///
/// The hotkey's letter must be up before anything is sent: releasing Ctrl while the letter repeats
/// would type it over the user's selection.
pub(crate) fn capture<S: CaptureSystem>(system: &mut S) -> Result<Option<String>, SelectionError> {
    wait_for_hotkey_release(system)?;
    let (snapshot, before) = remember(system)?;
    let copied = copy_and_read(system, before);
    // The only way out once Ctrl+C may have been sent.
    if system.sequence() != before {
        retry(system, RESTORE_TIMEOUT, |_| true, |s| s.restore(&snapshot))
            .map_err(|_| SelectionError::ClipboardNotRestored)?;
    }
    copied
}

fn wait_for_hotkey_release<S: CaptureSystem>(system: &mut S) -> Result<(), SelectionError> {
    let deadline = system.now() + HOTKEY_TIMEOUT;
    while system.hotkey_is_down() {
        if system.now() >= deadline {
            return Err(SelectionError::HotkeyHeld);
        }
        system.sleep(POLL);
    }
    Ok(())
}

/// Copies the clipboard content while nobody changes it. Without this check, content that arrives
/// during the copy would later pass for the selection and be replaced with older content.
fn remember<S: CaptureSystem>(system: &mut S) -> Result<(S::Snapshot, u32), SelectionError> {
    retry(system, READ_TIMEOUT, is_busy, |s| {
        let (snapshot, sequence) = s.snapshot()?;
        if s.sequence() == sequence {
            Ok((snapshot, sequence))
        } else {
            Err(Fault::Busy)
        }
    })
    .map_err(unreadable)
}

fn copy_and_read<S: CaptureSystem>(
    system: &mut S,
    before: u32,
) -> Result<Option<String>, SelectionError> {
    system
        .release_modifiers()
        .map_err(SelectionError::CopyNotSent)?;
    let deadline = system.now() + COPY_TIMEOUT;
    system.send_copy().map_err(SelectionError::CopyNotSent)?;

    // Applications may change the clipboard in several steps, so a change without text is not the
    // end: the text may still come.
    let mut seen = before;
    loop {
        let sequence = system.sequence();
        if sequence != seen {
            seen = sequence;
            let text = retry(system, READ_TIMEOUT, is_busy, S::read_text).map_err(unreadable)?;
            if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
                return Ok(Some(text));
            }
        }
        if system.now() >= deadline {
            return Ok(None);
        }
        system.sleep(POLL);
    }
}

fn is_busy(fault: Fault) -> bool {
    fault == Fault::Busy
}

fn unreadable(fault: Fault) -> SelectionError {
    match fault {
        Fault::Busy => SelectionError::ClipboardBusy,
        Fault::Failed(error) => SelectionError::ClipboardUnreadable(error),
    }
}

/// Repeats `operation` until it works, fails for good, or `timeout` passes.
fn retry<S: CaptureSystem, T>(
    system: &mut S,
    timeout: Duration,
    can_retry: fn(Fault) -> bool,
    mut operation: impl FnMut(&mut S) -> Result<T, Fault>,
) -> Result<T, Fault> {
    let deadline = system.now() + timeout;
    loop {
        match operation(system) {
            Err(fault) if can_retry(fault) && system.now() < deadline => system.sleep(POLL),
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "what the user had copied";
    const SELECTED: &str = "  señal 信号 🙂\r\n";
    const ERROR: OsError = OsError {
        operation: "FakeCall",
        code: 7,
    };

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Step {
        Snapshot,
        ReleaseModifiers,
        SendCopy,
        ReadText,
        Restore,
    }
    use Step::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Content {
        Empty,
        Text(&'static str),
        Image,
    }

    /// A clipboard, a keyboard and a clock that only moves when the capture sleeps.
    struct Fake {
        now: Duration,
        steps: Vec<Step>,
        clipboard: Content,
        sequence: u32,
        /// What the application puts on the clipboard, and how long after Ctrl+C.
        copies: Vec<(Duration, Content)>,
        copy_sent_at: Option<Duration>,
        hotkey_down_until: Duration,
        /// Answers of each operation before it works; the last one repeats if it must never work.
        snapshot_faults: Faults,
        read_faults: Faults,
        restore_faults: Faults,
        release: Result<(), OsError>,
        send: Result<(), OsError>,
        /// Another program changes the clipboard right after the first snapshot.
        change_after_snapshot: bool,
    }

    #[derive(Default)]
    struct Faults {
        first: Vec<Fault>,
        forever: Option<Fault>,
    }

    impl Faults {
        fn first(count: usize, fault: Fault) -> Self {
            Self {
                first: vec![fault; count],
                forever: None,
            }
        }

        fn forever(fault: Fault) -> Self {
            Self {
                first: vec![],
                forever: Some(fault),
            }
        }

        fn next(&mut self) -> Result<(), Fault> {
            self.first.pop().or(self.forever).map_or(Ok(()), Err)
        }
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// An application that copies `copies` after Ctrl+C.
    fn fake(copies: &[(u64, Content)]) -> Fake {
        Fake {
            now: ms(5_000),
            steps: vec![],
            clipboard: Content::Text(OLD),
            sequence: 40,
            copies: copies.iter().map(|(at, c)| (ms(*at), c.clone())).collect(),
            copy_sent_at: None,
            hotkey_down_until: Duration::ZERO,
            snapshot_faults: Faults::default(),
            read_faults: Faults::default(),
            restore_faults: Faults::default(),
            release: Ok(()),
            send: Ok(()),
            change_after_snapshot: false,
        }
    }

    impl Fake {
        fn set(&mut self, content: Content) {
            self.clipboard = content;
            self.sequence += 1;
        }

        fn elapsed(&self) -> Duration {
            self.now - ms(5_000)
        }

        fn count(&self, step: Step) -> usize {
            self.steps.iter().filter(|s| **s == step).count()
        }
    }

    impl CaptureSystem for Fake {
        type Snapshot = Content;

        fn hotkey_is_down(&mut self) -> bool {
            self.elapsed() < self.hotkey_down_until
        }

        fn snapshot(&mut self) -> Result<(Content, u32), Fault> {
            self.steps.push(Snapshot);
            self.snapshot_faults.next()?;
            let snapshot = (self.clipboard.clone(), self.sequence);
            if std::mem::take(&mut self.change_after_snapshot) {
                self.set(Content::Text("copied by the user just now"));
            }
            Ok(snapshot)
        }

        fn sequence(&mut self) -> u32 {
            self.sequence
        }

        fn release_modifiers(&mut self) -> Result<(), OsError> {
            self.steps.push(ReleaseModifiers);
            self.release
        }

        fn send_copy(&mut self) -> Result<(), OsError> {
            self.steps.push(SendCopy);
            self.copy_sent_at = Some(self.now);
            self.sleep(Duration::ZERO);
            self.send
        }

        fn read_text(&mut self) -> Result<Option<String>, Fault> {
            self.steps.push(ReadText);
            self.read_faults.next()?;
            Ok(match self.clipboard {
                Content::Text(text) => Some(text.to_owned()),
                _ => None,
            })
        }

        fn restore(&mut self, snapshot: &Content) -> Result<(), Fault> {
            self.steps.push(Restore);
            self.restore_faults.next()?;
            self.set(snapshot.clone());
            Ok(())
        }

        fn now(&mut self) -> Duration {
            self.now
        }

        fn sleep(&mut self, time: Duration) {
            self.now += time;
            let Some(sent) = self.copy_sent_at else {
                return;
            };
            while self
                .copies
                .first()
                .is_some_and(|(at, _)| sent + *at <= self.now)
            {
                let (_, content) = self.copies.remove(0);
                self.set(content);
            }
        }
    }

    #[test]
    fn a_selection_is_read_in_the_specified_order_and_the_clipboard_restored() {
        for old in [Content::Text(OLD), Content::Image, Content::Empty] {
            let mut system = fake(&[(30, Content::Text(SELECTED))]);
            system.clipboard = old.clone();
            assert_eq!(capture(&mut system), Ok(Some(SELECTED.to_owned())));
            assert_eq!(
                system.steps,
                [Snapshot, ReleaseModifiers, SendCopy, ReadText, Restore]
            );
            assert_eq!(system.clipboard, old);
        }
    }

    #[test]
    fn nothing_selected_ends_at_the_limit_without_touching_the_clipboard() {
        let mut system = fake(&[]);
        assert_eq!(capture(&mut system), Ok(None));
        assert_eq!(system.steps, [Snapshot, ReleaseModifiers, SendCopy]);
        assert_eq!(system.elapsed(), ms(600));
        assert_eq!(system.sequence, 40);
    }

    #[test]
    fn a_copy_counts_until_the_limit_and_not_after_it() {
        let mut system = fake(&[(600, Content::Text(SELECTED))]);
        assert_eq!(capture(&mut system), Ok(Some(SELECTED.to_owned())));
        assert_eq!(system.clipboard, Content::Text(OLD));

        let mut system = fake(&[(610, Content::Text(SELECTED))]);
        assert_eq!(capture(&mut system), Ok(None));
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_change_without_text_is_no_selection_and_is_undone() {
        for copied in [Content::Image, Content::Empty, Content::Text(" \r\n\t")] {
            let mut system = fake(&[(20, copied)]);
            assert_eq!(capture(&mut system), Ok(None));
            assert_eq!(system.elapsed(), ms(600));
            assert_eq!(system.steps.last(), Some(&Restore));
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn text_that_follows_an_emptied_clipboard_is_read() {
        let mut system = fake(&[(20, Content::Empty), (90, Content::Text(SELECTED))]);
        assert_eq!(capture(&mut system), Ok(Some(SELECTED.to_owned())));
        assert_eq!(system.count(ReadText), 2);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_clipboard_locked_for_a_moment_is_tried_again() {
        let mut system = fake(&[(10, Content::Text(SELECTED))]);
        system.snapshot_faults = Faults::first(3, Fault::Busy);
        system.read_faults = Faults::first(3, Fault::Busy);
        system.restore_faults = Faults::first(3, Fault::Busy);
        assert_eq!(capture(&mut system), Ok(Some(SELECTED.to_owned())));
        assert_eq!(system.count(Snapshot), 4);
        assert_eq!(system.count(ReadText), 4);
        assert_eq!(system.count(Restore), 4);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn nothing_is_sent_if_the_clipboard_cannot_be_remembered() {
        for (fault, error) in [
            (Fault::Busy, SelectionError::ClipboardBusy),
            (
                Fault::Failed(ERROR),
                SelectionError::ClipboardUnreadable(ERROR),
            ),
        ] {
            let mut system = fake(&[(10, Content::Text(SELECTED))]);
            system.snapshot_faults = Faults::forever(fault);
            assert_eq!(capture(&mut system), Err(error));
            assert_eq!(system.count(Snapshot), system.steps.len());
            assert!(system.elapsed() <= ms(500));
            assert_eq!(system.sequence, 40);
        }
    }

    #[test]
    fn a_change_during_the_snapshot_is_neither_lost_nor_taken_for_the_selection() {
        let mut system = fake(&[]);
        system.change_after_snapshot = true;
        assert_eq!(capture(&mut system), Ok(None));
        assert_eq!(
            system.steps,
            [Snapshot, Snapshot, ReleaseModifiers, SendCopy]
        );
        assert_eq!(
            system.clipboard,
            Content::Text("copied by the user just now")
        );
    }

    #[test]
    fn a_rejected_key_event_is_reported_and_the_clipboard_kept() {
        let mut system = fake(&[(0, Content::Text(SELECTED))]);
        system.release = Err(ERROR);
        assert_eq!(
            capture(&mut system),
            Err(SelectionError::CopyNotSent(ERROR))
        );
        assert_eq!(system.steps, [Snapshot, ReleaseModifiers]);
        assert_eq!(system.clipboard, Content::Text(OLD));

        // Even if part of the keys arrived and the application copied.
        let mut system = fake(&[(0, Content::Text(SELECTED))]);
        system.send = Err(ERROR);
        assert_eq!(
            capture(&mut system),
            Err(SelectionError::CopyNotSent(ERROR))
        );
        assert_eq!(
            system.steps,
            [Snapshot, ReleaseModifiers, SendCopy, Restore]
        );
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_failed_read_is_an_error_and_the_clipboard_is_restored() {
        for (fault, error) in [
            (Fault::Busy, SelectionError::ClipboardBusy),
            (
                Fault::Failed(ERROR),
                SelectionError::ClipboardUnreadable(ERROR),
            ),
        ] {
            let mut system = fake(&[(10, Content::Text(SELECTED))]);
            system.read_faults = Faults::forever(fault);
            assert_eq!(capture(&mut system), Err(error));
            assert_eq!(system.steps.last(), Some(&Restore));
            assert!(system.elapsed() <= ms(1_100));
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn a_clipboard_that_cannot_be_restored_is_reported_after_bounded_attempts() {
        for fault in [Fault::Busy, Fault::Failed(ERROR)] {
            let mut system = fake(&[(10, Content::Text(SELECTED))]);
            system.restore_faults = Faults::forever(fault);
            assert_eq!(
                capture(&mut system),
                Err(SelectionError::ClipboardNotRestored)
            );
            assert!(system.count(Restore) > 100);
            assert!(system.elapsed() <= ms(3_100));
        }
    }

    #[test]
    fn a_failed_restore_that_works_later_is_not_an_error() {
        let mut system = fake(&[(10, Content::Text(SELECTED))]);
        system.restore_faults = Faults::first(2, Fault::Failed(ERROR));
        assert_eq!(capture(&mut system), Ok(Some(SELECTED.to_owned())));
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn nothing_is_sent_while_the_hotkey_is_down() {
        let mut system = fake(&[(10, Content::Text(SELECTED))]);
        system.hotkey_down_until = ms(1_000);
        assert_eq!(capture(&mut system), Ok(Some(SELECTED.to_owned())));
        assert_eq!(system.elapsed(), ms(1_010));

        let mut system = fake(&[(10, Content::Text(SELECTED))]);
        system.hotkey_down_until = Duration::MAX;
        assert_eq!(capture(&mut system), Err(SelectionError::HotkeyHeld));
        assert_eq!(system.steps, []);
        assert_eq!(system.elapsed(), ms(2_000));
    }

    #[test]
    fn errors_never_show_the_text() {
        type Break = fn(&mut Fake);
        let breaks: [Break; 6] = [
            |s| s.hotkey_down_until = Duration::MAX,
            |s| s.snapshot_faults = Faults::forever(Fault::Busy),
            |s| s.send = Err(ERROR),
            |s| s.read_faults = Faults::forever(Fault::Busy),
            |s| s.read_faults = Faults::forever(Fault::Failed(ERROR)),
            |s| s.restore_faults = Faults::forever(Fault::Failed(ERROR)),
        ];
        for break_it in breaks {
            let mut system = fake(&[(10, Content::Text(SELECTED))]);
            break_it(&mut system);
            let error = capture(&mut system).expect_err("the capture must fail");
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains("señal") && !shown.contains(OLD), "{shown}");
        }
    }
}
