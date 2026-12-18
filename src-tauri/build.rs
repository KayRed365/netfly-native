//! Build Tauri.
//!
//! CHANTIER 2 (audit) : la PWA distante (Railway) chargée dans le WebView
//! n'avait PAS le droit d'appeler les commandes Rust. Les commandes
//! applicatives (invoke_handler) ne sont PAS couvertes par les permissions
//! core/plugins de capabilities/default.json : pour qu'une origine distante
//! puisse les invoquer, il faut
//!   1. les déclarer ici (AppManifest::commands) -> tauri-build génère les
//!      permissions `allow-<commande>` (nom du littéral, snake_case),
//!   2. les accorder dans src-tauri/capabilities/default.json, la capability
//!      qui couvre la fenêtre main ET l'origine https://...up.railway.app
//!      (champ `remote.urls`).
//! C'est ce double mécanisme qui débloque le bouton « Synchroniser » et le
//! chargement des plugins .cs3 dans l'EXE et l'APK.
//!
//! Signature (tauri-build 2.8) : `commands(&'static [&'static str])` — liste
//! PLATE de noms de commandes. (La forme imbriquée `&[&[...]]` donne E0308.)

fn main() {
    // Plugin netflyplayer : ses permissions (netflyplayer:default,
    // allow-cs3-*, ...) sont déclarées ICI via InlinedPlugin — sur Tauri 2.8
    // les fichiers générés par le build.rs du plugin ne sont PAS découverts
    // automatiquement par tauri-build côté app, et la capability référençant
    // netflyplayer:default faisait échouer le build
    // ("Permission netflyplayer:default not found").
    let netflyplayer = tauri_build::InlinedPlugin::new()
        .commands(&[
            "play",
            "cs3_search_plugins",
            "cs3_load_links",
            "cs3_extract_url",
            "cs3_invoke_plugin",
            "audio_tracks",
            "set_audio_track",
        ])
        .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands);

    // Plugin android-installer (OTA APK, capabilities/android.json) : même
    // mécanisme que netflyplayer — les fichiers générés par le build.rs du
    // plugin ne sont pas découverts automatiquement par tauri-build côté app,
    // donc sans InlinedPlugin le build échouait avec
    // "Permission android-installer:default not found".
    let android_installer = tauri_build::InlinedPlugin::new()
        .commands(&[
            "install",
            "can_install",
            "request_install_permission",
        ])
        .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands);

    tauri_build::try_build(
        tauri_build::Attributes::new()
            .plugin("netflyplayer", netflyplayer)
            .plugin("android-installer", android_installer)
            .app_manifest(tauri_build::AppManifest::new().commands(&[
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
                "jvm_extract_url",
                // torrent + lecture
                "torrent_add",
                "torrent_stream_url",
                "mpv_play",
                "play_with_audio",
                "probe_audio_tracks",
            ])),
    )
    .expect("tauri-build failed");
}
