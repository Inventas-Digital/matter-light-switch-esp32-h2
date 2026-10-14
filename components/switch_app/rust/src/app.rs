//! Switch application state machine.
//!
//! Hardware independent: inputs are raw button levels and Matter reports, outputs are
//! calls on [`Hal`] plus a [`View`] describing what the display should show.
//!
//! Two modes, toggled by double-clicking either button:
//! * [`Mode::Brightness`]: LevelControl (up = brighter)
//! * [`Mode::White`]: ColorControl color temperature (up = cooler / higher Kelvin)

use crate::buttons::{Button, ButtonEvent};

/// Brightness change per click (LevelControl range is 1..=254, so ~10 %).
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

/// Color temperature range assumed until the light reports its physical limits
/// (6500 K .. 2200 K).
pub const DEFAULT_CT_MIN_MIREDS: u16 = 153;
pub const DEFAULT_CT_MAX_MIREDS: u16 = 454;
/// Number of clicks to traverse the light's color temperature range.
pub const CT_STEPS_PER_RANGE: u16 = 10;
/// Time to traverse the color temperature range while holding, in ms.
pub const CT_MOVE_FULL_RANGE_MS: u32 = 2500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Brightness,
    White,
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
    /// ColorControl StepColorTemperature. `Up` = cooler (higher Kelvin, fewer mireds).
    fn send_ct_step(&mut self, dir: Direction, step_mireds: u8, transition_ds: u16);
    /// ColorControl MoveColorTemperature. `Up` = cooler.
    fn send_ct_move(&mut self, dir: Direction, rate_mireds_per_s: u8);
    /// ColorControl StopMoveStep.
    fn send_ct_stop(&mut self);
    fn factory_reset(&mut self);
}

/// Everything the display needs. Compared between frames to decide whether to redraw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub status: LinkStatus,
    pub mode: Mode,
    /// `None` when the level is unknown (no report yet).
    pub level: Option<u8>,
    /// `false` when the light reports OnOff = off.
    pub on: bool,
    /// Color temperature in Kelvin, rounded to 50 K. `None` when unknown/unsupported.
    pub kelvin: Option<u16>,
    /// Position in the light's color temperature range: 0 = warmest, 100 = coolest.
    pub coolness: Option<u8>,
    /// Seconds left until factory reset while both buttons are held.
    pub reset_countdown: Option<u8>,
    pub inverted: bool,
}

#[derive(Debug, Clone, Copy)]
struct Move {
    mode: Mode,
    dir: Direction,
    anchor_ms: u32,
    /// Level (brightness mode) or mireds (white mode) at `anchor_ms`.
    anchor: u16,
}

pub struct App {
    up: Button,
    down: Button,
    mode: Mode,
    status: LinkStatus,
    level: Option<u8>,
    on: Option<bool>,
    mireds: Option<u16>,
    ct_min: u16,
    ct_max: u16,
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
            mode: Mode::Brightness,
            status: LinkStatus::NotCommissioned,
            level: None,
            on: None,
            mireds: None,
            ct_min: DEFAULT_CT_MIN_MIREDS,
            ct_max: DEFAULT_CT_MAX_MIREDS,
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
                self.stop_moving(now_ms, hal);
            }
            let held = self.up.pressed_for(now_ms).min(self.down.pressed_for(now_ms));
            if held >= FACTORY_RESET_MS && !self.reset_sent {
                self.reset_sent = true;
                hal.factory_reset();
            }
        }

        if self.combo {
            // Releasing one button first must not leave a click behind.
            self.up.cancel_gesture();
            self.down.cancel_gesture();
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
        match (ev, self.mode) {
            (ButtonEvent::DoubleClick, _) => {
                self.stop_moving(now_ms, hal);
                self.mode = match self.mode {
                    Mode::Brightness => Mode::White,
                    Mode::White => Mode::Brightness,
                };
            }
            (ButtonEvent::Click, Mode::Brightness) => {
                hal.send_step(dir, STEP_SIZE, STEP_TRANSITION_DS);
                // Optimistic update; corrected by the next report from the light.
                if let Some(level) = self.level {
                    let (level, on) = predict_level(level, self.on.unwrap_or(true), dir, STEP_SIZE as u32);
                    self.level = Some(level);
                    self.on = Some(on);
                }
            }
            (ButtonEvent::Click, Mode::White) => {
                let step = self.ct_step();
                hal.send_ct_step(dir, step, STEP_TRANSITION_DS);
                if let Some(mireds) = self.mireds {
                    self.mireds = Some(self.predict_mireds(mireds, dir, step as u32));
                }
            }
            (ButtonEvent::HoldStart, Mode::Brightness) => {
                hal.send_move(dir, MOVE_RATE);
                self.moving = self.level.map(|level| Move {
                    mode: Mode::Brightness,
                    dir,
                    anchor_ms: now_ms,
                    anchor: if self.on == Some(false) && dir == Direction::Up { MIN_LEVEL } else { level } as u16,
                });
            }
            (ButtonEvent::HoldStart, Mode::White) => {
                hal.send_ct_move(dir, self.ct_rate());
                self.moving = self.mireds.map(|mireds| Move { mode: Mode::White, dir, anchor_ms: now_ms, anchor: mireds });
            }
            (ButtonEvent::HoldRelease, _) => self.stop_moving(now_ms, hal),
        }
    }

    /// Stops a hold-to-move in progress and keeps the estimated value until the light reports.
    fn stop_moving(&mut self, now_ms: u32, hal: &mut impl Hal) {
        let Some(m) = self.moving.take() else { return };
        match m.mode {
            Mode::Brightness => {
                hal.send_stop();
                let (level, on) = self.estimate_level(m, now_ms);
                self.level = Some(level);
                self.on = Some(on);
            }
            Mode::White => {
                hal.send_ct_stop();
                self.mireds = Some(self.estimate_mireds(m, now_ms));
            }
        }
    }

    fn ct_span(&self) -> u16 {
        self.ct_max.saturating_sub(self.ct_min).max(1)
    }

    fn ct_step(&self) -> u8 {
        (self.ct_span() / CT_STEPS_PER_RANGE).clamp(1, u8::MAX as u16) as u8
    }

    fn ct_rate(&self) -> u8 {
        (self.ct_span() as u32 * 1000 / CT_MOVE_FULL_RANGE_MS).clamp(1, u8::MAX as u32) as u8
    }

    /// Up = cooler = fewer mireds.
    fn predict_mireds(&self, mireds: u16, dir: Direction, delta: u32) -> u16 {
        let m = mireds as i32;
        let d = delta.min(u16::MAX as u32) as i32;
        let new = match dir {
            Direction::Up => m - d,
            Direction::Down => m + d,
        };
        new.clamp(self.ct_min as i32, self.ct_max as i32) as u16
    }

    fn estimate_level(&self, m: Move, now_ms: u32) -> (u8, bool) {
        let delta = now_ms.wrapping_sub(m.anchor_ms) * MOVE_RATE as u32 / 1000;
        let on = self.on.unwrap_or(true) || m.dir == Direction::Up;
        predict_level(m.anchor.min(MAX_LEVEL as u16) as u8, on, m.dir, delta)
    }

    fn estimate_mireds(&self, m: Move, now_ms: u32) -> u16 {
        let delta = now_ms.wrapping_sub(m.anchor_ms) * self.ct_rate() as u32 / 1000;
        self.predict_mireds(m.anchor, m.dir, delta)
    }

    /// CurrentLevel report (`None` = attribute is null).
    pub fn on_level(&mut self, now_ms: u32, level: Option<u8>) {
        self.level = level;
        // Re-anchor the local extrapolation so a long hold tracks the real light.
        if let (Some(m), Some(level)) = (self.moving.as_mut(), level) {
            if m.mode == Mode::Brightness {
                m.anchor_ms = now_ms;
                m.anchor = level as u16;
            }
        }
    }

    pub fn on_onoff(&mut self, on: bool) {
        self.on = Some(on);
    }

    /// ColorTemperatureMireds report (`None` = not supported by the light).
    pub fn on_color_temp(&mut self, now_ms: u32, mireds: Option<u16>) {
        self.mireds = mireds;
        if let (Some(m), Some(mireds)) = (self.moving.as_mut(), mireds) {
            if m.mode == Mode::White {
                m.anchor_ms = now_ms;
                m.anchor = mireds;
            }
        }
    }

    /// ColorTempPhysicalMin/MaxMireds report. Zero means "not reported yet" and keeps the default.
    pub fn on_color_temp_range(&mut self, min_mireds: u16, max_mireds: u16) {
        if min_mireds > 0 {
            self.ct_min = min_mireds;
        }
        if max_mireds > 0 {
            self.ct_max = max_mireds;
        }
    }

    pub fn on_status(&mut self, status: LinkStatus) {
        self.status = status;
        if matches!(status, LinkStatus::NotCommissioned | LinkStatus::NoBindings) {
            self.level = None;
            self.on = None;
            self.mireds = None;
        }
    }

    pub fn set_identify(&mut self, active: bool) {
        self.identify = active;
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn view(&self, now_ms: u32) -> View {
        let mut level = self.level;
        let mut on = self.on.unwrap_or(true);
        let mut mireds = self.mireds;
        match self.moving {
            Some(m) if m.mode == Mode::Brightness => {
                let (l, o) = self.estimate_level(m, now_ms);
                level = Some(l);
                on = o;
            }
            Some(m) => mireds = Some(self.estimate_mireds(m, now_ms)),
            None => {}
        }

        let reset_countdown = if self.combo && self.up.is_pressed() && self.down.is_pressed() {
            let held = self.up.pressed_for(now_ms).min(self.down.pressed_for(now_ms));
            (held >= RESET_COUNTDOWN_AFTER_MS)
                .then(|| (FACTORY_RESET_MS.saturating_sub(held)).div_ceil(1000) as u8)
        } else {
            None
        };

        View {
            status: self.status,
            mode: self.mode,
            level,
            on,
            kelvin: mireds.filter(|&m| m > 0).map(mireds_to_kelvin),
            coolness: mireds.map(|m| {
                let clamped = m.clamp(self.ct_min, self.ct_max);
                ((self.ct_max - clamped) as u32 * 100 / self.ct_span() as u32) as u8
            }),
            reset_countdown,
            inverted: self.identify && (now_ms / 500) % 2 == 0,
        }
    }
}

/// Level and on/off state after moving `delta` level units with the *WithOnOff semantics:
/// moving up turns the light on, reaching the minimum while moving down turns it off.
fn predict_level(level: u8, on: bool, dir: Direction, delta: u32) -> (u8, bool) {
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

/// Mireds to Kelvin, rounded to the nearest 50 K.
pub fn mireds_to_kelvin(mireds: u16) -> u16 {
    let k = 1_000_000 / mireds.max(1) as u32;
    (((k + 25) / 50) * 50).min(u16::MAX as u32) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons::DOUBLE_CLICK_MS;

    #[derive(Debug, PartialEq)]
    enum Call {
        Step(Direction, u8, u16),
        Move(Direction, u8),
        Stop,
        CtStep(Direction, u8, u16),
        CtMove(Direction, u8),
        CtStop,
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
        fn send_ct_step(&mut self, dir: Direction, step_mireds: u8, transition_ds: u16) {
            self.0.push(Call::CtStep(dir, step_mireds, transition_ds));
        }
        fn send_ct_move(&mut self, dir: Direction, rate_mireds_per_s: u8) {
            self.0.push(Call::CtMove(dir, rate_mireds_per_s));
        }
        fn send_ct_stop(&mut self) {
            self.0.push(Call::CtStop);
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

    /// A short press of one button starting at `t`; returns the time after the click is reported.
    fn click(app: &mut App, hal: &mut MockHal, t: u32, up: bool) -> u32 {
        run(app, hal, t, t + 100, up, !up);
        let end = t + 200 + DOUBLE_CLICK_MS;
        run(app, hal, t + 100, end, false, false);
        end
    }

    fn double_click(app: &mut App, hal: &mut MockHal, t: u32) -> u32 {
        run(app, hal, t, t + 100, true, false);
        run(app, hal, t + 100, t + 200, false, false);
        run(app, hal, t + 200, t + 300, true, false);
        let end = t + 400 + DOUBLE_CLICK_MS;
        run(app, hal, t + 300, end, false, false);
        end
    }

    fn online_app() -> App {
        let mut app = App::new();
        app.on_status(LinkStatus::Online);
        app.on_level(0, Some(100));
        app.on_onoff(true);
        app.on_color_temp_range(250, 454);
        app.on_color_temp(0, Some(370));
        app
    }

    #[test]
    fn click_steps_up_and_predicts_level() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        let t = click(&mut app, &mut hal, 0, true);
        assert_eq!(hal.0, vec![Call::Step(Direction::Up, STEP_SIZE, STEP_TRANSITION_DS)]);
        assert_eq!(app.view(t).level, Some(125));
    }

    #[test]
    fn step_down_to_minimum_turns_off() {
        let (mut app, mut hal) = (App::new(), MockHal::default());
        app.on_level(0, Some(10));
        app.on_onoff(true);
        let t = click(&mut app, &mut hal, 0, false);
        let v = app.view(t);
        assert_eq!((v.level, v.on), (Some(MIN_LEVEL), false));
    }

    #[test]
    fn hold_moves_then_stops() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        app.on_level(0, Some(50));
        run(&mut app, &mut hal, 0, 1480, true, false);
        // Hold started at 480 ms; one second later the estimate is 100 units higher.
        assert_eq!(app.view(1480).level, Some(150));
        run(&mut app, &mut hal, 1480, 1600, false, false);
        assert_eq!(hal.0, vec![Call::Move(Direction::Up, MOVE_RATE), Call::Stop]);
    }

    #[test]
    fn report_during_hold_reanchors_estimate() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        app.on_level(0, Some(50));
        run(&mut app, &mut hal, 0, 1000, true, false);
        app.on_level(1000, Some(80));
        assert_eq!(app.view(1500).level, Some(130));
    }

    #[test]
    fn double_click_toggles_mode_without_commands() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        let t = double_click(&mut app, &mut hal, 0);
        assert_eq!(app.mode(), Mode::White);
        assert_eq!(app.view(t).mode, Mode::White);
        double_click(&mut app, &mut hal, t);
        assert_eq!(app.mode(), Mode::Brightness);
        assert!(hal.0.is_empty());
    }

    #[test]
    fn white_mode_click_steps_color_temperature() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        let t = double_click(&mut app, &mut hal, 0);
        let t = click(&mut app, &mut hal, t, true);
        // Range 250..454 mireds -> step 20; up = cooler = fewer mireds.
        assert_eq!(hal.0, vec![Call::CtStep(Direction::Up, 20, STEP_TRANSITION_DS)]);
        let v = app.view(t);
        assert_eq!(v.kelvin, Some(2850)); // 1e6 / 350
        assert_eq!(v.coolness, Some(50));
    }

    #[test]
    fn white_mode_hold_moves_and_stops_color_temperature() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        let t = double_click(&mut app, &mut hal, 0);
        run(&mut app, &mut hal, t, t + 1480, false, true);
        // Warmer: 370 + 81 mireds/s * 1 s, clamped to max 454.
        assert_eq!(app.view(t + 1480).kelvin, Some(mireds_to_kelvin(451)));
        run(&mut app, &mut hal, t + 1480, t + 1600, false, false);
        assert_eq!(hal.0, vec![Call::CtMove(Direction::Down, 81), Call::CtStop]);
    }

    #[test]
    fn color_temperature_is_clamped_to_physical_range() {
        let (mut app, mut hal) = (online_app(), MockHal::default());
        app.on_color_temp(0, Some(255));
        let t = double_click(&mut app, &mut hal, 0);
        let t = click(&mut app, &mut hal, t, true);
        assert_eq!(app.view(t).coolness, Some(100));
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
        run(&mut app, &mut hal, 500, 1500, false, false);
        assert!(hal.0.is_empty());
    }

    #[test]
    fn percent_and_kelvin() {
        assert_eq!(level_percent(1), 0);
        assert_eq!(level_percent(127), 50);
        assert_eq!(level_percent(254), 100);
        assert_eq!(mireds_to_kelvin(370), 2700);
        assert_eq!(mireds_to_kelvin(153), 6550);
        assert_eq!(mireds_to_kelvin(250), 4000);
    }
}
