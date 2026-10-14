//! Debouncing and press/hold detection for a single push button.

/// Raw level must be stable this long before a change is accepted.
pub const DEBOUNCE_MS: u32 = 30;
/// A press held longer than this becomes a "hold" (continuous dimming).
pub const HOLD_MS: u32 = 450;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    /// Debounced press detected.
    Pressed,
    /// The button has been held for `HOLD_MS`.
    HoldStart,
    /// Released before `HOLD_MS` elapsed.
    ShortRelease,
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
}

impl Button {
    pub const fn new() -> Self {
        Self { raw: false, raw_changed_at: 0, pressed: false, pressed_at: 0, holding: false }
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    pub fn pressed_for(&self, now_ms: u32) -> u32 {
        if self.pressed { now_ms.wrapping_sub(self.pressed_at) } else { 0 }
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
                return Some(ButtonEvent::Pressed);
            }
            let was_holding = core::mem::replace(&mut self.holding, false);
            return Some(if was_holding { ButtonEvent::HoldRelease } else { ButtonEvent::ShortRelease });
        }

        if self.pressed && !self.holding && now_ms.wrapping_sub(self.pressed_at) >= HOLD_MS {
            self.holding = true;
            return Some(ButtonEvent::HoldStart);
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
    fn short_press() {
        let mut b = Button::new();
        assert_eq!(run(&mut b, 0, 200, true), vec![(30, ButtonEvent::Pressed)]);
        assert_eq!(run(&mut b, 200, 300, false), vec![(230, ButtonEvent::ShortRelease)]);
    }

    #[test]
    fn hold() {
        let mut b = Button::new();
        let ev = run(&mut b, 0, 1000, true);
        assert_eq!(ev, vec![(30, ButtonEvent::Pressed), (480, ButtonEvent::HoldStart)]);
        assert_eq!(run(&mut b, 1000, 1100, false), vec![(1030, ButtonEvent::HoldRelease)]);
    }

    #[test]
    fn bounce_is_ignored() {
        let mut b = Button::new();
        let mut events = vec![];
        for (t, raw) in [(0, true), (5, false), (10, true), (15, false), (20, false), (60, false)] {
            events.extend(b.update(t, raw));
        }
        assert!(events.is_empty());
    }
}
