//! Build Tauri.
//!
//! CHANTIER 2 (audit) : la PWA distante (Railway) chargée dans le WebView
//! n'avait PAS le droit d'appeler les commandes Rust. Les commandes
//! applicatives (invoke_handler) ne sont PAS couvertes par les permissions
//! core/plugins de capabilities/default.json : pour qu'une origine distante
//! puisse les invoquer, il faut
//!   1. les déclarer ici (AppManifest::commands) -> tauri-build génère les
//!      permissions `allow-<commande>` (snake_case),
//!   2. les accorder dans src-tauri/capabilities/default.json, la capability
//!      qui couvre la fenêtre main ET l'origine https://...up.railway.app
//!      (champ `remote.urls`).
//! C'est ce double mécanisme qui débloque le bouton « Synchroniser » et le
//! chargement des plugins .cs3 dans l'EXE et l'APK.

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                &[
                    // noyau
                    "native_platform",
                    "native_version",
                    "devtools_open",
                    // OTA
                    "native_check_update",
                    "native_install_update",
                    // dépôts / plugins .cs3
                    "repo_list_plugins",
                    "repo_install_plugin",
                    "repo_install_all",
                    "repo_installed_plugins",
                    "repo_remove_plugin",
                    "repo_remove_repo",
                    // pont JVM (CloudStream)
                    "jvm_bridge_health",
                    "jvm_invoke_plugin",
                    "jvm_search_plugins",
                    "jvm_load_links",
                    // torrent + lecture
                    "torrent_add",
                    "torrent_stream_url",
                    "mpv_play",
                    "play_with_audio",
                    "probe_audio_tracks",
                ],
            ]),
        ),
    )
    .expect("tauri-build failed");
}
