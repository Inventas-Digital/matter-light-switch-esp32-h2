//! Switch application state machine.
//!
//! Hardware independent: inputs are raw button levels and Matter reports, outputs are
//! calls on [`Hal`] plus a [`View`] describing what the display should show.

use crate::buttons::{Button, ButtonEvent};

/// Brightness change per short press (LevelControl range is 1..=254, so ~10 %).
pub const STEP_SIZE: u8 = 25;
/// Transition time for a step, in tenths of a second.
pub const STEP_TRANSITION_DS: u16 = 2;
/// Level units per second while a button is held (full range in ~2.5 s).
pub const MOVE_RATE: u8 = 100;
/// Both buttons held this long triggers a factory reset.
pub const FACTORY_RESET_MS: u32 = 5000;
/// Show the reset countdown after both buttons have been held this long.
pub const RESET_COUNTDOWN_AFTER_MS: u32 = 1000;

pub const MIN_LEVEL: u8 = 1;
pub const MAX_LEVEL: u8 = 254;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Connection state towards the bound light(s), reported by the Matter layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LinkStatus {
    NotCommissioned = 0,
    NoBindings = 1,
    Connecting = 2,
    Online = 3,
    Offline = 4,
}

impl LinkStatus {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::NotCommissioned,
            1 => Self::NoBindings,
            2 => Self::Connecting,
            3 => Self::Online,
            _ => Self::Offline,
        }
    }
}

/// Side effects requested by the application.
pub trait Hal {
    /// LevelControl StepWithOnOff to all bound lights.
    fn send_step(&mut self, dir: Direction, step_size: u8, transition_ds: u16);
    /// LevelControl MoveWithOnOff to all bound lights.
    fn send_move(&mut self, dir: Direction, rate: u8);
    /// LevelControl StopWithOnOff to all bound lights.
    fn send_stop(&mut self);
    fn factory_reset(&mut self);
}

/// Everything the display needs. Compared between frames to decide whether to redraw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub status: LinkStatus,
    /// `None` when the level is unknown (no report yet).
    pub level: Option<u8>,
    /// `false` when the light reports OnOff = off.
    pub on: bool,
    /// Seconds left until factory reset while both buttons are held.
    pub reset_countdown: Option<u8>,
    pub inverted: bool,
}

#[derive(Debug, Clone, Copy)]
struct Move {
    dir: Direction,
    anchor_ms: u32,
    anchor_level: u8,
}

pub struct App {
    up: Button,
    down: Button,
    status: LinkStatus,
    level: Option<u8>,
    on: Option<bool>,
    moving: Option<Move>,
    /// Both buttons were down together; single-button actions are suppressed until both are released.
    combo: bool,
    reset_sent: bool,
    identify: bool,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub const fn new() -> Self {
        Self {
            up: Button::new(),
            down: Button::new(),
            status: LinkStatus::NotCommissioned,
            level: None,
            on: None,
            moving: None,
            combo: false,
            reset_sent: false,
            identify: false,
        }
    }

    pub fn tick(&mut self, now_ms: u32, up_raw: bool, down_raw: bool, hal: &mut impl Hal) {
        let up_ev = self.up.update(now_ms, up_raw);
        let down_ev = self.down.update(now_ms, down_raw);

        if self.up.is_pressed() && self.down.is_pressed() {
            if !self.combo {
                self.combo = true;
                if self.moving.take().is_some() {
                    hal.send_stop();
                }
            }
            let held = self.up.pressed_for(now_ms).min(self.down.pressed_for(now_ms));
            if held >= FACTORY_RESET_MS && !self.reset_sent {
                self.reset_sent = true;
                hal.factory_reset();
            }
            return;
        }

        if self.combo {
            if !self.up.is_pressed() && !self.down.is_pressed() {
                self.combo = false;
            }
            return;
        }

        if let Some(ev) = up_ev {
            self.handle(now_ms, Direction::Up, ev, hal);
        }
        if let Some(ev) = down_ev {
            self.handle(now_ms, Direction::Down, ev, hal);
        }
    }

    fn handle(&mut self, now_ms: u32, dir: Direction, ev: ButtonEvent, hal: &mut impl Hal) {
        match ev {
            ButtonEvent::Pressed => {}
            ButtonEvent::ShortRelease => {
                hal.send_step(dir, STEP_SIZE, STEP_TRANSITION_DS);
                // Optimistic update; corrected by the next report from the light.
                if let Some(level) = self.level {
                    let (level, on) = predict(level, self.on.unwrap_or(true), dir, STEP_SIZE as u32);
                    self.level = Some(level);
                    self.on = Some(on);
                }
            }
            ButtonEvent::HoldStart => {
                hal.send_move(dir, MOVE_RATE);
                self.moving = self.level.map(|level| Move {
                    dir,
                    anchor_ms: now_ms,
                    anchor_level: if self.on == Some(false) && dir == Direction::Up { MIN_LEVEL } else { level },
                });
            }
            ButtonEvent::HoldRelease => {
                hal.send_stop();
                if let Some(m) = self.moving.take() {
                    let (level, on) = self.estimate(m, now_ms);
                    self.level = Some(level);
                    self.on = Some(on);
                }
            }
        }
    }

    fn estimate(&self, m: Move, now_ms: u32) -> (u8, bool) {
        let delta = now_ms.wrapping_sub(m.anchor_ms) * MOVE_RATE as u32 / 1000;
        let on = self.on.unwrap_or(true) || m.dir == Direction::Up;
        predict(m.anchor_level, on, m.dir, delta)
    }

    /// CurrentLevel report (`None` = attribute is null).
    pub fn on_level(&mut self, now_ms: u32, level: Option<u8>) {
        self.level = level;
        // Re-anchor the local extrapolation so a long hold tracks the real light.
        if let (Some(m), Some(level)) = (self.moving.as_mut(), level) {
            m.anchor_ms = now_ms;
            m.anchor_level = level;
        }
    }

    pub fn on_onoff(&mut self, on: bool) {
        self.on = Some(on);
    }

    pub fn on_status(&mut self, status: LinkStatus) {
        self.status = status;
        if matches!(status, LinkStatus::NotCommissioned | LinkStatus::NoBindings) {
            self.level = None;
            self.on = None;
        }
    }

    pub fn set_identify(&mut self, active: bool) {
        self.identify = active;
    }

    pub fn view(&self, now_ms: u32) -> View {
        let (level, on) = match self.moving {
            Some(m) => {
                let (level, on) = self.estimate(m, now_ms);
                (Some(level), on)
            }
            None => (self.level, self.on.unwrap_or(true)),
        };

        let reset_countdown = if self.combo && self.up.is_pressed() && self.down.is_pressed() {
            let held = self.up.pressed_for(now_ms).min(self.down.pressed_for(now_ms));
            (held >= RESET_COUNTDOWN_AFTER_MS)
                .then(|| (FACTORY_RESET_MS.saturating_sub(held)).div_ceil(1000) as u8)
        } else {
            None
        };

        View {
            status: self.status,
            level,
            on,
            reset_countdown,
            inverted: self.identify && (now_ms / 500) % 2 == 0,
        }
    }
}

/// Level and on/off state after moving `delta` level units with the *WithOnOff semantics:
/// moving up turns the light on, reaching the minimum while moving down turns it off.
fn predict(level: u8, on: bool, dir: Direction, delta: u32) -> (u8, bool) {
    match dir {
        Direction::Up => ((level as u32 + delta).min(MAX_LEVEL as u32) as u8, true),
        Direction::Down => {
            let new = (level as u32).saturating_sub(delta).max(MIN_LEVEL as u32) as u8;
            (new, on && new > MIN_LEVEL)
        }
    }
}

/// Brightness in percent (0..=100) as shown to the user.
pub fn level_percent(level: u8) -> u8 {
    ((level.clamp(MIN_LEVEL, MAX_LEVEL) as u32 * 100 + MAX_LEVEL as u32 / 2) / MAX_LEVEL as u32) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Call {
        Step(Direction, u8, u16),
        Move(Direction, u8),
        Stop,
        Reset,
    }

    #[derive(Default)]
    struct MockHal(Vec<Call>);

    impl Hal for MockHal {
        fn send_step(&mut self, dir: Direction, step_size: u8, transition_ds: u16) {
            self.0.push(Call::Step(dir, step_size, transition_ds));
        }
        fn send_move(&mut self, dir: Direction, rate: u8) {
            self.0.push(Call::Move(dir, rate));
        }
        fn send_stop(&mut self) {
            self.0.push(Call::Stop);
        }
        fn factory_reset(&mut self) {
            self.0.push(Call::Reset);
        }
    }

    /// Run the app in 10 ms ticks over `[from, to)` with fixed button levels.
    fn run(app: &mut App, hal: &mut MockHal, from: u32, to: u32, up: bool, down: bool) {
        for t in (from..to).step_by(10) {
            app.tick(t, up, down, hal);
        }
    }

    #[test]
    fn short_press_steps_up_and_predicts_level() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        app.on_status(LinkStatus::Online);
        app.on_level(0, Some(100));
        app.on_onoff(true);
        run(&mut app, &mut hal, 0, 100, true, false);
        run(&mut app, &mut hal, 100, 200, false, false);
        assert_eq!(hal.0, vec![Call::Step(Direction::Up, STEP_SIZE, STEP_TRANSITION_DS)]);
        assert_eq!(app.view(200).level, Some(125));
    }

    #[test]
    fn step_down_to_minimum_turns_off() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        app.on_level(0, Some(10));
        app.on_onoff(true);
        run(&mut app, &mut hal, 0, 100, false, true);
        run(&mut app, &mut hal, 100, 200, false, false);
        let v = app.view(200);
        assert_eq!((v.level, v.on), (Some(MIN_LEVEL), false));
    }

    #[test]
    fn hold_moves_then_stops() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        app.on_level(0, Some(50));
        app.on_onoff(true);
        run(&mut app, &mut hal, 0, 1480, true, false);
        // Hold started at 480 ms; one second later the estimate is 100 units higher.
        assert_eq!(app.view(1480).level, Some(150));
        run(&mut app, &mut hal, 1480, 1600, false, false);
        assert_eq!(hal.0, vec![Call::Move(Direction::Up, MOVE_RATE), Call::Stop]);
    }

    #[test]
    fn report_during_hold_reanchors_estimate() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        app.on_level(0, Some(50));
        run(&mut app, &mut hal, 0, 1000, true, false);
        app.on_level(1000, Some(80));
        assert_eq!(app.view(1500).level, Some(130));
    }

    #[test]
    fn both_buttons_trigger_factory_reset_only() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        run(&mut app, &mut hal, 0, 3000, true, true);
        assert_eq!(app.view(3000).reset_countdown, Some(3));
        run(&mut app, &mut hal, 3000, 6000, true, true);
        run(&mut app, &mut hal, 6000, 6200, false, false);
        assert_eq!(hal.0, vec![Call::Reset]);
    }

    #[test]
    fn combo_released_early_sends_nothing() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        run(&mut app, &mut hal, 0, 200, true, false);
        run(&mut app, &mut hal, 200, 400, true, true);
        run(&mut app, &mut hal, 400, 500, false, true);
        run(&mut app, &mut hal, 500, 700, false, false);
        assert!(hal.0.is_empty());
    }

    #[test]
    fn percent() {
        assert_eq!(level_percent(1), 0);
        assert_eq!(level_percent(127), 50);
        assert_eq!(level_percent(254), 100);
    }
}
