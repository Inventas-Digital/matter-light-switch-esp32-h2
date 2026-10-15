/*
 * FFI contract between the C++ Matter layer and the Rust application
 * (components/switch_app/rust/src/firmware.rs).
 *
 * Rust runs its own thread ("switch_app") that owns the buttons, the OLED
 * (esp-idf-hal) and the application state. The C++ side posts light reports
 * to it and implements the matter_* commands it sends.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Values for switch_app_post_status(). Must match app::LinkStatus in Rust. */
typedef enum {
    SWITCH_LINK_NOT_COMMISSIONED = 0,
    SWITCH_LINK_NO_BINDINGS = 1,
    SWITCH_LINK_CONNECTING = 2,
    SWITCH_LINK_ONLINE = 3,
    SWITCH_LINK_OFFLINE = 4,
} switch_link_status_t;

/* Direction codes passed to matter_*(). For color temperature, UP means
 * cooler (higher Kelvin, fewer mireds). */
#define SWITCH_DIR_UP 0
#define SWITCH_DIR_DOWN 1

/* Must match firmware::SwitchAppConfig in Rust. */
typedef struct {
    int32_t button_up_gpio;
    int32_t button_down_gpio;
    int32_t i2c_sda_gpio;
    int32_t i2c_scl_gpio;
    uint32_t i2c_freq_hz;
    uint8_t oled_addr;
} switch_app_config_t;

/* ---- Implemented in Rust ---- */

/* Starts the Rust app thread. Call once from app_main before starting Matter. */
bool switch_app_start(const switch_app_config_t *config);

/* Thread-safe; called from the CHIP task with reports from bound lights. */
void switch_app_post_level(bool valid, uint8_t level); /* CurrentLevel; valid=false: null */
void switch_app_post_onoff(bool on);
void switch_app_post_color_temp(bool valid, uint16_t mireds); /* valid=false: unsupported */
void switch_app_post_color_temp_min(uint16_t mireds);
void switch_app_post_color_temp_max(uint16_t mireds);
void switch_app_post_status(uint8_t status);
void switch_app_post_identify(bool active);

/* ---- Implemented in C++ (main/matter_glue.cpp), called from the Rust thread ---- */

void matter_level_step(uint8_t dir, uint8_t step_size, uint16_t transition_ds);
void matter_level_move(uint8_t dir, uint8_t rate);
void matter_level_stop(void);
void matter_ct_step(uint8_t dir, uint8_t step_mireds, uint16_t transition_ds);
void matter_ct_move(uint8_t dir, uint8_t rate_mireds_per_s);
void matter_ct_stop(void);
void matter_factory_reset(void);

#ifdef __cplusplus
}
#endif
