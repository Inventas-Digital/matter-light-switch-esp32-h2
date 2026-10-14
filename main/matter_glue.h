#pragma once

#include <cstdint>

/* Registers the esp-matter client callbacks. Call before esp_matter::start(). */
void matter_glue_init(uint16_t switch_endpoint_id);

/*
 * Re-evaluates the binding table and (re)creates subscriptions to the bound
 * lights. Must run on the CHIP task (e.g. from a device event handler).
 */
void matter_glue_refresh();

/* Starts the periodic refresh/retry timer. Must run on the CHIP task. */
void matter_glue_start_periodic();
