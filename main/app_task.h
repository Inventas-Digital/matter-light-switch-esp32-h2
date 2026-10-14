/*
 * The app task owns the Rust application state. Other tasks (the Matter/CHIP
 * task in particular) hand data to it through these thread-safe post functions.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void app_task_start(void);

void app_task_post_level(bool valid, uint8_t level);
void app_task_post_onoff(bool on);
void app_task_post_color_temp(bool valid, uint16_t mireds);
void app_task_post_color_temp_min(uint16_t mireds);
void app_task_post_color_temp_max(uint16_t mireds);
void app_task_post_status(uint8_t status);
void app_task_post_identify(bool active);

#ifdef __cplusplus
}
#endif
