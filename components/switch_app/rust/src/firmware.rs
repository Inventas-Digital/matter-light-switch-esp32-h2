//! ESP-IDF runtime: the app thread, GPIO/I2C via esp-idf-hal, and the C ABI towards the
//! C++ Matter layer.
//!
//! * C++ -> Rust: `switch_app_start()` once, then the thread-safe `switch_app_post_*()`
//!   functions, which queue events for the app thread.
//! * Rust -> C++: the `matter_*()` command functions, called from the app thread.

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::OnceLock;
use std::thread;
use std::time::Instant;

use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{AnyIOPin, Input, PinDriver, Pull};
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::sys::EspError;
use ssd1306::{mode::BufferedGraphicsMode, prelude::*, I2CDisplayInterface, Ssd1306};

use crate::app::{App, Direction, Hal, LinkStatus};
use crate::display;

/// App loop period. Must be a FreeRTOS delay: on ESP-IDF, `std::thread::sleep` busy-waits for
/// durations shorter than one FreeRTOS tick (10 ms) and starves the idle task.
const TICK_MS: u32 = 10;
/// Minimum time between display refreshes.
const FRAME_MS: u32 = 50;
/// Retry period when the display is missing or failed.
const DISPLAY_RETRY_MS: u32 = 2000;
const EVENT_QUEUE_LEN: usize = 16;
const APP_THREAD_STACK: usize = 8 * 1024;

/// Hardware configuration from Kconfig, passed by the C++ side.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SwitchAppConfig {
    pub button_up_gpio: i32,
    pub button_down_gpio: i32,
    pub i2c_sda_gpio: i32,
    pub i2c_scl_gpio: i32,
    pub i2c_freq_hz: u32,
    pub oled_addr: u8,
}

/// Reports from the Matter layer, delivered to the app thread.
#[derive(Debug)]
enum Event {
    Level(Option<u8>),
    OnOff(bool),
    ColorTemp(Option<u16>),
    ColorTempMin(u16),
    ColorTempMax(u16),
    Status(LinkStatus),
    Identify(bool),
}

static EVENTS: OnceLock<SyncSender<Event>> = OnceLock::new();

fn post(event: Event) {
    match EVENTS.get() {
        Some(tx) => {
            if tx.try_send(event).is_err() {
                log::warn!("Event queue full, dropping event");
            }
        }
        None => log::warn!("Event before switch_app_start: {event:?}"),
    }
}

extern "C" {
    fn matter_level_step(dir: u8, step_size: u8, transition_ds: u16);
    fn matter_level_move(dir: u8, rate: u8);
    fn matter_level_stop();
    fn matter_ct_step(dir: u8, step_mireds: u8, transition_ds: u16);
    fn matter_ct_move(dir: u8, rate_mireds_per_s: u8);
    fn matter_ct_stop();
    fn matter_factory_reset();
}

/// Sends the application's commands through the C++ Matter layer.
struct MatterHal;

fn dir_code(dir: Direction) -> u8 {
    match dir {
        Direction::Up => 0,
        Direction::Down => 1,
    }
}

impl Hal for MatterHal {
    fn send_step(&mut self, dir: Direction, step_size: u8, transition_ds: u16) {
        unsafe { matter_level_step(dir_code(dir), step_size, transition_ds) }
    }
    fn send_move(&mut self, dir: Direction, rate: u8) {
        unsafe { matter_level_move(dir_code(dir), rate) }
    }
    fn send_stop(&mut self) {
        unsafe { matter_level_stop() }
    }
    fn send_ct_step(&mut self, dir: Direction, step_mireds: u8, transition_ds: u16) {
        unsafe { matter_ct_step(dir_code(dir), step_mireds, transition_ds) }
    }
    fn send_ct_move(&mut self, dir: Direction, rate_mireds_per_s: u8) {
        unsafe { matter_ct_move(dir_code(dir), rate_mireds_per_s) }
    }
    fn send_ct_stop(&mut self) {
        unsafe { matter_ct_stop() }
    }
    fn factory_reset(&mut self) {
        unsafe { matter_factory_reset() }
    }
}

type Oled = Ssd1306<I2CInterface<I2cDriver<'static>>, DisplaySize64x48, BufferedGraphicsMode<DisplaySize64x48>>;

/// The OLED, which may be absent or unplugged; re-initialized periodically when missing.
enum Display {
    Missing { i2c: I2cDriver<'static>, last_attempt_ms: u32 },
    Ready { oled: Oled, last_view: Option<crate::app::View>, last_frame_ms: u32 },
}

impl Display {
    fn new(i2c: I2cDriver<'static>, addr: u8, now_ms: u32) -> Self {
        Self::init(i2c, addr, now_ms)
    }

    fn init(i2c: I2cDriver<'static>, addr: u8, now_ms: u32) -> Self {
        let interface = I2CDisplayInterface::new_custom_address(i2c, addr);
        let mut oled = Ssd1306::new(interface, DisplaySize64x48, DisplayRotation::Rotate0).into_buffered_graphics_mode();
        match oled.init() {
            Ok(()) => {
                log::info!("OLED ready at 0x{addr:02x}");
                Self::Ready { oled, last_view: None, last_frame_ms: now_ms.wrapping_sub(FRAME_MS) }
            }
            Err(_) => {
                log::info!("OLED not responding at 0x{addr:02x}");
                Self::Missing { i2c: oled.release().release(), last_attempt_ms: now_ms }
            }
        }
    }

    fn refresh(self, app: &App, addr: u8, now_ms: u32) -> Self {
        match self {
            Self::Missing { i2c, last_attempt_ms } => {
                if now_ms.wrapping_sub(last_attempt_ms) < DISPLAY_RETRY_MS {
                    Self::Missing { i2c, last_attempt_ms }
                } else {
                    Self::init(i2c, addr, now_ms)
                }
            }
            Self::Ready { mut oled, last_view, last_frame_ms } => {
                let view = app.view(now_ms);
                if last_view == Some(view) || now_ms.wrapping_sub(last_frame_ms) < FRAME_MS {
                    return Self::Ready { oled, last_view, last_frame_ms };
                }
                let _ = display::render(&view, &mut oled);
                if oled.flush().is_err() {
                    log::warn!("OLED flush failed");
                    return Self::Missing { i2c: oled.release().release(), last_attempt_ms: now_ms };
                }
                Self::Ready { oled, last_view: Some(view), last_frame_ms: now_ms }
            }
        }
    }
}

fn input_pin(gpio: i32) -> Result<PinDriver<'static, Input>, EspError> {
    // SAFETY: each configured GPIO is used by exactly one driver in this module.
    PinDriver::input(unsafe { AnyIOPin::steal(gpio as u8) }, Pull::Up)
}

fn run(config: SwitchAppConfig, events: Receiver<Event>) -> Result<(), EspError> {
    let peripherals = Peripherals::take()?;
    let up = input_pin(config.button_up_gpio)?;
    let down = input_pin(config.button_down_gpio)?;
    let i2c = I2cDriver::new(
        peripherals.i2c0,
        // SAFETY: as above, the I2C pins are only used by this driver.
        unsafe { AnyIOPin::steal(config.i2c_sda_gpio as u8) },
        unsafe { AnyIOPin::steal(config.i2c_scl_gpio as u8) },
        &I2cConfig::new()
            .baudrate(Hertz(config.i2c_freq_hz))
            .sda_enable_pullup(true)
            .scl_enable_pullup(true),
    )?;

    let start = Instant::now();
    let now_ms = || start.elapsed().as_millis() as u32;
    let mut app = App::new();
    let mut display = Display::new(i2c, config.oled_addr, now_ms());

    loop {
        loop {
            match events.try_recv() {
                Ok(event) => dispatch(&mut app, event, now_ms()),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => unreachable!("sender is static"),
            }
        }

        let now = now_ms();
        app.tick(now, up.is_low(), down.is_low(), &mut MatterHal);
        display = display.refresh(&app, config.oled_addr, now);

        // Timing in the app uses real timestamps, so the loop period need not be exact.
        FreeRtos::delay_ms(TICK_MS);
    }
}

fn dispatch(app: &mut App, event: Event, now_ms: u32) {
    match event {
        Event::Level(level) => app.on_level(now_ms, level),
        Event::OnOff(on) => app.on_onoff(on),
        Event::ColorTemp(mireds) => app.on_color_temp(now_ms, mireds),
        // Zero keeps the current value, so the two limits can arrive independently.
        Event::ColorTempMin(min) => app.on_color_temp_range(min, 0),
        Event::ColorTempMax(max) => app.on_color_temp_range(0, max),
        Event::Status(status) => app.on_status(status),
        Event::Identify(active) => app.set_identify(active),
    }
}

/// Starts the app thread. Call once from `app_main`, before starting Matter.
///
/// # Safety
/// `config` must point to a valid `SwitchAppConfig`.
#[no_mangle]
pub unsafe extern "C" fn switch_app_start(config: *const SwitchAppConfig) -> bool {
    // Required once so the esp-idf-sys runtime patches get linked in.
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let config = *config;
    let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE_LEN);
    if EVENTS.set(tx).is_err() {
        log::error!("switch_app_start called twice");
        return false;
    }
    log::info!("Starting switch app: {config:?}");

    let spawned = thread::Builder::new()
        .name("switch_app".into())
        .stack_size(APP_THREAD_STACK)
        .spawn(move || {
            if let Err(err) = run(config, rx) {
                log::error!("Switch app stopped: {err}");
            }
        });
    spawned.is_ok()
}

#[no_mangle]
pub extern "C" fn switch_app_post_level(valid: bool, level: u8) {
    post(Event::Level(valid.then_some(level)));
}

#[no_mangle]
pub extern "C" fn switch_app_post_onoff(on: bool) {
    post(Event::OnOff(on));
}

#[no_mangle]
pub extern "C" fn switch_app_post_color_temp(valid: bool, mireds: u16) {
    post(Event::ColorTemp(valid.then_some(mireds)));
}

#[no_mangle]
pub extern "C" fn switch_app_post_color_temp_min(mireds: u16) {
    post(Event::ColorTempMin(mireds));
}

#[no_mangle]
pub extern "C" fn switch_app_post_color_temp_max(mireds: u16) {
    post(Event::ColorTempMax(mireds));
}

#[no_mangle]
pub extern "C" fn switch_app_post_status(status: u8) {
    post(Event::Status(LinkStatus::from_u8(status)));
}

#[no_mangle]
pub extern "C" fn switch_app_post_identify(active: bool) {
    post(Event::Identify(active));
}
