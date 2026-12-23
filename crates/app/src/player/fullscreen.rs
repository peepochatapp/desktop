use gpui_kit::{App, FocusHandle, Window};

#[derive(Default)]
pub struct Fullscreen {
    active: bool,
    owned: bool,
    pending: Option<bool>,
    previous_focus: Option<FocusHandle>,
}

impl Fullscreen {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn controls_window(&self) -> bool {
        self.active || self.pending.is_some()
    }

    pub fn enter(&mut self, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
        if self.active {
            return;
        }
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
        if self.pending.is_none() && self.owned && window.is_fullscreen() {
            self.request(false, window);
        }
    }

    pub fn sync(&mut self, window: &mut Window, cx: &mut App) {
        let fullscreen = window.is_fullscreen();
        match self.pending {
            Some(target) if target == fullscreen => {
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

    fn request(&mut self, fullscreen: bool, window: &Window) {
        self.pending = Some(fullscreen);
        window.toggle_fullscreen();
    }

    fn deactivate(&mut self, window: &mut Window, cx: &mut App) {
        self.active = false;
        if let Some(focus) = self.previous_focus.take() {
            window.focus(&focus, cx);
        }
    }
}
