//! The window of the popup on Windows: how it is shown, and when it closes.

use univerxetranxlate_platform::{Desktop, Foreground, OsError, PhysicalRect};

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

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use univerxetranxlate_platform::CursorMonitor;

    use super::*;

    const RECT: PhysicalRect = PhysicalRect {
        x: 0,
        y: 0,
        width: 460,
        height: 260,
    };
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
            show_at(&steps, 1, RECT)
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
}
