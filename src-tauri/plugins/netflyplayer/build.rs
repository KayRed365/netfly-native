// Tauri picks up the Kotlin module in `android/` and wires it into the
// generated Gradle project. COMMANDS must match the Rust command names in
// lib.rs (generate_handler) AND the permission files under permissions/ :
// tauri-plugin generates `allow-<commande>` for EACH entry here, so a
// missing entry makes the whole `netflyplayer:default` set invalid
// (tauri-build failed: "Permission netflyplayer:default not found").
const COMMANDS: &[&str] = &[
    "play",
    "cs3_search_plugins",
    "cs3_load_links",
    "cs3_extract_url",
    "cs3_invoke_plugin",
    "audio_tracks",
    "set_audio_track",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
