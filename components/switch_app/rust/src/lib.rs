//! Application logic for the Matter dimmer switch.
//!
//! The Matter stack (esp-matter, C++) and the ESP-IDF drivers live on the C side. This crate owns
//! button handling, the brightness state machine and the OLED rendering. See
//! `include/switch_app.h` for the FFI contract.

#![cfg_attr(target_os = "none", no_std)]

pub mod app;
pub mod buttons;
pub mod display;

#[cfg(target_os = "none")]
mod ffi;
