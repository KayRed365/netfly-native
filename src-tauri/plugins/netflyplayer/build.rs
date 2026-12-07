// Tauri picks up the Kotlin module in `android/` and wires it into the
// generated Gradle project. COMMANDS must match the @Command names on the
// Kotlin side AND the permission files under permissions/.
const COMMANDS: &[&str] = &["play"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
