//! Debouncing and click/double-click/hold detection for a single push button.

/// Raw level must be stable this long before a change is accepted.
pub const DEBOUNCE_MS: u32 = 30;
/// A press held longer than this becomes a "hold" (continuous dimming).
pub const HOLD_MS: u32 = 450;
/// A second press within this time after a release makes a double click.
/// Single clicks are reported only after this window has passed.
pub const DOUBLE_CLICK_MS: u32 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    /// Pressed and released once, with no second press within `DOUBLE_CLICK_MS`.
    Click,
    /// Two short presses in quick succession.
    DoubleClick,
    /// The button has been held for `HOLD_MS`.
    HoldStart,
    /// Released after a `HoldStart`.
    HoldRelease,
}

#[derive(Debug, Default)]
pub struct Button {
    raw: bool,
    raw_changed_at: u32,
    pressed: bool,
    pressed_at: u32,
    holding: bool,
    /// Release time of a click that may still become a double click.
    pending_click_at: Option<u32>,
    /// The current press is the second press of a potential double click.
    second_press: bool,
}

impl Button {
    pub const fn new() -> Self {
        Self {
            raw: false,
            raw_changed_at: 0,
            pressed: false,
            pressed_at: 0,
            holding: false,
            pending_click_at: None,
            second_press: false,
        }
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    pub fn pressed_for(&self, now_ms: u32) -> u32 {
        if self.pressed { now_ms.wrapping_sub(self.pressed_at) } else { 0 }
    }

    /// Forget any click in progress (used when both buttons are pressed together).
    pub fn cancel_gesture(&mut self) {
        self.pending_click_at = None;
        self.second_press = false;
    }

    /// Feed the current raw level (`true` = pressed). Returns at most one event per call.
    pub fn update(&mut self, now_ms: u32, raw_pressed: bool) -> Option<ButtonEvent> {
        if raw_pressed != self.raw {
            self.raw = raw_pressed;
            self.raw_changed_at = now_ms;
        }

        let stable = now_ms.wrapping_sub(self.raw_changed_at) >= DEBOUNCE_MS;
        if stable && self.raw != self.pressed {
            self.pressed = self.raw;
            if self.pressed {
                self.pressed_at = now_ms;
                self.holding = false;
                self.second_press = self.pending_click_at.take().is_some();
                return None;
            }
            if core::mem::replace(&mut self.holding, false) {
                return Some(ButtonEvent::HoldRelease);
            }
            if core::mem::replace(&mut self.second_press, false) {
                return Some(ButtonEvent::DoubleClick);
            }
            self.pending_click_at = Some(now_ms);
            return None;
        }

        if self.pressed && !self.holding && now_ms.wrapping_sub(self.pressed_at) >= HOLD_MS {
            if core::mem::replace(&mut self.second_press, false) {
                // Click followed by a hold: report the click now, the hold on the next update.
                return Some(ButtonEvent::Click);
            }
            self.holding = true;
            return Some(ButtonEvent::HoldStart);
        }

        if let Some(released_at) = self.pending_click_at {
            if now_ms.wrapping_sub(released_at) >= DOUBLE_CLICK_MS {
                self.pending_click_at = None;
                return Some(ButtonEvent::Click);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(b: &mut Button, from: u32, to: u32, raw: bool) -> Vec<(u32, ButtonEvent)> {
        (from..to).step_by(10).filter_map(|t| b.update(t, raw).map(|e| (t, e))).collect()
    }

    #[test]
    fn click_is_reported_after_double_click_window() {
        let mut b = Button::new();
        assert_eq!(run(&mut b, 0, 100, true), vec![]);
        // Released (debounced) at 130, window ends at 430.
        assert_eq!(run(&mut b, 100, 600, false), vec![(430, ButtonEvent::Click)]);
    }

    #[test]
    fn double_click() {
        let mut b = Button::new();
        let mut ev = run(&mut b, 0, 100, true);
        ev.extend(run(&mut b, 100, 200, false));
        ev.extend(run(&mut b, 200, 300, true));
        ev.extend(run(&mut b, 300, 800, false));
        assert_eq!(ev, vec![(330, ButtonEvent::DoubleClick)]);
    }

    #[test]
    fn slow_second_press_gives_two_clicks() {
        let mut b = Button::new();
        let mut ev = run(&mut b, 0, 100, true);
        ev.extend(run(&mut b, 100, 500, false));
        ev.extend(run(&mut b, 500, 600, true));
        ev.extend(run(&mut b, 600, 1100, false));
        assert_eq!(ev, vec![(430, ButtonEvent::Click), (930, ButtonEvent::Click)]);
    }

    #[test]
    fn hold() {
        let mut b = Button::new();
        assert_eq!(run(&mut b, 0, 1000, true), vec![(480, ButtonEvent::HoldStart)]);
        assert_eq!(run(&mut b, 1000, 1500, false), vec![(1030, ButtonEvent::HoldRelease)]);
    }

    #[test]
    fn click_then_hold() {
        let mut b = Button::new();
        let mut ev = run(&mut b, 0, 100, true);
        ev.extend(run(&mut b, 100, 200, false));
        ev.extend(run(&mut b, 200, 1000, true));
        ev.extend(run(&mut b, 1000, 1100, false));
        assert_eq!(
            ev,
            vec![(680, ButtonEvent::Click), (690, ButtonEvent::HoldStart), (1030, ButtonEvent::HoldRelease)]
        );
    }

    #[test]
    fn bounce_is_ignored() {
        let mut b = Button::new();
        let mut events = vec![];
        for (t, raw) in [(0, true), (5, false), (10, true), (15, false), (20, false), (60, false), (500, false)] {
            events.extend(b.update(t, raw));
        }
        assert!(events.is_empty());
    }
}
