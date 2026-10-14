//! C ABI glue: exported `switch_app_*` entry points and the `hal_*` imports they use.
//!
//! Threading contract: every `switch_app_*` function is called from the same FreeRTOS task
//! (the app task in `main/app_task.c`), so the global state needs no locking.

use core::cell::UnsafeCell;
use core::fmt::Write as _;

use embedded_hal::i2c::{ErrorKind, ErrorType, I2c, Operation, SevenBitAddress};
use ssd1306::{mode::BufferedGraphicsMode, prelude::*, I2CDisplayInterface, Ssd1306};

use crate::app::{App, Direction, Hal, LinkStatus, View};
use crate::display;

extern "C" {
    fn hal_i2c_write(addr: u8, data: *const u8, len: usize) -> i32;
    fn hal_send_step(dir: u8, step_size: u8, transition_ds: u16);
    fn hal_send_move(dir: u8, rate: u8);
    fn hal_send_stop();
    fn hal_send_ct_step(dir: u8, step_mireds: u8, transition_ds: u16);
    fn hal_send_ct_move(dir: u8, rate_mireds_per_s: u8);
    fn hal_send_ct_stop();
    fn hal_factory_reset();
    fn hal_log(msg: *const u8, len: usize);
    fn hal_abort(msg: *const u8, len: usize) -> !;
}

/// Minimum time between display refreshes.
const FRAME_MS: u32 = 50;
/// Retry period when the display is missing or failed.
const DISPLAY_RETRY_MS: u32 = 2000;

struct FfiHal;

fn dir_code(dir: Direction) -> u8 {
    match dir {
        Direction::Up => 0,
        Direction::Down => 1,
    }
}

impl Hal for FfiHal {
    fn send_step(&mut self, dir: Direction, step_size: u8, transition_ds: u16) {
        unsafe { hal_send_step(dir_code(dir), step_size, transition_ds) }
    }
    fn send_move(&mut self, dir: Direction, rate: u8) {
        unsafe { hal_send_move(dir_code(dir), rate) }
    }
    fn send_stop(&mut self) {
        unsafe { hal_send_stop() }
    }
    fn send_ct_step(&mut self, dir: Direction, step_mireds: u8, transition_ds: u16) {
        unsafe { hal_send_ct_step(dir_code(dir), step_mireds, transition_ds) }
    }
    fn send_ct_move(&mut self, dir: Direction, rate_mireds_per_s: u8) {
        unsafe { hal_send_ct_move(dir_code(dir), rate_mireds_per_s) }
    }
    fn send_ct_stop(&mut self) {
        unsafe { hal_send_ct_stop() }
    }
    fn factory_reset(&mut self) {
        unsafe { hal_factory_reset() }
    }
}

/// embedded-hal I2C bus backed by the ESP-IDF i2c_master driver (write-only).
struct IdfI2c;

#[derive(Debug)]
struct I2cError;

impl embedded_hal::i2c::Error for I2cError {
    fn kind(&self) -> ErrorKind {
        ErrorKind::Other
    }
}

impl ErrorType for IdfI2c {
    type Error = I2cError;
}

impl I2c<SevenBitAddress> for IdfI2c {
    fn transaction(&mut self, address: u8, operations: &mut [Operation<'_>]) -> Result<(), I2cError> {
        for op in operations {
            match op {
                Operation::Write(bytes) => {
                    if unsafe { hal_i2c_write(address, bytes.as_ptr(), bytes.len()) } != 0 {
                        return Err(I2cError);
                    }
                }
                Operation::Read(_) => return Err(I2cError),
            }
        }
        Ok(())
    }
}

type Oled = Ssd1306<I2CInterface<IdfI2c>, DisplaySize64x48, BufferedGraphicsMode<DisplaySize64x48>>;

struct State {
    app: App,
    oled_addr: u8,
    oled: Option<Oled>,
    last_view: Option<View>,
    last_frame_ms: u32,
    last_display_attempt_ms: u32,
}

struct Global(UnsafeCell<Option<State>>);
// SAFETY: only accessed from the app task, see module docs.
unsafe impl Sync for Global {}

static STATE: Global = Global(UnsafeCell::new(None));

fn state() -> &'static mut State {
    // SAFETY: single-task access, see module docs.
    let state = unsafe { &mut *STATE.0.get() };
    match state {
        Some(s) => s,
        None => abort("switch_app used before switch_app_init"),
    }
}

fn log(args: core::fmt::Arguments) {
    let mut buf = Buf::<96>::new();
    let _ = buf.write_fmt(args);
    unsafe { hal_log(buf.data.as_ptr(), buf.len) }
}

fn abort(msg: &str) -> ! {
    unsafe { hal_abort(msg.as_ptr(), msg.len()) }
}

fn init_display(addr: u8) -> Option<Oled> {
    let interface = I2CDisplayInterface::new_custom_address(IdfI2c, addr);
    let mut oled = Ssd1306::new(interface, DisplaySize64x48, DisplayRotation::Rotate0).into_buffered_graphics_mode();
    match oled.init() {
        Ok(()) => {
            log(format_args!("OLED ready at 0x{addr:02x}"));
            Some(oled)
        }
        Err(_) => {
            log(format_args!("OLED not responding at 0x{addr:02x}"));
            None
        }
    }
}

impl State {
    fn refresh_display(&mut self, now_ms: u32) {
        if self.oled.is_none() {
            if now_ms.wrapping_sub(self.last_display_attempt_ms) < DISPLAY_RETRY_MS {
                return;
            }
            self.last_display_attempt_ms = now_ms;
            self.oled = init_display(self.oled_addr);
            self.last_view = None;
            if self.oled.is_none() {
                return;
            }
        }

        let view = self.app.view(now_ms);
        if self.last_view == Some(view) || now_ms.wrapping_sub(self.last_frame_ms) < FRAME_MS {
            return;
        }
        let Some(oled) = self.oled.as_mut() else { return };
        let _ = display::render(&view, oled);
        if oled.flush().is_err() {
            log(format_args!("OLED flush failed"));
            self.oled = None;
            self.last_display_attempt_ms = now_ms;
            return;
        }
        self.last_view = Some(view);
        self.last_frame_ms = now_ms;
    }
}

#[no_mangle]
pub extern "C" fn switch_app_init(now_ms: u32, oled_addr: u8) {
    let slot = unsafe { &mut *STATE.0.get() };
    *slot = Some(State {
        app: App::new(),
        oled_addr,
        oled: init_display(oled_addr),
        last_view: None,
        last_frame_ms: now_ms.wrapping_sub(FRAME_MS),
        last_display_attempt_ms: now_ms,
    });
}

#[no_mangle]
pub extern "C" fn switch_app_tick(now_ms: u32, up_pressed: bool, down_pressed: bool) {
    let s = state();
    s.app.tick(now_ms, up_pressed, down_pressed, &mut FfiHal);
    s.refresh_display(now_ms);
}

#[no_mangle]
pub extern "C" fn switch_app_on_level(now_ms: u32, valid: bool, level: u8) {
    state().app.on_level(now_ms, valid.then_some(level));
}

#[no_mangle]
pub extern "C" fn switch_app_on_onoff(on: bool) {
    state().app.on_onoff(on);
}

#[no_mangle]
pub extern "C" fn switch_app_on_color_temp(now_ms: u32, valid: bool, mireds: u16) {
    state().app.on_color_temp(now_ms, valid.then_some(mireds));
}

#[no_mangle]
pub extern "C" fn switch_app_on_color_temp_range(min_mireds: u16, max_mireds: u16) {
    state().app.on_color_temp_range(min_mireds, max_mireds);
}

#[no_mangle]
pub extern "C" fn switch_app_on_status(status: u8) {
    state().app.on_status(LinkStatus::from_u8(status));
}

#[no_mangle]
pub extern "C" fn switch_app_set_identify(active: bool) {
    state().app.set_identify(active);
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let mut buf = Buf::<128>::new();
    let _ = write!(buf, "Rust panic: {info}");
    unsafe { hal_abort(buf.data.as_ptr(), buf.len) }
}

/// Truncating fixed-capacity formatter.
struct Buf<const N: usize> {
    data: [u8; N],
    len: usize,
}

impl<const N: usize> Buf<N> {
    fn new() -> Self {
        Self { data: [0; N], len: 0 }
    }
}

impl<const N: usize> core::fmt::Write for Buf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(N - self.len);
        self.data[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}
