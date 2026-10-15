/*
 * Matter dimmer switch over Thread for ESP32-H2.
 *
 * Endpoint 1 is a Color Dimmer Switch (OnOff/LevelControl/ColorControl clients +
 * Binding server).
 * Application logic, buttons and display are in Rust (esp-idf-hal), see
 * components/switch_app.
 */

#include <esp_err.h>
#include <esp_log.h>
#include <nvs_flash.h>

#include <esp_matter.h>
#include <esp_matter_console.h>

#include <common_macros.h>

#if CHIP_DEVICE_CONFIG_ENABLE_THREAD
#include <esp_openthread_types.h>
#include <platform/ESP32/OpenthreadLauncher.h>
#endif

#include <switch_app.h>

#include "matter_glue.h"

static const char *TAG = "app_main";

using namespace esp_matter;
using namespace esp_matter::attribute;
using namespace esp_matter::endpoint;

static void app_event_cb(const ChipDeviceEvent *event, intptr_t arg)
{
    switch (event->Type) {
    case chip::DeviceLayer::DeviceEventType::kServerReady:
        // Over Thread this only fires once attached to a network.
        ESP_LOGI(TAG, "Server ready");
        matter_glue_refresh();
        break;

    case chip::DeviceLayer::DeviceEventType::kCommissioningComplete:
        ESP_LOGI(TAG, "Commissioning complete");
        matter_glue_refresh();
        break;

    case chip::DeviceLayer::DeviceEventType::kFailSafeTimerExpired:
        ESP_LOGW(TAG, "Commissioning failed, fail safe timer expired");
        break;

    case chip::DeviceLayer::DeviceEventType::kCommissioningWindowOpened:
        ESP_LOGI(TAG, "Commissioning window opened");
        break;

    case chip::DeviceLayer::DeviceEventType::kBindingsChangedViaCluster:
        ESP_LOGI(TAG, "Bindings changed");
        matter_glue_refresh();
        break;

    default:
        break;
    }
}

static esp_err_t app_identification_cb(identification::callback_type_t type, uint16_t endpoint_id, uint8_t effect_id,
                                       uint8_t effect_variant, void *priv_data)
{
    ESP_LOGI(TAG, "Identify: type %u, effect %u", type, effect_id);
    if (type == identification::START) {
        switch_app_post_identify(true);
    } else if (type == identification::STOP) {
        switch_app_post_identify(false);
    }
    return ESP_OK;
}

static esp_err_t app_attribute_update_cb(callback_type_t type, uint16_t endpoint_id, uint32_t cluster_id,
                                         uint32_t attribute_id, esp_matter_attr_val_t *val, void *priv_data)
{
    // The switch has no server attributes the application needs to act on.
    return ESP_OK;
}

extern "C" void app_main()
{
    ESP_ERROR_CHECK(nvs_flash_init());

    switch_app_config_t app_config = {
        .button_up_gpio = CONFIG_SWITCH_BUTTON_UP_GPIO,
        .button_down_gpio = CONFIG_SWITCH_BUTTON_DOWN_GPIO,
        .i2c_sda_gpio = CONFIG_SWITCH_I2C_SDA_GPIO,
        .i2c_scl_gpio = CONFIG_SWITCH_I2C_SCL_GPIO,
        .i2c_freq_hz = CONFIG_SWITCH_I2C_FREQ_HZ,
        .oled_addr = CONFIG_SWITCH_OLED_I2C_ADDR,
    };
    ABORT_APP_ON_FAILURE(switch_app_start(&app_config), ESP_LOGE(TAG, "Failed to start switch app"));

    node::config_t node_config;
    node_t *node = node::create(&node_config, app_attribute_update_cb, app_identification_cb);
    ABORT_APP_ON_FAILURE(node != nullptr, ESP_LOGE(TAG, "Failed to create Matter node"));

    color_dimmer_switch::config_t switch_config;
    endpoint_t *endpoint = color_dimmer_switch::create(node, &switch_config, ENDPOINT_FLAG_NONE, nullptr);
    ABORT_APP_ON_FAILURE(endpoint != nullptr, ESP_LOGE(TAG, "Failed to create color dimmer switch endpoint"));

    uint16_t switch_endpoint_id = endpoint::get_id(endpoint);
    ESP_LOGI(TAG, "Color dimmer switch created with endpoint_id %d", switch_endpoint_id);
    matter_glue_init(switch_endpoint_id);

#if CHIP_DEVICE_CONFIG_ENABLE_THREAD
    esp_openthread_platform_config_t config = {
        .radio_config = {.radio_mode = RADIO_MODE_NATIVE},
        .host_config = {.host_connection_mode = HOST_CONNECTION_MODE_NONE},
        .port_config = {.storage_partition_name = "nvs", .netif_queue_size = 10, .task_queue_size = 10},
    };
    set_openthread_platform_config(&config);
#endif

    esp_err_t err = esp_matter::start(app_event_cb);
    ABORT_APP_ON_FAILURE(err == ESP_OK, ESP_LOGE(TAG, "Failed to start Matter, err:%d", err));

    // Queued behind the stack initialization, so the server is up when this runs.
    CHIP_ERROR chip_err = chip::DeviceLayer::PlatformMgr().ScheduleWork([](intptr_t) {
        matter_glue_refresh();
        matter_glue_start_periodic();
    });
    ABORT_APP_ON_FAILURE(chip_err == CHIP_NO_ERROR, ESP_LOGE(TAG, "Failed to schedule binding refresh"));

#if CONFIG_ENABLE_CHIP_SHELL
    esp_matter::console::diagnostics_register_commands();
    esp_matter::console::factoryreset_register_commands();
    esp_matter::console::init();
#endif
}
