//! Application logic for the Matter dimmer switch.
//!
//! The Matter stack (esp-matter, C++) lives on the C++ side. This crate owns the buttons,
//! the OLED (via esp-idf-hal), the brightness/white state machine and the app thread.
//! See `include/switch_app.h` for the FFI contract.
//!
//! `app`, `buttons` and `display` are hardware independent and unit-tested on the host
//! (`cargo test`); `firmware` only builds for the ESP-IDF target.

pub mod app;
pub mod buttons;
pub mod display;

#[cfg(target_os = "espidf")]
mod firmware;
