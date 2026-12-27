//! The order of a selection capture, apart from the system calls so that it is tested everywhere.
//!
//! Ctrl+C is a request that the application answers whenever it wants, and the clipboard has a
//! single content for everybody. So each content is attributed to the program that put it there:
//!
//! - **The application that got the Ctrl+C**, recognized by its executable files: that is the
//!   selection. It is undone, also when it comes after the answer; a [`Guard`] waits for it.
//! - **The application of an earlier capture** whose copy comes late: undone and ignored.
//! - **Nobody.** Some applications copy without a window, and Windows then does not say who it was.
//!   While the capture waits for the copy it counts as the selection. Afterwards it is undone only
//!   if it is the selection once more.
//! - **Any other program**: neither the selection nor touched. It is what the user has now, and
//!   from then on what is guarded. An application that lets an unrelated program copy for it is
//!   not recognized: the answer is that no text was selected, and the copy stays.
//!
//! A copy with the mark that password managers use is undone like any other, but never read: the
//! answer is that no text was selected.

use std::time::Duration;

use crate::{CopyTextError, OsError, SelectionError};

/// How long the application may take to put the selection on the clipboard.
const COPY_TIMEOUT: Duration = Duration::from_millis(600);
/// How long the user may hold the keys. Holding them for a second must still work.
const KEYS_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the focus may take to arrive at a window, for example after one of ours has closed.
const FOCUS_TIMEOUT: Duration = Duration::from_millis(300);
/// How long to insist on reading a clipboard that another program has locked.
const READ_TIMEOUT: Duration = Duration::from_millis(500);
/// The same for restoring it. Longer, because giving up loses what the user had copied.
const RESTORE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long after the answer a late copy is still undone.
const GUARD_TIME: Duration = Duration::from_secs(5);
/// The pause between two looks at the keyboard or the clipboard.
pub(crate) const POLL: Duration = Duration::from_millis(10);

/// Why a clipboard operation did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Another program has the clipboard open, or its owner does not answer.
    Busy,
    Failed(OsError),
}

impl From<OsError> for Fault {
    fn from(error: OsError) -> Self {
        Self::Failed(error)
    }
}

/// What a capture needs from the operating system.
pub(crate) trait CaptureSystem {
    /// A clipboard content. It has no `Debug` on purpose.
    type Snapshot;
    type Clipboard<'a>: OpenClipboard<Snapshot = Self::Snapshot>
    where
        Self: 'a;

    /// The letter of the hotkey or any modifier is physically down.
    fn keys_are_down(&mut self) -> bool;
    /// The programs that get what the user presses: any key or mouse button, except the hotkey and
    /// Esc, that is down or was pressed since the last look or [`Self::send_copy`].
    fn user_input(&mut self) -> Vec<String>;
    /// The application that has the focus.
    fn target(&mut self) -> Target;
    fn release_modifiers(&mut self) -> Result<(), OsError>;
    fn send_copy(&mut self) -> Result<(), OsError>;
    /// A number that changes whenever the clipboard does.
    fn sequence(&mut self) -> u32;
    fn open(&mut self) -> Result<Self::Clipboard<'_>, Fault>;
    /// Time since any fixed moment.
    fn now(&mut self) -> Duration;
    fn sleep(&mut self, time: Duration);
}

/// Who gets the keys that we send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// An application, by its programs.
    Programs(Vec<String>),
    /// No window has the focus, as happens for a moment while it moves.
    Nobody,
    /// An application, but Windows does not let it get our keys.
    Refuses,
}

/// The clipboard while no other program can change it.
pub(crate) trait OpenClipboard {
    type Snapshot;

    fn sequence(&self) -> u32;
    /// The program that put the content there, if it did so with a window that still exists.
    fn owner(&self) -> Option<String>;
    /// The content asks not to be read by programs that watch the clipboard.
    fn is_private(&self) -> bool;
    fn text(&self) -> Result<Option<String>, OsError>;
    /// Copies the whole content. Fails if it could not come back well enough.
    fn snapshot(&self) -> Result<Self::Snapshot, OsError>;
    /// Replaces the content and closes the clipboard. Returns the new sequence number.
    fn replace(self, snapshot: &Self::Snapshot) -> Result<u32, OsError>;
}

/// The user's clipboard content during a capture and for a while after it.
pub(crate) struct Guard<T> {
    snapshot: T,
    /// The sequence number while the clipboard has that content.
    clean: u32,
    /// The programs of the application that got the Ctrl+C.
    targets: Vec<String>,
    /// Those of earlier captures, whose copy may still come.
    earlier: Vec<String>,
    /// The sequence number of the application's copy.
    copied: Option<u32>,
    /// The sequence number of a change that came before the user did anything.
    noticed: Option<u32>,
    selection: Option<String>,
    until: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The clipboard has the user's content.
    Clean,
    /// There is nothing to guard any more: the user may be copying in the application.
    Ended,
}

/// Waits until the user has let go of the letter and every modifier.
///
/// Sending a modifier up while the user holds it would turn the next Ctrl+Q into a typed "q", and
/// so would a letter that repeats. Either replaces the user's selection.
pub(crate) fn wait_for_keys<S: CaptureSystem>(system: &mut S) -> Result<(), SelectionError> {
    let deadline = system.now() + KEYS_TIMEOUT;
    while system.keys_are_down() {
        if system.now() >= deadline {
            return Err(SelectionError::HotkeyHeld);
        }
        system.sleep(POLL);
    }
    Ok(())
}

/// Reads the selected text and puts the clipboard back. Call it after [`wait_for_keys`].
///
/// `guard` is what the previous capture left there. If this one leaves a guard, [`tend`] has to be
/// called every [`POLL`] until it ends.
pub(crate) fn capture<S: CaptureSystem>(
    system: &mut S,
    guard: &mut Option<Guard<S::Snapshot>>,
) -> Result<Option<String>, SelectionError> {
    // A late copy of the previous capture must not pass for the user's content. And while another
    // program has the clipboard locked, the application could not copy.
    if let Some(earlier) = guard {
        let state = retry(
            system,
            READ_TIMEOUT,
            |_| true,
            |s| {
                let state = watch(s, earlier)?;
                // The end is only seen once, so nothing may repeat this look after it.
                if state == State::Clean {
                    s.open()?;
                }
                Ok(state)
            },
        );
        if state.map_err(unreadable)? == State::Ended {
            *guard = None;
        }
    }
    // Without our keys there is no copy to wait for. The user may copy by hand instead, and Windows
    // hides those keys from us too, so nothing would tell that copy from a late one.
    let focus_deadline = system.now() + FOCUS_TIMEOUT;
    let mut target = system.target();
    while target == Target::Nobody && system.now() < focus_deadline {
        system.sleep(POLL);
        target = system.target();
    }
    let Target::Programs(targets) = target else {
        return Ok(None);
    };
    let mut current = match guard.take() {
        Some(earlier) => earlier.renew(targets),
        None => {
            let new = remember(system, targets)?;
            // That can take a while, and the keys go to whoever has the focus now.
            if system.target() != Target::Programs(new.targets.clone()) {
                return Ok(None);
            }
            new
        }
    };

    let answer = copy_and_read(system, &mut current);

    // The only way out once Ctrl+C may have been sent.
    let state = retry(
        system,
        RESTORE_TIMEOUT,
        |_| true,
        |s| watch(s, &mut current),
    );
    current.until = system.now() + GUARD_TIME;
    if state != Ok(State::Ended) {
        *guard = Some(current);
    }
    match state {
        Ok(_) => answer,
        Err(_) => Err(SelectionError::ClipboardNotRestored),
    }
}

/// Makes `content` what the user has copied, and what the guard protects if there is one.
pub(crate) fn copy<S: CaptureSystem>(
    system: &mut S,
    guard: &mut Option<Guard<S::Snapshot>>,
    content: S::Snapshot,
) -> Result<(), CopyTextError> {
    let copied = retry(system, READ_TIMEOUT, is_busy, |s| {
        let replaced = s.open()?.replace(&content);
        match guard {
            // What a failure leaves there is not the user's.
            Some(guard) => guard.settle(s, replaced)?,
            None => drop(replaced?),
        }
        Ok(())
    });
    match copied {
        Ok(()) => {
            if let Some(guard) = guard {
                guard.adopt(content, guard.clean);
            }
            Ok(())
        }
        Err(Fault::Busy) => Err(CopyTextError::ClipboardBusy),
        Err(Fault::Failed(error)) => Err(CopyTextError::Os(error)),
    }
}

/// Undoes a copy that came after the answer. Returns whether the guard is still needed.
pub(crate) fn tend<S: CaptureSystem>(system: &mut S, guard: &mut Guard<S::Snapshot>) -> bool {
    match watch(system, guard) {
        Ok(State::Clean) => system.now() < guard.until,
        Ok(State::Ended) => false,
        // A copy that could not be undone yet gets more time.
        Err(_) => system.now() < guard.until + RESTORE_TIMEOUT,
    }
}

impl<T> Guard<T> {
    fn new(snapshot: T, clean: u32, targets: Vec<String>) -> Self {
        Self {
            snapshot,
            clean,
            targets,
            earlier: Vec::new(),
            copied: None,
            noticed: None,
            selection: None,
            until: Duration::ZERO,
        }
    }

    /// The same content for a new capture.
    fn renew(self, targets: Vec<String>) -> Self {
        let mut earlier = self.earlier;
        earlier.extend(self.targets);
        earlier.sort();
        earlier.dedup();
        Self {
            earlier,
            ..Self::new(self.snapshot, self.clean, targets)
        }
    }

    /// Another program, or this one for the user, copied this, and now it is what the user has.
    fn adopt(&mut self, snapshot: T, sequence: u32) {
        self.snapshot = snapshot;
        self.clean = sequence;
        self.noticed = None;
    }

    /// The content with this sequence number is the application's copy.
    fn mark_copy(&mut self, sequence: u32) {
        self.copied = Some(sequence);
        self.noticed = Some(sequence);
    }

    /// The program is part of an application that got a Ctrl+C.
    fn sent_to(&self, program: &String) -> bool {
        self.targets.contains(program) || self.earlier.contains(program)
    }

    /// Records the result of a restore.
    fn settle<S: CaptureSystem>(
        &mut self,
        system: &mut S,
        restored: Result<u32, OsError>,
    ) -> Result<(), OsError> {
        match restored {
            Ok(sequence) => self.clean = sequence,
            // It may have emptied the clipboard already. What is there now, without an owner, still
            // has to be replaced.
            Err(error) => {
                self.mark_copy(system.sequence());
                return Err(error);
            }
        }
        Ok(())
    }

    /// The content is there because of a capture: the application copied it.
    fn is_copy<C: OpenClipboard>(&self, clipboard: &C) -> Result<bool, OsError> {
        if let Some(owner) = clipboard.owner() {
            return Ok(self.sent_to(&owner));
        }
        Ok(self.copied == Some(clipboard.sequence())
            || (self.selection.is_some() && clipboard.text()? == self.selection))
    }
}

/// Copies the clipboard content while nobody changes it. Without this check, content that arrives
/// during the copy would later be replaced with older content.
fn remember<S: CaptureSystem>(
    system: &mut S,
    targets: Vec<String>,
) -> Result<Guard<S::Snapshot>, SelectionError> {
    let (snapshot, sequence) = retry(system, READ_TIMEOUT, is_busy, |s| {
        let clipboard = s.open()?;
        let snapshot = clipboard.snapshot()?;
        // Reading can make the owner deliver content, which changes the number, so it goes last.
        let sequence = clipboard.sequence();
        drop(clipboard);
        if s.sequence() == sequence {
            Ok((snapshot, sequence))
        } else {
            Err(Fault::Busy)
        }
    })
    .map_err(unreadable)?;
    Ok(Guard::new(snapshot, sequence, targets))
}

fn copy_and_read<S: CaptureSystem>(
    system: &mut S,
    guard: &mut Guard<S::Snapshot>,
) -> Result<Option<String>, SelectionError> {
    system
        .release_modifiers()
        .map_err(SelectionError::CopyNotSent)?;
    let deadline = system.now() + COPY_TIMEOUT;
    system.send_copy().map_err(SelectionError::CopyNotSent)?;

    // Applications may change the clipboard in several steps, so a change without text is not the
    // end: the text may still come.
    let mut seen = guard.clean;
    loop {
        if system.sequence() != seen {
            match retry(system, READ_TIMEOUT, is_busy, |s| examine(s, guard)) {
                Ok(Change::Copy(_, Some(text))) if !text.trim().is_empty() => {
                    guard.selection = Some(text.clone());
                    return Ok(Some(text));
                }
                Ok(Change::Copy(sequence, _)) => seen = sequence,
                Ok(Change::Private) => return Ok(None),
                Ok(Change::NotOurs) => seen = guard.clean,
                Err(fault) => {
                    // Without an owner, nothing else would tell later that it has to be undone.
                    guard.mark_copy(system.sequence());
                    return Err(unreadable(fault));
                }
            }
        }
        if system.now() >= deadline {
            return Ok(None);
        }
        system.sleep(POLL);
    }
}

/// A change of the clipboard during the capture.
enum Change {
    /// The application made it: its sequence number and its text.
    Copy(u32, Option<String>),
    /// The same, but the content asks not to be read.
    Private,
    /// Of another program, or a late copy that is undone already.
    NotOurs,
}

/// Looks at a change during the capture.
fn examine<S: CaptureSystem>(
    system: &mut S,
    guard: &mut Guard<S::Snapshot>,
) -> Result<Change, Fault> {
    let clipboard = system.open()?;
    let (is_target, is_earlier) = match clipboard.owner() {
        Some(owner) => (
            guard.targets.contains(&owner),
            guard.earlier.contains(&owner),
        ),
        None => (true, false),
    };
    if is_target {
        if clipboard.is_private() {
            guard.mark_copy(clipboard.sequence());
            return Ok(Change::Private);
        }
        let text = clipboard.text()?;
        let sequence = clipboard.sequence();
        guard.mark_copy(sequence);
        return Ok(Change::Copy(sequence, text));
    }
    if is_earlier {
        let restored = clipboard.replace(&guard.snapshot);
        guard.settle(system, restored)?;
    } else {
        guard.adopt(clipboard.snapshot()?, clipboard.sequence());
    }
    Ok(Change::NotOurs)
}

/// Puts the user's content back if a copy of the application has replaced it. Content of another
/// program takes its place.
fn watch<S: CaptureSystem>(system: &mut S, guard: &mut Guard<S::Snapshot>) -> Result<State, Fault> {
    let sequence = system.sequence();
    // Once the user works in the application, its next copy may be theirs. Nothing tells the two
    // apart, so a copy that comes then stays.
    if guard.noticed != Some(sequence)
        && system
            .user_input()
            .iter()
            .any(|program| guard.sent_to(program))
    {
        return Ok(State::Ended);
    }
    if sequence == guard.clean {
        return Ok(State::Clean);
    }
    guard.noticed = Some(sequence);
    let clipboard = system.open()?;
    if clipboard.sequence() != sequence {
        return Err(Fault::Busy);
    }
    if !guard.is_copy(&clipboard)? {
        return Ok(match clipboard.snapshot() {
            Ok(snapshot) => {
                guard.adopt(snapshot, clipboard.sequence());
                State::Clean
            }
            // It is still theirs, but it cannot be put back.
            Err(_) => State::Ended,
        });
    }
    let restored = clipboard.replace(&guard.snapshot);
    guard.settle(system, restored)?;
    Ok(State::Clean)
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
    use std::ops::Range;

    use super::*;

    const OLD: &str = "what the user had copied";
    const NEW: &str = "copied by another program";
    const SELECTED: &str = "  señal 信号 🙂\r\n";
    const ERROR: OsError = OsError {
        operation: "FakeCall",
        code: 7,
    };

    type Owner = Option<&'static str>;
    /// The application under test has two programs.
    const APP: Owner = Some("app.exe");
    const APP_CHILD: Owner = Some("app-browser.exe");
    const SECOND_APP: Owner = Some("second.exe");
    const OTHER: Owner = Some("other.exe");
    const NOBODY: Owner = None;

    const START: Duration = Duration::from_secs(5);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Step {
        Snapshot,
        ReleaseModifiers,
        SendCopy,
        ReadText,
        Restore,
    }
    use Step::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Content {
        Empty,
        Text(&'static str),
        Secret(&'static str),
        Image,
    }

    #[derive(Clone, Copy)]
    enum Focus {
        On(&'static [Owner]),
        Nowhere,
        Refusing,
    }
    use Focus::*;

    /// A clipboard, a keyboard and a clock that only moves when somebody sleeps.
    struct Fake {
        now: Duration,
        steps: Vec<Step>,
        clipboard: Content,
        owner: Owner,
        sequence: u32,
        /// Changes to come: when, what, and who makes them.
        changes: Vec<(Duration, Content, Owner)>,
        /// What the focused application does on Ctrl+C, with times relative to it.
        copies: Vec<(u64, Content, Owner)>,
        focus: Focus,
        /// When the focus moves, and where to.
        moves: Option<(Duration, Focus)>,
        keys_down_until: Duration,
        /// When the user presses other keys in the focused application.
        user_acts: Range<Duration>,
        /// When another program has the clipboard open.
        locked: Range<Duration>,
        snapshot_error: bool,
        text_error: bool,
        /// How many restores fail before one works.
        failing_restores: usize,
        /// They fail after they have emptied the clipboard.
        failures_empty_it: bool,
        release: Result<(), OsError>,
        send: Result<(), OsError>,
        /// Another program changes the clipboard right after the first snapshot.
        change_after_snapshot: bool,
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// Moments since the start of the test.
    fn at(range: Range<u64>) -> Range<Duration> {
        START + ms(range.start)..START + ms(range.end)
    }

    fn fake(copies: &[(u64, Content, Owner)]) -> Fake {
        Fake {
            now: START,
            steps: vec![],
            clipboard: Content::Text(OLD),
            owner: OTHER,
            sequence: 40,
            changes: vec![],
            copies: copies.to_vec(),
            focus: On(&[APP, APP_CHILD]),
            moves: None,
            keys_down_until: Duration::ZERO,
            user_acts: at(0..0),
            locked: at(0..0),
            snapshot_error: false,
            text_error: false,
            failing_restores: 0,
            failures_empty_it: false,
            release: Ok(()),
            send: Ok(()),
            change_after_snapshot: false,
        }
    }

    /// An application that copies the selection after some milliseconds.
    fn copying_at(millis: u64) -> Fake {
        fake(&[(millis, Content::Text(SELECTED), APP)])
    }

    type FakeGuard = Option<Guard<Content>>;

    impl Fake {
        fn set(&mut self, content: Content, owner: Owner) {
            self.clipboard = content;
            self.owner = owner;
            self.sequence += 1;
        }

        fn elapsed(&self) -> Duration {
            self.now - START
        }

        fn count(&self, step: Step) -> usize {
            self.steps.iter().filter(|s| **s == step).count()
        }

        fn change_at(&mut self, millis: u64, content: Content, owner: Owner) {
            self.changes.push((START + ms(millis), content, owner));
            self.sleep(Duration::ZERO);
        }

        /// Time goes on after the answer, as it does for the user.
        fn let_the_guard_end(&mut self, guard: &mut FakeGuard) {
            let answered = self.now;
            while guard.as_mut().is_some_and(|guard| tend(self, guard)) {
                self.sleep(POLL);
                assert!(self.now - answered <= ms(8_000), "the guard never ends");
            }
            *guard = None;
            self.sleep(ms(100));
        }

        /// A whole capture: the answer, and what the clipboard has in the end.
        fn run(&mut self) -> Result<Option<String>, SelectionError> {
            let mut guard = None;
            let answer = wait_for_keys(self).and_then(|()| capture(self, &mut guard));
            self.let_the_guard_end(&mut guard);
            answer
        }
    }

    fn selected() -> Result<Option<String>, SelectionError> {
        Ok(Some(SELECTED.to_owned()))
    }

    impl CaptureSystem for Fake {
        type Snapshot = Content;
        type Clipboard<'a> = Open<'a>;

        fn keys_are_down(&mut self) -> bool {
            self.elapsed() < self.keys_down_until
        }

        fn user_input(&mut self) -> Vec<String> {
            if self.user_acts.contains(&self.now) {
                match self.target() {
                    Target::Programs(programs) => programs,
                    _ => vec![],
                }
            } else {
                vec![]
            }
        }

        fn target(&mut self) -> Target {
            let focus = match self.moves {
                Some((when, focus)) if when <= self.now => focus,
                _ => self.focus,
            };
            match focus {
                On(programs) => Target::Programs(
                    programs
                        .iter()
                        .map(|owner| owner.unwrap().to_owned())
                        .collect(),
                ),
                Nowhere => Target::Nobody,
                Refusing => Target::Refuses,
            }
        }

        fn release_modifiers(&mut self) -> Result<(), OsError> {
            self.steps.push(ReleaseModifiers);
            self.release
        }

        fn send_copy(&mut self) -> Result<(), OsError> {
            self.steps.push(SendCopy);
            for (after, content, owner) in std::mem::take(&mut self.copies) {
                self.changes.push((self.now + ms(after), content, owner));
            }
            self.sleep(Duration::ZERO);
            self.send
        }

        fn sequence(&mut self) -> u32 {
            self.sequence
        }

        fn open(&mut self) -> Result<Open<'_>, Fault> {
            if self.locked.contains(&self.now) {
                return Err(Fault::Busy);
            }
            Ok(Open(self.into()))
        }

        fn now(&mut self) -> Duration {
            self.now
        }

        fn sleep(&mut self, time: Duration) {
            self.now += time;
            self.changes.sort_by_key(|change| change.0);
            while self.changes.first().is_some_and(|c| c.0 <= self.now) {
                let (_, content, owner) = self.changes.remove(0);
                self.set(content, owner);
            }
        }
    }

    struct Open<'a>(std::cell::RefCell<&'a mut Fake>);

    impl OpenClipboard for Open<'_> {
        type Snapshot = Content;

        fn sequence(&self) -> u32 {
            self.0.borrow().sequence
        }

        fn owner(&self) -> Option<String> {
            self.0.borrow().owner.map(str::to_owned)
        }

        fn is_private(&self) -> bool {
            matches!(self.0.borrow().clipboard, Content::Secret(_))
        }

        fn text(&self) -> Result<Option<String>, OsError> {
            let mut fake = self.0.borrow_mut();
            fake.steps.push(ReadText);
            if fake.text_error {
                return Err(ERROR);
            }
            Ok(match fake.clipboard {
                Content::Text(text) | Content::Secret(text) => Some(text.to_owned()),
                _ => None,
            })
        }

        fn snapshot(&self) -> Result<Content, OsError> {
            let mut fake = self.0.borrow_mut();
            fake.steps.push(Snapshot);
            if fake.snapshot_error {
                return Err(ERROR);
            }
            Ok(fake.clipboard)
        }

        fn replace(self, snapshot: &Content) -> Result<u32, OsError> {
            let mut fake = self.0.borrow_mut();
            fake.steps.push(Restore);
            if fake.failing_restores > 0 {
                fake.failing_restores -= 1;
                if fake.failures_empty_it {
                    fake.set(Content::Empty, NOBODY);
                }
                return Err(ERROR);
            }
            fake.set(*snapshot, NOBODY);
            Ok(fake.sequence)
        }
    }

    impl Drop for Open<'_> {
        fn drop(&mut self) {
            let mut fake = self.0.borrow_mut();
            if fake.change_after_snapshot && fake.steps.last() == Some(&Snapshot) {
                fake.change_after_snapshot = false;
                fake.set(Content::Text(NEW), OTHER);
            }
        }
    }

    #[test]
    fn a_selection_is_read_in_the_specified_order_and_the_clipboard_restored() {
        for old in [Content::Text(OLD), Content::Image, Content::Empty] {
            for owner in [APP, APP_CHILD, NOBODY] {
                let mut system = fake(&[(30, Content::Text(SELECTED), owner)]);
                system.clipboard = old;
                assert_eq!(capture(&mut system, &mut None), selected());
                assert_eq!(
                    system.steps,
                    [Snapshot, ReleaseModifiers, SendCopy, ReadText, Restore]
                );
                assert_eq!(system.clipboard, old);
            }
        }
    }

    #[test]
    fn nothing_selected_ends_at_the_limit_without_touching_the_clipboard() {
        let mut system = fake(&[]);
        assert_eq!(capture(&mut system, &mut None), Ok(None));
        assert_eq!(system.elapsed(), ms(600));

        let mut system = fake(&[]);
        assert_eq!(system.run(), Ok(None));
        assert_eq!(system.steps, [Snapshot, ReleaseModifiers, SendCopy]);
        assert_eq!(system.sequence, 40);
    }

    #[test]
    fn a_copy_counts_until_the_limit_and_not_after_it() {
        let mut system = copying_at(600);
        assert_eq!(system.run(), selected());
        assert_eq!(system.clipboard, Content::Text(OLD));

        for late in [610, 900, 5_500] {
            let mut system = copying_at(late);
            assert_eq!(system.run(), Ok(None));
            assert!(system.elapsed() > ms(late));
            assert_eq!(system.count(Restore), 1);
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn copies_that_the_application_repeats_are_undone() {
        let mut system = fake(&[
            (10, Content::Text(SELECTED), APP),
            (700, Content::Text(SELECTED), APP),
            (900, Content::Image, APP_CHILD),
            (1_100, Content::Text(SELECTED), NOBODY),
        ]);
        assert_eq!(system.run(), selected());
        assert_eq!(system.count(Restore), 4);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_new_capture_takes_over_the_original_content() {
        // The first copy comes: during the second capture, while the guard waits, and in the
        // moment between the two.
        for (pause, polls) in [(0, false), (400, true), (400, false)] {
            let mut system = copying_at(900);
            let mut guard = None;
            assert_eq!(capture(&mut system, &mut guard), Ok(None));
            for _ in 0..pause / 10 {
                system.sleep(POLL);
                if polls {
                    assert!(tend(&mut system, guard.as_mut().unwrap()));
                }
            }
            system.copies = vec![(400, Content::Text(SELECTED), APP)];
            assert_eq!(capture(&mut system, &mut guard), selected());
            system.let_the_guard_end(&mut guard);
            assert_eq!(system.count(Snapshot), 1);
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn a_late_copy_of_another_application_is_not_the_selection_of_this_one() {
        let mut system = copying_at(900);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), Ok(None));
        system.focus = On(&[SECOND_APP]);
        system.copies = vec![(500, Content::Text("second selection"), SECOND_APP)];
        assert_eq!(
            capture(&mut system, &mut guard),
            Ok(Some("second selection".to_owned()))
        );
        system.let_the_guard_end(&mut guard);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_new_capture_waits_for_a_late_copy_that_cannot_be_undone_yet() {
        let mut system = copying_at(900);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), Ok(None));
        system.sleep(ms(400));
        system.locked = at(0..2_000);
        assert_eq!(
            capture(&mut system, &mut guard),
            Err(SelectionError::ClipboardBusy)
        );
        assert_eq!(system.count(SendCopy), 1);
        system.let_the_guard_end(&mut guard);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_new_capture_sends_nothing_while_the_clipboard_is_locked() {
        let mut system = copying_at(10);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), selected());
        system.locked = system.now..system.now + ms(700);
        assert_eq!(
            capture(&mut system, &mut guard),
            Err(SelectionError::ClipboardBusy)
        );
        assert_eq!(system.count(SendCopy), 1);
        assert!(guard.is_some());
    }

    #[test]
    fn a_copy_by_hand_just_before_a_new_capture_is_kept_while_the_clipboard_is_busy() {
        let mut system = copying_at(10);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), selected());
        // The press is seen once, as it is on Windows.
        system.user_acts = system.now..system.now + ms(1);
        system.locked = system.now..system.now + ms(100);
        system.set(Content::Text("copied by hand"), APP);
        assert_eq!(capture(&mut system, &mut guard), Ok(None));
        system.let_the_guard_end(&mut guard);
        assert_eq!(system.clipboard, Content::Text("copied by hand"));
    }

    #[test]
    fn a_private_copy_is_never_returned_and_is_undone() {
        for owner in [APP, APP_CHILD, NOBODY] {
            // Not even if the application copies the same without the mark afterwards.
            let mut system = fake(&[
                (20, Content::Secret("password"), owner),
                (50, Content::Text("password"), owner),
            ]);
            assert_eq!(system.run(), Ok(None), "{owner:?}");
            assert_eq!(system.count(ReadText), 0);
            if owner.is_some() {
                assert_eq!(system.clipboard, Content::Text(OLD), "{owner:?}");
            }

            let mut system = fake(&[(20, Content::Secret("password"), owner)]);
            assert_eq!(system.run(), Ok(None), "{owner:?}");
            assert_eq!(system.clipboard, Content::Text(OLD), "{owner:?}");
        }
    }

    #[test]
    fn nothing_is_sent_if_the_focus_moves_while_the_clipboard_is_remembered() {
        for elsewhere in [On(&[SECOND_APP]), Nowhere, Refusing] {
            let mut system = copying_at(10);
            system.locked = at(0..300);
            system.moves = Some((START + ms(100), elsewhere));
            let mut guard = None;
            assert_eq!(capture(&mut system, &mut guard), Ok(None));
            assert_eq!(system.steps, [Snapshot]);
            assert!(guard.is_none());
        }
    }

    #[test]
    fn a_focus_that_is_moving_is_waited_for() {
        let mut system = copying_at(10);
        system.focus = Nowhere;
        system.moves = Some((START + ms(100), On(&[APP])));
        assert_eq!(system.run(), selected());

        let mut system = copying_at(10);
        system.focus = Nowhere;
        assert_eq!(system.run(), Ok(None));
        assert_eq!(system.elapsed(), ms(300 + 100));
        assert_eq!(system.steps, []);
    }

    #[test]
    fn a_copy_without_owner_that_cannot_be_read_is_undone() {
        let mut locked = fake(&[(10, Content::Text(SELECTED), NOBODY)]);
        locked.locked = at(10..700);
        let mut broken = fake(&[(10, Content::Text(SELECTED), NOBODY)]);
        broken.text_error = true;
        for (mut system, error) in [
            (locked, SelectionError::ClipboardBusy),
            (broken, SelectionError::ClipboardUnreadable(ERROR)),
        ] {
            assert_eq!(system.run(), Err(error));
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn a_copy_of_another_program_is_neither_the_selection_nor_replaced() {
        for (content, owner) in [
            (Content::Text(NEW), OTHER),
            (Content::Image, OTHER),
            (Content::Secret(NEW), OTHER),
        ] {
            for when in [300, 800] {
                let mut system = fake(&[]);
                system.change_at(when, content, owner);
                assert_eq!(system.run(), Ok(None));
                assert_eq!(system.count(ReadText), 0);
                assert_eq!(system.count(Restore), 0);
                assert_eq!(system.clipboard, content);
            }
        }

        // And it is what comes back if the application still copies.
        let mut system = copying_at(400);
        system.change_at(300, Content::Text(NEW), OTHER);
        assert_eq!(system.run(), selected());
        assert_eq!(system.clipboard, Content::Text(NEW));
    }

    #[test]
    fn a_late_copy_after_a_copy_of_another_program_does_not_cost_that_one() {
        let mut system = copying_at(900);
        system.change_at(700, Content::Text(NEW), OTHER);
        assert_eq!(system.run(), Ok(None));
        system.sleep(ms(1_000));
        assert_eq!(system.clipboard, Content::Text(NEW));

        // The user can still copy in the application afterwards.
        let mut system = copying_at(10);
        system.change_at(700, Content::Text(NEW), OTHER);
        system.user_acts = at(900..910);
        system.change_at(910, Content::Text("copied by hand"), APP);
        assert_eq!(system.run(), selected());
        assert_eq!(system.clipboard, Content::Text("copied by hand"));
    }

    #[test]
    fn a_copy_of_another_program_that_cannot_be_read_ends_the_guard() {
        let mut system = copying_at(10);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), selected());
        system.change_at(700, Content::Text(NEW), OTHER);
        system.sleep(ms(700));
        system.snapshot_error = true;
        assert!(!tend(&mut system, guard.as_mut().unwrap()));
        assert_eq!(system.clipboard, Content::Text(NEW));
    }

    #[test]
    fn an_application_that_cannot_get_our_keys_gets_none_and_leaves_no_guard() {
        let mut system = copying_at(10);
        system.focus = Refusing;
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), Ok(None));
        assert!(guard.is_none());
        assert_eq!(system.elapsed(), ms(0));
        assert_eq!(system.steps, []);
    }

    #[test]
    fn a_copy_of_ours_stays_even_if_it_is_the_selection() {
        for guarded in [false, true] {
            let mut system = copying_at(10);
            let mut guard = None;
            if guarded {
                assert_eq!(capture(&mut system, &mut guard), selected());
            }
            let ours = Content::Text(SELECTED);
            system.locked = system.now..system.now + ms(200);
            assert_eq!(copy(&mut system, &mut guard, ours), Ok(()));
            assert_eq!(guard.is_some(), guarded);
            system.let_the_guard_end(&mut guard);
            assert_eq!(system.clipboard, ours);
        }
    }

    #[test]
    fn a_late_copy_is_undone_in_favor_of_a_copy_of_ours() {
        let ours = Content::Text("translation");
        for owner in [APP, NOBODY] {
            let mut system = fake(&[
                (10, Content::Text(SELECTED), owner),
                (900, Content::Text(SELECTED), owner),
            ]);
            let mut guard = None;
            assert_eq!(capture(&mut system, &mut guard), selected());
            system.sleep(ms(300));
            assert_eq!(copy(&mut system, &mut guard, ours), Ok(()));
            system.let_the_guard_end(&mut guard);
            assert!(system.elapsed() > ms(900));
            assert_eq!(system.clipboard, ours);
        }
    }

    #[test]
    fn what_the_user_copies_after_a_copy_of_ours_is_kept() {
        for owner in [APP, OTHER, NOBODY] {
            let mut system = copying_at(10);
            let mut guard = None;
            assert_eq!(capture(&mut system, &mut guard), selected());
            let ours = Content::Text("translation");
            assert_eq!(copy(&mut system, &mut guard, ours), Ok(()));
            // In the application only the user's keys tell the copy from a late one.
            system.user_acts = at(700..720);
            system.change_at(710, Content::Text(NEW), owner);
            system.let_the_guard_end(&mut guard);
            assert_eq!(system.clipboard, Content::Text(NEW));
        }
    }

    #[test]
    fn a_failed_copy_of_ours_changes_nothing() {
        let ours = Content::Text("translation");
        let mut system = copying_at(900);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), Ok(None));
        let start = system.now;
        system.locked = start..start + ms(700);
        assert_eq!(
            copy(&mut system, &mut guard, ours),
            Err(CopyTextError::ClipboardBusy)
        );
        assert!(system.now - start <= ms(500));
        system.failing_restores = 1;
        system.sleep(ms(210));
        assert_eq!(
            copy(&mut system, &mut guard, ours),
            Err(CopyTextError::Os(ERROR))
        );
        // The guard still protects what the user had.
        system.let_the_guard_end(&mut guard);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_later_copy_without_owner_is_kept_unless_it_is_the_selection() {
        let mut system = copying_at(10);
        system.change_at(800, Content::Text(NEW), NOBODY);
        assert_eq!(system.run(), selected());
        assert_eq!(system.clipboard, Content::Text(NEW));
    }

    #[test]
    fn a_newer_copy_made_while_the_restore_waits_is_kept() {
        let mut system = copying_at(10);
        system.change_at(60, Content::Text("newer copy"), OTHER);
        system.failing_restores = 6;
        assert_eq!(system.run(), selected());
        assert_eq!(system.count(Restore), 5);
        assert_eq!(system.clipboard, Content::Text("newer copy"));
    }

    #[test]
    fn a_copy_that_the_user_makes_in_the_application_is_kept() {
        // Also while the capture still tries to restore.
        for failing_restores in [0, 100] {
            let mut system = copying_at(10);
            system.failing_restores = failing_restores;
            system.user_acts = at(700..760);
            system.change_at(710, Content::Text("copied by hand"), APP);
            assert_eq!(system.run(), selected());
            assert_eq!(system.clipboard, Content::Text("copied by hand"));
        }

        // What the user does elsewhere does not end the guard.
        let mut system = copying_at(900);
        let mut guard = None;
        assert_eq!(capture(&mut system, &mut guard), Ok(None));
        system.focus = On(&[SECOND_APP]);
        system.user_acts = at(700..760);
        system.let_the_guard_end(&mut guard);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_change_without_text_is_no_selection_and_is_undone() {
        for copied in [Content::Image, Content::Empty, Content::Text(" \r\n\t")] {
            let mut system = fake(&[(20, copied, APP)]);
            assert_eq!(capture(&mut system, &mut None), Ok(None));
            assert_eq!(system.elapsed(), ms(600));
            assert_eq!(system.steps.last(), Some(&Restore));
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn text_that_follows_an_emptied_clipboard_is_read() {
        let mut system = fake(&[
            (20, Content::Empty, APP),
            (90, Content::Text(SELECTED), APP),
        ]);
        assert_eq!(system.run(), selected());
        assert_eq!(system.count(ReadText), 2);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_clipboard_locked_for_a_moment_is_tried_again() {
        // At the snapshot, and at the read.
        for locked in [at(0..30), at(10..200)] {
            let mut system = copying_at(10);
            system.locked = locked;
            assert_eq!(system.run(), selected());
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn nothing_is_sent_if_the_clipboard_cannot_be_remembered() {
        let mut locked = copying_at(10);
        locked.locked = at(0..60_000);
        let mut broken = copying_at(10);
        broken.snapshot_error = true;
        for (mut system, error) in [
            (locked, SelectionError::ClipboardBusy),
            (broken, SelectionError::ClipboardUnreadable(ERROR)),
        ] {
            let mut guard = None;
            assert_eq!(capture(&mut system, &mut guard), Err(error));
            assert!(guard.is_none());
            assert!(system.elapsed() <= ms(500));
            assert_eq!(system.count(Snapshot), system.steps.len());
            assert_eq!(system.sequence, 40);
        }
    }

    #[test]
    fn a_change_during_the_snapshot_is_neither_lost_nor_taken_for_the_selection() {
        let mut system = fake(&[]);
        system.change_after_snapshot = true;
        assert_eq!(system.run(), Ok(None));
        assert_eq!(
            system.steps,
            [Snapshot, Snapshot, ReleaseModifiers, SendCopy]
        );
        assert_eq!(system.clipboard, Content::Text(NEW));
    }

    #[test]
    fn a_rejected_key_event_is_reported_and_the_clipboard_kept() {
        let mut system = copying_at(0);
        system.release = Err(ERROR);
        assert_eq!(system.run(), Err(SelectionError::CopyNotSent(ERROR)));
        assert_eq!(system.steps, [Snapshot, ReleaseModifiers]);
        assert_eq!(system.clipboard, Content::Text(OLD));

        // Even if part of the keys arrived and the application copies, now or later.
        for after in [0, 700] {
            let mut system = copying_at(after);
            system.send = Err(ERROR);
            assert_eq!(system.run(), Err(SelectionError::CopyNotSent(ERROR)));
            assert_eq!(system.count(Restore), 1);
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn a_failed_read_is_an_error_and_the_clipboard_is_restored() {
        let mut locked = copying_at(10);
        locked.locked = at(10..700);
        let mut broken = copying_at(10);
        broken.text_error = true;
        for (mut system, error) in [
            (locked, SelectionError::ClipboardBusy),
            (broken, SelectionError::ClipboardUnreadable(ERROR)),
        ] {
            assert_eq!(capture(&mut system, &mut None), Err(error));
            assert_eq!(system.steps.last(), Some(&Restore));
            assert!(system.elapsed() <= ms(1_100));
            assert_eq!(system.clipboard, Content::Text(OLD));
        }
    }

    #[test]
    fn a_clipboard_that_cannot_be_restored_is_reported_after_bounded_attempts() {
        let mut system = copying_at(10);
        system.failing_restores = usize::MAX;
        let mut guard = None;
        assert_eq!(
            capture(&mut system, &mut guard),
            Err(SelectionError::ClipboardNotRestored)
        );
        assert!(system.count(Restore) > 100);
        assert!(system.elapsed() <= ms(3_100));

        // The guard goes on trying.
        system.failing_restores = 50;
        system.let_the_guard_end(&mut guard);
        assert_eq!(system.clipboard, Content::Text(OLD));
    }

    #[test]
    fn a_failed_restore_that_works_later_is_not_an_error() {
        for failures_empty_it in [false, true] {
            // At the end of the capture, and while the guard waits.
            for copied_at in [10, 900] {
                let mut system = copying_at(copied_at);
                system.failing_restores = 2;
                system.failures_empty_it = failures_empty_it;
                assert!(system.run().is_ok());
                assert_eq!(system.count(Restore), 3);
                assert_eq!(system.clipboard, Content::Text(OLD));
            }
        }
    }

    #[test]
    fn nothing_is_sent_while_a_key_is_down() {
        let mut system = copying_at(10);
        system.keys_down_until = ms(1_000);
        assert_eq!(wait_for_keys(&mut system), Ok(()));
        assert_eq!(system.elapsed(), ms(1_000));
        assert_eq!(system.steps, []);

        let mut system = copying_at(10);
        system.keys_down_until = Duration::MAX;
        assert_eq!(wait_for_keys(&mut system), Err(SelectionError::HotkeyHeld));
        assert_eq!(system.elapsed(), ms(2_000));
        assert_eq!(system.steps, []);
        assert_eq!(
            SelectionError::HotkeyHeld.to_string(),
            "Ctrl+Q was held down for too long; release the keys and try again. If you are not \
             holding any, press and release Ctrl, Shift, Alt and Windows first"
        );
    }

    #[test]
    fn errors_never_show_the_text() {
        type Break = fn(&mut Fake);
        let breaks: [Break; 6] = [
            |s| s.keys_down_until = Duration::MAX,
            |s| s.locked = at(0..60_000),
            |s| s.send = Err(ERROR),
            |s| s.locked = at(10..700),
            |s| s.text_error = true,
            |s| s.failing_restores = usize::MAX,
        ];
        for break_it in breaks {
            let mut system = copying_at(10);
            break_it(&mut system);
            let error = system.run().expect_err("the capture must fail");
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains("señal") && !shown.contains(OLD), "{shown}");
        }
    }
}
