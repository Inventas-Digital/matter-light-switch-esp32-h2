#include "app_task.h"

#include <stdlib.h>

#include <driver/gpio.h>
#include <driver/i2c_master.h>
#include <esp_log.h>
#include <esp_timer.h>
#include <freertos/FreeRTOS.h>
#include <freertos/queue.h>
#include <freertos/task.h>

#include <switch_app.h>

#define TICK_MS 10
#define I2C_TIMEOUT_MS 50

static const char *TAG = "app_task";

typedef enum {
    EV_LEVEL,
    EV_ONOFF,
    EV_COLOR_TEMP,
    EV_COLOR_TEMP_MIN,
    EV_COLOR_TEMP_MAX,
    EV_STATUS,
    EV_IDENTIFY,
} app_event_type_t;

typedef struct {
    uint8_t type;
    uint8_t valid;
    uint16_t value;
} app_event_t;

static QueueHandle_t s_queue;
static i2c_master_bus_handle_t s_i2c_bus;
static i2c_master_dev_handle_t s_i2c_dev;
static uint8_t s_i2c_dev_addr;

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

static void post(app_event_type_t type, bool valid, uint16_t value)
{
    app_event_t ev = {.type = type, .valid = valid, .value = value};
    if (xQueueSend(s_queue, &ev, 0) != pdTRUE) {
        ESP_LOGW(TAG, "Event queue full, dropping event %d", type);
    }
}

void app_task_post_level(bool valid, uint8_t level) { post(EV_LEVEL, valid, level); }
void app_task_post_onoff(bool on) { post(EV_ONOFF, true, on); }
void app_task_post_color_temp(bool valid, uint16_t mireds) { post(EV_COLOR_TEMP, valid, mireds); }
void app_task_post_color_temp_min(uint16_t mireds) { post(EV_COLOR_TEMP_MIN, true, mireds); }
void app_task_post_color_temp_max(uint16_t mireds) { post(EV_COLOR_TEMP_MAX, true, mireds); }
void app_task_post_status(uint8_t status) { post(EV_STATUS, true, status); }
void app_task_post_identify(bool active) { post(EV_IDENTIFY, true, active); }

static void dispatch(const app_event_t *ev)
{
    /* Physical color temperature limits arrive as separate reports. */
    static uint16_t ct_min, ct_max;

    switch (ev->type) {
    case EV_LEVEL:
        switch_app_on_level(now_ms(), ev->valid, ev->value);
        break;
    case EV_ONOFF:
        switch_app_on_onoff(ev->value);
        break;
    case EV_COLOR_TEMP:
        switch_app_on_color_temp(now_ms(), ev->valid, ev->value);
        break;
    case EV_COLOR_TEMP_MIN:
        ct_min = ev->value;
        switch_app_on_color_temp_range(ct_min, ct_max);
        break;
    case EV_COLOR_TEMP_MAX:
        ct_max = ev->value;
        switch_app_on_color_temp_range(ct_min, ct_max);
        break;
    case EV_STATUS:
        switch_app_on_status(ev->value);
        break;
    case EV_IDENTIFY:
        switch_app_set_identify(ev->value);
        break;
    }
}

static void app_task(void *arg)
{
    switch_app_init(now_ms(), CONFIG_SWITCH_OLED_I2C_ADDR);

    TickType_t last_wake = xTaskGetTickCount();
    for (;;) {
        app_event_t ev;
        while (xQueueReceive(s_queue, &ev, 0) == pdTRUE) {
            dispatch(&ev);
        }
        bool up = gpio_get_level(CONFIG_SWITCH_BUTTON_UP_GPIO) == 0;
        bool down = gpio_get_level(CONFIG_SWITCH_BUTTON_DOWN_GPIO) == 0;
        switch_app_tick(now_ms(), up, down);
        xTaskDelayUntil(&last_wake, pdMS_TO_TICKS(TICK_MS));
    }
}

void app_task_start(void)
{
    gpio_config_t buttons = {
        .pin_bit_mask = (1ULL << CONFIG_SWITCH_BUTTON_UP_GPIO) | (1ULL << CONFIG_SWITCH_BUTTON_DOWN_GPIO),
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
        .intr_type = GPIO_INTR_DISABLE,
    };
    ESP_ERROR_CHECK(gpio_config(&buttons));

    i2c_master_bus_config_t bus_cfg = {
        .i2c_port = I2C_NUM_0,
        .sda_io_num = CONFIG_SWITCH_I2C_SDA_GPIO,
        .scl_io_num = CONFIG_SWITCH_I2C_SCL_GPIO,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
        .flags.enable_internal_pullup = true,
    };
    ESP_ERROR_CHECK(i2c_new_master_bus(&bus_cfg, &s_i2c_bus));

    s_queue = xQueueCreate(16, sizeof(app_event_t));
    configASSERT(s_queue);
    xTaskCreate(app_task, "switch_app", 6144, NULL, 5, NULL);
}

/* ---- hal_* functions used by Rust (always called from the app task) ---- */

int32_t hal_i2c_write(uint8_t addr, const uint8_t *data, size_t len)
{
    if (s_i2c_dev == NULL || s_i2c_dev_addr != addr) {
        if (s_i2c_dev) {
            i2c_master_bus_rm_device(s_i2c_dev);
            s_i2c_dev = NULL;
        }
        i2c_device_config_t dev_cfg = {
            .dev_addr_length = I2C_ADDR_BIT_LEN_7,
            .device_address = addr,
            .scl_speed_hz = CONFIG_SWITCH_I2C_FREQ_HZ,
        };
        esp_err_t err = i2c_master_bus_add_device(s_i2c_bus, &dev_cfg, &s_i2c_dev);
        if (err != ESP_OK) {
            return err;
        }
        s_i2c_dev_addr = addr;
    }
    return i2c_master_transmit(s_i2c_dev, data, len, I2C_TIMEOUT_MS);
}

void hal_log(const char *msg, size_t len)
{
    ESP_LOGI("rust", "%.*s", (int)len, msg);
}

void hal_abort(const char *msg, size_t len)
{
    ESP_LOGE("rust", "%.*s", (int)len, msg);
    abort();
}
