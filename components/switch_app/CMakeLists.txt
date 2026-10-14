# Builds the Rust application logic with cargo and exposes it as an IDF component.

idf_component_register(INCLUDE_DIRS "include")

set(RUST_DIR "${CMAKE_CURRENT_LIST_DIR}/rust")
set(RUST_TARGET "riscv32imac-unknown-none-elf")
set(RUST_TARGET_DIR "${CMAKE_BINARY_DIR}/rust-target")
set(RUST_LIB "${RUST_TARGET_DIR}/${RUST_TARGET}/release/libswitch_app.a")

file(GLOB_RECURSE RUST_SOURCES CONFIGURE_DEPENDS
     "${RUST_DIR}/src/*.rs" "${RUST_DIR}/Cargo.toml" "${RUST_DIR}/Cargo.lock")

# Run cargo with a clean environment: the IDF build exports CC/CFLAGS etc. for the
# Xtensa/RISC-V GCC, which must not leak into host build scripts.
add_custom_command(
    OUTPUT "${RUST_LIB}"
    COMMAND ${CMAKE_COMMAND} -E env --unset=CC --unset=CXX --unset=CFLAGS --unset=CXXFLAGS --unset=LDFLAGS
            cargo build --release --target ${RUST_TARGET} --target-dir "${RUST_TARGET_DIR}"
    WORKING_DIRECTORY "${RUST_DIR}"
    DEPENDS ${RUST_SOURCES}
    USES_TERMINAL
    COMMENT "Building Rust application logic (cargo)")
add_custom_target(switch_app_cargo DEPENDS "${RUST_LIB}")

add_prebuilt_library(switch_app_rust "${RUST_LIB}")
add_dependencies(switch_app_rust switch_app_cargo)
target_link_libraries(${COMPONENT_LIB} INTERFACE switch_app_rust)
# The Rust code calls hal_* functions implemented in main; list main after the
# Rust archive so the linker resolves them.
target_link_libraries(switch_app_rust INTERFACE idf::main)
