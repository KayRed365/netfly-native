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
//!      qui couvre la fenêtre main ET l'origine https://netfly.netflyapp.workers.dev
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
                "torrent_preview",
                "torrent_prepare",
                "torrent_play_heartbeat",
                "torrent_play_stop",
                "torrent_stream_url",
                "torrent_files",
                "torrent_update_files",
                // P5.11 (7df5455) + P5.12 : statut/pause/reprise étaient
                // enregistrés dans invoke_handler (1a5ca84) mais ABSENTS
                // d'ICI → allow-torrent-status/pause/resume n'existait pas →
                // la page Téléchargements aurait été rejetée à l'invocation
                // (« not allowed ») même une fois le build vert.
                "torrent_status",
                "torrent_pause",
                "torrent_resume",
                "mpv_play",
                "play_with_audio",
                "probe_audio_tracks",
                // P5.10 B-2 : téléchargements app-only. Les commandes existaient
                // côté Rust (invoke_handler) ET côté capabilities/default.json
                // mais étaient ABSENTES de CE manifeste : tauri-build ne
                // générait PAS allow-downloads-list / allow-downloads-delete /
                // allow-download-start / allow-download-status → capability
                // invalide (« unknown permission ») → build-apk #286/#287
                // rouge le 28/12.
                "downloads_list",
                "downloads_delete",
                "download_start",
                "download_status",
                // P5.12 : pause/reprise réelle des téléchargements HTTP/HLS
                // (fichier partiel conservé ; reprise Range / par segments).
                "download_pause",
                "download_resume",
                // P5.11 (af1be98) + P5.12 : download_hls_start (P0-4) était
                // implémenté et enregistré mais ABSENT d'ICI ET de
                // capabilities/default.json → c'est littéralement le
                // « téléchargement HLS refusé par le shell natif » constaté.
                "download_hls_start",
                // P5.7 (9186930) : purge_cache était enregistré dans
                // invoke_handler mais absent d'ICI → « Vider le cache » depuis
                // la PWA distante était rejeté à l'invocation (bug latent
                // découvert le 28/12 en corrigeant B-2).
                "purge_cache",
            ])),
    )
    .expect("tauri-build failed");
}
