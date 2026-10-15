# Rust application component, built with cargo against this ESP-IDF build
# ("CMake-first" esp-idf-sys build, as in esp-rs/esp-idf-template's cmake variant).

# esp-idf-hal has no per-driver component cfgs yet, so all drivers must be available
# for its bindings. pthread is required by Rust std.
set(RUST_DEPS "pthread" "driver" "vfs" "esp_timer" "esp_adc" "sdmmc"
    "esp_driver_cam" "esp_driver_dac" "esp_driver_gpio" "esp_driver_gptimer" "esp_driver_i2c"
    "esp_driver_i2s" "esp_driver_ledc" "esp_driver_mcpwm" "esp_driver_parlio" "esp_driver_pcnt"
    "esp_driver_ppa" "esp_driver_rmt" "esp_driver_sdio" "esp_driver_sdm" "esp_driver_sdmmc"
    "esp_driver_sdspi" "esp_driver_spi" "esp_driver_touch_sens" "esp_driver_tsens" "esp_driver_twai"
    "esp_driver_uart" "esp_driver_usb_serial_jtag"
    # esp-idf-sys includes BT and OpenThread headers whenever they are enabled in sdkconfig,
    # and checks IPv6 socket constants when CONFIG_LWIP_IPV6 is set, which needs the lwip
    # component's headers in the bindings.
    "bt" "openthread" "lwip"
    # esp-idf-svc's fs module needs these (as in esp-idf-template); unused code is gc'd.
    "fatfs" "spiffs")

idf_component_register(
    SRCS "placeholder.c"
    INCLUDE_DIRS "include"
    PRIV_REQUIRES "${RUST_DEPS}")

set(RUST_TARGET "riscv32imac-esp-espidf")
set(CARGO_PROJECT_DIR "${CMAKE_CURRENT_LIST_DIR}/rust")
set(CARGO_BUILD_DIR "${CMAKE_CURRENT_BINARY_DIR}")
set(CARGO_TARGET_DIR "${CARGO_BUILD_DIR}/target")
set(RUST_STATIC_LIBRARY "${CARGO_TARGET_DIR}/${RUST_TARGET}/release/libswitch_app.a")

idf_build_get_property(sdkconfig SDKCONFIG)
idf_build_get_property(idf_path IDF_PATH)

ExternalProject_Add(
    switch_app_cargo
    PREFIX "${CARGO_PROJECT_DIR}"
    DOWNLOAD_COMMAND ""
    # esp-idf-sys' build script does not watch the CARGO_CMAKE_BUILD_* variables, so start
    # from a clean cargo build whenever CMake (re)configures this step.
    CONFIGURE_COMMAND ${CMAKE_COMMAND} -E env
        cargo clean --target ${RUST_TARGET} --target-dir ${CARGO_TARGET_DIR}
    USES_TERMINAL_BUILD true
    # The CARGO_CMAKE_BUILD_* variables make esp-idf-sys generate bindings for this
    # exact build (include dirs, components, sdkconfig) instead of building ESP-IDF itself.
    BUILD_COMMAND ${CMAKE_COMMAND} -E env
        CARGO_CMAKE_BUILD_INCLUDES=$<TARGET_PROPERTY:${COMPONENT_LIB},INCLUDE_DIRECTORIES>
        CARGO_CMAKE_BUILD_LINK_LIBRARIES=$<TARGET_PROPERTY:${COMPONENT_LIB},LINK_LIBRARIES>
        CARGO_CMAKE_BUILD_SDKCONFIG=${sdkconfig}
        CARGO_CMAKE_BUILD_ESP_IDF=${idf_path}
        CARGO_CMAKE_BUILD_COMPILER=${CMAKE_C_COMPILER}
        RUSTFLAGS=--cfg=espidf_time64
        MCU=${CONFIG_IDF_TARGET}
        cargo build --release --target ${RUST_TARGET} --target-dir ${CARGO_TARGET_DIR}
            -Zbuild-std=std,panic_abort
    INSTALL_COMMAND ""
    BUILD_ALWAYS TRUE
    TMP_DIR "${CARGO_BUILD_DIR}/tmp"
    STAMP_DIR "${CARGO_BUILD_DIR}/stamp"
    DOWNLOAD_DIR "${CARGO_BUILD_DIR}"
    SOURCE_DIR "${CARGO_PROJECT_DIR}"
    BINARY_DIR "${CARGO_PROJECT_DIR}"
    INSTALL_DIR "${CARGO_BUILD_DIR}"
    BUILD_BYPRODUCTS "${RUST_STATIC_LIBRARY}")

add_prebuilt_library(switch_app_rust "${RUST_STATIC_LIBRARY}" PRIV_REQUIRES "${RUST_DEPS}")
add_dependencies(switch_app_rust switch_app_cargo)
target_link_libraries(${COMPONENT_LIB} PUBLIC switch_app_rust)
# The Rust code calls matter_* functions implemented in main; list main after the
# Rust archive so the linker resolves them.
target_link_libraries(switch_app_rust INTERFACE "$<LINK_ONLY:idf::main>")
