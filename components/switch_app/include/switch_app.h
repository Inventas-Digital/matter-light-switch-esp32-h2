/*
 * FFI contract between the C/C++ firmware and the Rust application logic
 * (components/switch_app/rust).
 *
 * All switch_app_* functions must be called from the same task (the app task).
 * The hal_* functions are implemented on the C/C++ side and are called by Rust
 * from within switch_app_* calls, i.e. also from the app task.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Values for switch_app_on_status(). Must match app::LinkStatus in Rust. */
typedef enum {
    SWITCH_LINK_NOT_COMMISSIONED = 0,
    SWITCH_LINK_NO_BINDINGS = 1,
    SWITCH_LINK_CONNECTING = 2,
    SWITCH_LINK_ONLINE = 3,
    SWITCH_LINK_OFFLINE = 4,
} switch_link_status_t;

/* Direction codes passed to hal_send_*(). For color temperature, UP means
 * cooler (higher Kelvin, fewer mireds). */
#define SWITCH_DIR_UP 0
#define SWITCH_DIR_DOWN 1

/* ---- Implemented in Rust ---- */

void switch_app_init(uint32_t now_ms, uint8_t oled_addr);
/* Call periodically (~10 ms) with the raw button levels (true = pressed). */
void switch_app_tick(uint32_t now_ms, bool up_pressed, bool down_pressed);
/* LevelControl CurrentLevel report from a bound light; valid=false means null. */
void switch_app_on_level(uint32_t now_ms, bool valid, uint8_t level);
/* OnOff attribute report from a bound light. */
void switch_app_on_onoff(bool on);
/* ColorControl ColorTemperatureMireds report; valid=false if unsupported. */
void switch_app_on_color_temp(uint32_t now_ms, bool valid, uint16_t mireds);
/* ColorControl ColorTempPhysicalMin/MaxMireds; 0 = not (yet) known. */
void switch_app_on_color_temp_range(uint16_t min_mireds, uint16_t max_mireds);
void switch_app_on_status(uint8_t status);
void switch_app_set_identify(bool active);

/* ---- Implemented in C/C++, called from Rust ---- */

/* Returns 0 on success. */
int32_t hal_i2c_write(uint8_t addr, const uint8_t *data, size_t len);
void hal_send_step(uint8_t dir, uint8_t step_size, uint16_t transition_ds);
void hal_send_move(uint8_t dir, uint8_t rate);
void hal_send_stop(void);
void hal_send_ct_step(uint8_t dir, uint8_t step_mireds, uint16_t transition_ds);
void hal_send_ct_move(uint8_t dir, uint8_t rate_mireds_per_s);
void hal_send_ct_stop(void);
void hal_factory_reset(void);
void hal_log(const char *msg, size_t len);
void hal_abort(const char *msg, size_t len) __attribute__((noreturn));

#ifdef __cplusplus
}
#endif
