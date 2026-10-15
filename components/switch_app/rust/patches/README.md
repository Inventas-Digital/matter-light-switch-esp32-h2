# Local crate patches

## esp-idf-sys 0.38.1

Unmodified copy of esp-idf-sys 0.38.1 from crates.io, with one change in
`src/checks/libc.rs`: the build-time check that `sys::IPV6_UNICAST_HOPS` matches
`libc::IPV6_UNICAST_HOPS` is skipped on ESP-IDF 6.

ESP-IDF 6 defines that constant in `esp_libc/platform_include/net/if.h`, but in
this CMake-first build the generated bindings contain nothing from that header
(`SOMAXCONN`, `NI_MAXHOST`, `IF_NAMESIZE` are missing too), so the check fails to
compile with `cannot find value IPV6_UNICAST_HOPS in module sys`. The constant is
not used by this project.

Remove this patch (and the `[patch.crates-io]` entry in `Cargo.toml`) once a
released esp-idf-sys builds against ESP-IDF 6.0 with `CONFIG_LWIP_IPV6=y` in a
CMake-first project.
