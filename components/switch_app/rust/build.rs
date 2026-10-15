fn main() {
    // Propagate ESP-IDF build settings from esp-idf-sys (firmware builds only; host
    // `cargo test` builds have no ESP-IDF).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("espidf") {
        embuild::espidf::sysenv::output();
    }
}
