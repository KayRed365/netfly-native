// Entry point. All logic lives in the library crate (netfly_native_lib) so the
// same code is exercised by `cargo test` without going through a bundled app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    netfly_native_lib::run();
}
