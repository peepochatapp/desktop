use std::time::{Duration, Instant};

use gpui_kit::{App, FocusHandle, Window};

const TRANSITION_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Fullscreen {
    active: bool,
    owned: bool,
    pending: Option<(bool, Instant)>,
    previous_focus: Option<FocusHandle>,
}

impl Fullscreen {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn controls_window(&self) -> bool {
        self.active || self.pending.is_some_and(|pending| !expired(pending))
    }

    pub fn enter(&mut self, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
        if self.active {
            return;
        }
        self.forget_ignored_request();
        self.active = true;
        self.previous_focus = window.focused(cx);
        window.focus(focus, cx);
        if self.pending.is_none() {
            self.owned = !window.is_fullscreen();
            if self.owned {
                self.request(true, window);
            }
        }
    }

    pub fn leave(&mut self, window: &mut Window, cx: &mut App) {
        if !self.active {
            return;
        }
        self.deactivate(window, cx);
        self.forget_ignored_request();
        if self.pending.is_none() && self.owned && window.is_fullscreen() {
            self.request(false, window);
        }
    }

    pub fn sync(&mut self, window: &mut Window, cx: &mut App) {
        self.forget_ignored_request();
        let fullscreen = window.is_fullscreen();
        match self.pending {
            Some((target, _)) if target == fullscreen => {
                self.pending = None;
                if self.active != fullscreen {
                    self.request(self.active, window);
                }
            }
            Some(_) => {}
            None if self.active && !fullscreen => self.deactivate(window, cx),
            None => {}
        }
    }

    fn forget_ignored_request(&mut self) {
        if !self.active {
            self.pending = self.pending.filter(|pending| !expired(*pending));
        }
    }

    fn request(&mut self, fullscreen: bool, window: &Window) {
        self.pending = Some((fullscreen, Instant::now()));
        window.toggle_fullscreen();
    }

    fn deactivate(&mut self, window: &mut Window, cx: &mut App) {
        self.active = false;
        if let Some(focus) = self.previous_focus.take() {
            window.focus(&focus, cx);
        }
    }
}

fn expired((_, requested_at): (bool, Instant)) -> bool {
    requested_at.elapsed() >= TRANSITION_TIMEOUT
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::windows::tests::workspace;

    #[gpui_kit::test]
    fn ignored_requests_do_not_undo_a_later_fullscreen(cx: &mut TestAppContext) {
        let (_dir, main, _, _) = workspace(cx);
        main.update(cx, |_, window, cx| {
            let mut fullscreen = Fullscreen {
                active: true,
                owned: true,
                pending: Instant::now()
                    .checked_sub(TRANSITION_TIMEOUT)
                    .map(|requested_at| (true, requested_at)),
                previous_focus: None,
            };
            assert!(fullscreen.pending.is_some());
            fullscreen.sync(window, cx);
            assert!(fullscreen.is_active());
            fullscreen.leave(window, cx);
            assert!(!fullscreen.controls_window());
            window.toggle_fullscreen();
            fullscreen.sync(window, cx);
            assert!(window.is_fullscreen());
        })
        .unwrap();
    }
}
