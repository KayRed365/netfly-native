//! Tests d'intégration lifecycle — L1.1 (isolation PLAY/DOWNLOAD),
//! L1.4 (nettoyage des sessions), L1.5 (suppression fiable),
//! L1.7 (cycle de vie, heartbeat, reaper, retries).
//!
//! Tous ces tests exécutent le VRAI moteur librqbit (pas de shim).

mod common;

use common::*;
use netfly_torrent_engine::PrepareOutcome;

/// Torrent à 1 épisode pour les tests de conflit/cycle de vie.
fn build_single_torrent(dir: &std::path::Path) -> std::path::PathBuf {
    let piece_len: usize = 16 * 1024;
    let data = gen_content(256 * 1024);
    let name = "Solo Show S01";
    let mut pieces = Vec::new();
    for chunk in data.chunks(piece_len) {
        use librqbit_sha1_wrapper::{ISha1, Sha1};
        let mut h = Sha1::new();
        h.update(chunk);
        pieces.extend_from_slice(&h.finish());
    }
    let file_dict = benc_dict(&[
        (b"length".to_vec(), benc_int(data.len() as i64)),
        (
            b"path".to_vec(),
            benc_list(&[benc_bytes(b"Solo.Show.S01E01.mkv")]),
        ),
    ]);
    let info = benc_dict(&[
        (b"files".to_vec(), benc_list(&[file_dict])),
        (b"name".to_vec(), benc_bytes(name.as_bytes())),
        (b"piece length".to_vec(), benc_int(piece_len as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);
    let torrent = benc_dict(&[
        (
            b"announce".to_vec(),
            benc_bytes(b"http://127.0.0.1:1/announce"),
        ),
        (b"info".to_vec(), info),
    ]);
    let path = dir.join("solo-show.torrent");
    std::fs::write(&path, &torrent).expect("write torrent");
    path
}

/* ------------------------------------------------------------------ */
/* L1.1 — collisions PLAY/DOWNLOAD explicites, dans les DEUX sens       */
/* ------------------------------------------------------------------ */

#[tokio::test(flavor = "multi_thread")]
async fn l11_play_refuse_si_torrent_en_telechargement_permanent() {
    let (engine, dir) = start_engine("l11a").await;
    let src = build_single_torrent(&dir);

    // 1. téléchargement PERMANENT
    let dl = engine
        .add_download(&dir, src.to_str().unwrap(), None)
        .await
        .expect("add download");
    assert!(!dl.already_managed);

    // 2. tentative PLAY du même torrent → Conflict{owner:"download"},
    //    JAMAIS une modification de la session existante.
    let outcome = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare renvoie un outcome structuré");
    match outcome {
        PrepareOutcome::Conflict { owner, message } => {
            assert_eq!(owner, "download");
            assert!(message.contains("PLAY_CONFLICT_DOWNLOAD"), "{message}");
            assert!(
                message.contains(&dl.id),
                "l'erreur identifie le torrent : {message}"
            );
        }
        other => panic!("attendu Conflict, obtenu : {other:?}"),
    }

    // Le téléchargement permanent est INTACT : toujours dans la session,
    // toujours dans le registre.
    assert!(
        engine.handles.lock().await.contains_key(&dl.id),
        "le download doit rester actif"
    );
    let entries = engine.list_downloads(&dir);
    assert!(entries
        .iter()
        .any(|e| e.path == format!("torrent:{}", dl.id)));
}

#[tokio::test(flavor = "multi_thread")]
async fn l11_download_refuse_si_torrent_en_lecture_play() {
    let (engine, dir) = start_engine("l11b").await;
    let src = build_single_torrent(&dir);

    // 1. session PLAY active
    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare play");
    let PrepareOutcome::Ready {
        play_id,
        torrent_id,
        ..
    } = out
    else {
        panic!("attendu Ready : {out:?}");
    };

    // 2. tentative de téléchargement PERMANENT du même torrent → erreur
    //    explicite identifiant la session PLAY propriétaire.
    let err = engine
        .add_download(&dir, src.to_str().unwrap(), None)
        .await
        .expect_err("add_download doit refuser");
    assert!(err.contains("DOWNLOAD_CONFLICT_PLAY"), "{err}");
    assert!(
        err.contains(&play_id),
        "le play_id propriétaire est identifié : {err}"
    );

    // La session PLAY est INTACTE.
    assert!(engine.play_session(&play_id).await.is_some());
    assert!(engine.handles.lock().await.contains_key(&torrent_id));
}

#[tokio::test(flavor = "multi_thread")]
async fn l11_update_files_et_pause_resume_refuses_sur_session_play() {
    let (engine, dir) = start_engine("l11c").await;
    let src = build_single_torrent(&dir);
    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare");
    let PrepareOutcome::Ready {
        play_id,
        torrent_id,
        ..
    } = out
    else {
        panic!("attendu Ready");
    };

    // torrent_update_files sur une session PLAY → REFUS explicite (L1.1 :
    // une lecture PLAY ne modifie un torrent que par ses propres commandes).
    let err = engine
        .update_files(&torrent_id, vec![0])
        .await
        .expect_err("update_files refusé");
    assert!(err.contains("PLAY_OWNED"), "{err}");
    assert!(err.contains(&play_id), "{err}");

    // pause/resume des téléchargements PERMANENTS → REFUS sur PLAY.
    let err = engine
        .pause(&dir, &torrent_id)
        .await
        .expect_err("pause refusée");
    assert!(err.contains("PLAY_OWNED"), "{err}");
    let err = engine
        .resume(&dir, &torrent_id)
        .await
        .expect_err("resume refusé");
    assert!(err.contains("PLAY_OWNED"), "{err}");

    // Lecture seule toujours permise (files/status).
    assert_eq!(engine.files(&torrent_id).await.expect("files").len(), 1);
    assert!(engine.status(&torrent_id).await.is_some());

    // Et la session PLAY reste arrêtable par SON propriétaire.
    assert!(engine.play_stop(&play_id).await.expect("stop"));
}

/* ------------------------------------------------------------------ */
/* L1.4 — chaque étape qui échoue laisse ZÉRO session orpheline         */
/* ------------------------------------------------------------------ */

#[tokio::test(flavor = "multi_thread")]
async fn l14_source_invalide_aucune_session_creee() {
    let (engine, dir) = start_engine("l14a").await;
    // source vide / chemin inexistant → erreur AVANT toute création.
    for bad in ["", "/nonexistent/path.torrent"] {
        let err = engine
            .prepare_play(bad, &req("X", None, None), None, None)
            .await
            .expect_err("source invalide refusée");
        assert!(err.starts_with("PLAY_ERROR_INVALID_SOURCE"), "{err}");
    }
    assert_eq!(engine.active_play_count().await, 0);
    // aucun torrent dans la session librqbit
    engine
        .session
        .with_torrents(|t| assert_eq!(t.count(), 0, "session librqbit polluée"));
    drop(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn l14_selection_manuelle_invalide_nettoie_le_torrent() {
    let (engine, dir) = start_engine("l14b").await;
    let src = build_single_torrent(&dir);
    // index 99 : hors bornes → NotFound(candidates) + nettoyage du torrent paused
    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", None, None),
            Some(99),
            None,
        )
        .await
        .expect("outcome structuré");
    let PrepareOutcome::NotFound { message, .. } = out else {
        panic!("attendu NotFound : {out:?}");
    };
    assert!(
        message.contains("PLAY_ERROR_INVALID_FILE_INDEX"),
        "{message}"
    );
    // L1.4 : la tentative PLAY n'a PAS laissé de torrent dans la session.
    assert_eq!(engine.active_play_count().await, 0);
    engine.session.with_torrents(|t| {
        assert_eq!(
            t.count(),
            0,
            "le torrent paused de la tentative doit être supprimé"
        )
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn l14_ambiguous_et_notfound_nettoient_la_tentative() {
    // Ambiguous : deux fichiers du même épisode.
    let (engine, dir) = start_engine("l14c").await;
    let piece_len: usize = 16 * 1024;
    let data = gen_content(64 * 1024);
    use librqbit_sha1_wrapper::{ISha1, Sha1};
    let mut pieces = Vec::new();
    for chunk in data.chunks(piece_len) {
        let mut h = Sha1::new();
        h.update(chunk);
        pieces.extend_from_slice(&h.finish());
    }
    let mk = |p: &str| {
        benc_dict(&[
            (b"length".to_vec(), benc_int(data.len() as i64)),
            (b"path".to_vec(), benc_list(&[benc_bytes(p.as_bytes())])),
        ])
    };
    let info = benc_dict(&[
        (
            b"files".to_vec(),
            benc_list(&[
                mk("Duo.Show.S01E01.GRP-A.mkv"),
                mk("Duo.Show.S01E01.GRP-B.mkv"),
            ]),
        ),
        (b"name".to_vec(), benc_bytes(b"Duo Show S01")),
        (b"piece length".to_vec(), benc_int(piece_len as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);
    let torrent = benc_dict(&[
        (
            b"announce".to_vec(),
            benc_bytes(b"http://127.0.0.1:1/announce"),
        ),
        (b"info".to_vec(), info),
    ]);
    let src = dir.join("duo.torrent");
    std::fs::write(&src, &torrent).unwrap();

    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Duo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("outcome");
    let PrepareOutcome::Ambiguous {
        candidates,
        message,
    } = out
    else {
        panic!("attendu Ambiguous : {out:?}");
    };
    assert_eq!(
        candidates.len(),
        2,
        "les DEUX candidats sont exposés (L1.2)"
    );
    assert!(
        message.contains("PLAY_ERROR_AMBIGUOUS_EPISODE"),
        "{message}"
    );
    engine
        .session
        .with_torrents(|t| assert_eq!(t.count(), 0, "tentative Ambiguous nettoyée (L1.4)"));
}

/* ------------------------------------------------------------------ */
/* L1.7 — cycle de vie : retry idempotent, heartbeat, reaper,           */
/* instance périmée inoffensive                                         */
/* ------------------------------------------------------------------ */

#[tokio::test(flavor = "multi_thread")]
async fn l17_retry_prepare_ne_cree_pas_de_doublon() {
    let (engine, dir) = start_engine("l17a").await;
    let src = build_single_torrent(&dir);
    let out1 = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare 1");
    let PrepareOutcome::Ready {
        play_id: p1,
        torrent_id: t1,
        ..
    } = out1
    else {
        panic!("attendu Ready");
    };
    // Retry immédiat (le lecteur re-tente) → MÊME session, pas de doublon.
    let out2 = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare 2 (retry)");
    let PrepareOutcome::Ready {
        play_id: p2,
        torrent_id: t2,
        already_active,
        ..
    } = out2
    else {
        panic!("attendu Ready");
    };
    assert_eq!(p1, p2, "même play_id (idempotent)");
    assert_eq!(t1, t2, "même torrent");
    assert!(already_active, "already_active=true sur un retry");
    engine
        .session
        .with_torrents(|t| assert_eq!(t.count(), 1, "UN SEUL torrent dans la session librqbit"));
    // Et le changement de fichier d'une session PLAY qui nous appartient
    // est permis (sélection manuelle d'un pack) : file_index identique ici.
    assert!(engine.play_stop(&p1).await.expect("stop"));
}

#[tokio::test(flavor = "multi_thread")]
async fn l17_concurrent_prepare_same_infohash_is_idempotent() {
    let (engine, dir) = start_engine("l17-concurrent-prepare").await;
    let src = build_single_torrent(&dir);
    let source_a = src.to_string_lossy().to_string();
    let source_b = source_a.clone();
    let engine_a = engine.clone();
    let engine_b = engine.clone();
    let request_a = req("Solo Show", Some(1), Some(1));
    let request_b = req("Solo Show", Some(1), Some(1));

    // Simule deux callbacks natifs qui arrivent presque simultanément
    // (ex. rechargement WebView alors que le premier invoke est encore actif).
    let (out_a, out_b) = tokio::join!(
        async move {
            engine_a
                .prepare_play(&source_a, &request_a, None, None)
                .await
                .expect("prepare A")
        },
        async move {
            engine_b
                .prepare_play(&source_b, &request_b, None, None)
                .await
                .expect("prepare B")
        }
    );

    let (play_a, torrent_a) = match out_a {
        PrepareOutcome::Ready { play_id, torrent_id, .. } => (play_id, torrent_id),
        other => panic!("A: attendu Ready, obtenu {other:?}"),
    };
    let (play_b, torrent_b) = match out_b {
        PrepareOutcome::Ready { play_id, torrent_id, .. } => (play_id, torrent_id),
        other => panic!("B: attendu Ready, obtenu {other:?}"),
    };
    assert_eq!(play_a, play_b, "les deux appels doivent partager le même play_id");
    assert_eq!(torrent_a, torrent_b, "les deux appels doivent partager le même torrent");
    engine
        .session
        .with_torrents(|t| assert_eq!(t.count(), 1, "un seul torrent dans librqbit"));
    assert!(engine.play_stop(&play_a).await.expect("stop"));
}

#[tokio::test(flavor = "multi_thread")]
async fn l17_heartbeat_prolonge_et_reaper_tue_apres_timeout() {
    let (engine, dir) = start_engine("l17b").await;
    let src = build_single_torrent(&dir);
    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare");
    let PrepareOutcome::Ready {
        play_id,
        torrent_id,
        ..
    } = out
    else {
        panic!("attendu Ready");
    };

    // 1. lecteur « temporairement inactif » (< timeout) : le reaper NE fait rien.
    let stopped = engine.reap_once(netfly_torrent_engine::now_ms()).await;
    assert!(
        stopped.is_empty(),
        "inactivité courte ne doit PAS être arrêtée"
    );
    assert!(
        engine.play_session(&play_id).await.is_some(),
        "session vivante"
    );
    assert!(
        engine.handles.lock().await.contains_key(&torrent_id),
        "torrent toujours actif"
    );

    // 2. buffering long : le lecteur émet ses heartbeats à chaque échéance
    //    (le moteur horodate avec now_ms réel) → la session reste vivante.
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        engine.play_heartbeat(&play_id).await.expect("heartbeat");
        let stopped = engine.reap_once(netfly_torrent_engine::now_ms()).await;
        assert!(
            stopped.is_empty(),
            "heartbeat protège la session (buffering)"
        );
    }
    assert!(engine.play_session(&play_id).await.is_some());

    // 3. lecteur CRASHÉ sans unmount : plus aucun heartbeat → le reaper
    //    arrête la session après PLAY_IDLE_TIMEOUT_MS (3 min) même si le
    //    torrent télécharge encore.
    let stopped = engine
        .reap_once(
            netfly_torrent_engine::now_ms() + netfly_torrent_engine::PLAY_IDLE_TIMEOUT_MS + 1_000,
        )
        .await;
    assert_eq!(
        stopped,
        vec![play_id.clone()],
        "session orpheline arrêtée par le reaper"
    );
    assert!(engine.play_session(&play_id).await.is_none());
    assert!(
        !engine.handles.lock().await.contains_key(&torrent_id),
        "le torrent PLAY est retiré de la session"
    );
    engine
        .session
        .with_torrents(|ts| assert_eq!(ts.count(), 0, "librqbit ne garde plus le torrent PLAY"));
}

#[tokio::test(flavor = "multi_thread")]
async fn l17_ancienne_instance_ne_peut_pas_tuer_la_nouvelle_session() {
    let (engine, dir) = start_engine("l17c").await;
    let src = build_single_torrent(&dir);
    // Ancienne instance : session A puis crash sans stop.
    let out_a = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare A");
    let PrepareOutcome::Ready { play_id: pid_a, .. } = out_a else {
        panic!("attendu Ready")
    };
    // L'ancienne instance est détruite APRÈS qu'une nouvelle session existe :
    // en réalité un nouveau prepare sur le même torrent réutilise la session
    // (même info-hash) — le danger est une instance qui référence un play_id
    // déjà remplacé. play_stop sur un id inconnu → Ok(false), aucun effet.
    assert!(
        !engine
            .play_stop("play-inconnu-0000")
            .await
            .expect("stop inconnu"),
        "stop d'un play_id inconnu = no-op"
    );
    // Le double stop de la MÊME session : le second est un no-op sûr.
    assert!(engine.play_stop(&pid_a).await.expect("stop A"));
    assert!(
        !engine.play_stop(&pid_a).await.expect("stop A bis"),
        "double stop = no-op"
    );
    // Et la session librqbit n'a plus rien.
    engine.session.with_torrents(|t| assert_eq!(t.count(), 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn l17_borne_de_sessions_play_simultanees() {
    let (engine, dir) = start_engine("l17d").await;
    // MAX_ACTIVE_PLAYS sessions distinctes → la suivante est refusée.
    let mut paths = Vec::new();
    for i in 0..netfly_torrent_engine::MAX_ACTIVE_PLAYS {
        let src = dir.join(format!("multi-{i}.torrent"));
        std::fs::write(&src, &single_torrent_bytes(&format!("Show {i}"))).unwrap();
        let out = engine
            .prepare_play(
                src.to_str().unwrap(),
                &req(&format!("Show {i}"), Some(1), Some(1)),
                None,
                None,
            )
            .await
            .expect("prepare i");
        match out {
            PrepareOutcome::Ready { .. } => {}
            other => panic!("attendu Ready : {other:?}"),
        }
        paths.push(src);
    }
    // UN de plus → refus explicite.
    let src = dir.join("overflow.torrent");
    std::fs::write(&src, &single_torrent_bytes("Show Overflow")).unwrap();
    let err = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Show Overflow", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect_err("trop de sessions PLAY");
    assert!(err.contains("PLAY_ERROR_TOO_MANY_SESSIONS"), "{err}");
}

/// bytes d'un .torrent à 1 fichier de nom donné (helpers des bornes).
fn single_torrent_bytes(name: &str) -> Vec<u8> {
    let piece_len: usize = 16 * 1024;
    let data = gen_content(64 * 1024);
    use librqbit_sha1_wrapper::{ISha1, Sha1};
    let mut pieces = Vec::new();
    for chunk in data.chunks(piece_len) {
        let mut h = Sha1::new();
        h.update(chunk);
        pieces.extend_from_slice(&h.finish());
    }
    let file_dict = benc_dict(&[
        (b"length".to_vec(), benc_int(data.len() as i64)),
        (
            b"path".to_vec(),
            benc_list(&[benc_bytes(format!("{name}.S01E01.mkv").as_bytes())]),
        ),
    ]);
    let info = benc_dict(&[
        (b"files".to_vec(), benc_list(&[file_dict])),
        (
            b"name".to_vec(),
            benc_bytes(format!("{name} S01").as_bytes()),
        ),
        (b"piece length".to_vec(), benc_int(piece_len as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);
    benc_dict(&[
        (
            b"announce".to_vec(),
            benc_bytes(b"http://127.0.0.1:1/announce"),
        ),
        (b"info".to_vec(), info),
    ])
}

/* ------------------------------------------------------------------ */
/* L1.5 — suppression FIABLE (arrêt réel vérifié AVANT retrait JSON)    */
/* ------------------------------------------------------------------ */

#[tokio::test(flavor = "multi_thread")]
async fn l15_delete_download_arrete_reellement_et_conserve_fichiers() {
    let (engine, dir) = start_engine("l15a").await;
    let src = build_single_torrent(&dir);
    let dl = engine
        .add_download(&dir, src.to_str().unwrap(), None)
        .await
        .expect("add");
    let id_num: usize = dl.id.parse().expect("id numérique");

    // Fichier écrit par le téléchargement (simulé : le torrent est en
    // recherche de peers hors ligne, on écrit dans SON dossier de sortie).
    let out_dir = engine
        .handles
        .lock()
        .await
        .get(&dl.id)
        .unwrap()
        .output_folder()
        .to_path_buf();
    std::fs::create_dir_all(&out_dir).unwrap();
    let data_file = out_dir.join("Solo.Show.S01E01.mkv");
    std::fs::write(&data_file, b"contenu deja telecharge").unwrap();

    // La commande de PRODUCTION (moteur appelé par torrent.rs::downloads_delete) :
    let ok = engine
        .delete_download(&dir, &format!("torrent:{}", dl.id))
        .await
        .expect("delete doit réussir");
    assert!(ok);

    // PREUVE d'arrêt réel : librqbit ne connaît PLUS ce torrent.
    assert!(
        engine
            .session
            .get(librqbit::api::TorrentIdOrHash::Id(id_num))
            .is_none(),
        "le torrent doit être retiré de la session librqbit (pas seulement du JSON)"
    );
    assert!(!engine.handles.lock().await.contains_key(&dl.id));
    // PREUVE de conservation des fichiers : le fichier téléchargé existe toujours.
    assert!(
        data_file.exists(),
        "les fichiers téléchargés sont conservés (retrait de session uniquement)"
    );
    // PREUVE registre : l'entrée JSON a disparu de la liste.
    let entries = engine.list_downloads(&dir);
    assert!(
        !entries
            .iter()
            .any(|e| e.path == format!("torrent:{}", dl.id)),
        "l'entrée torrent doit disparaître de la liste"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn l15_delete_sans_session_active_retire_le_json_seulement() {
    let (engine, dir) = start_engine("l15b").await;
    // Entrée JSON sans session (moteur redémarré) : suppression directe.
    netfly_write_fake_entry(&dir, "42", "Fantôme");
    let ok = engine
        .delete_download(&dir, "torrent:42")
        .await
        .expect("delete json-only");
    assert!(ok);
    let entries = engine.list_downloads(&dir);
    assert!(!entries.iter().any(|e| e.path == "torrent:42"));
}

#[tokio::test(flavor = "multi_thread")]
async fn l15_delete_refuse_sur_session_play() {
    let (engine, dir) = start_engine("l15c").await;
    let src = build_single_torrent(&dir);
    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", Some(1), Some(1)),
            None,
            None,
        )
        .await
        .expect("prepare");
    let PrepareOutcome::Ready {
        play_id,
        torrent_id,
        ..
    } = out
    else {
        panic!("attendu Ready")
    };
    let err = engine
        .delete_download(&dir, &format!("torrent:{torrent_id}"))
        .await
        .expect_err("delete d'une session PLAY refusé");
    assert!(err.contains("PLAY_OWNED"), "{err}");
    // La session PLAY survit.
    assert!(engine.play_session(&play_id).await.is_some());
    assert!(engine.play_stop(&play_id).await.expect("stop"));
}

/// Écrit une entrée factice dans my-torrents.json (helper JSON-only).
fn netfly_write_fake_entry(data_dir: &std::path::Path, id: &str, title: &str) {
    let path = data_dir.join("my-torrents.json");
    let mut map: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    map.insert(
        id.to_string(),
        serde_json::json!({"id": id, "title": title, "magnet": "magnet:?xt=urn:btih:0000000000000000000000000000000000000000", "added_ms": 0, "status": "downloading", "progress": 0.0}),
    );
    std::fs::write(&path, serde_json::to_string_pretty(&map).unwrap()).unwrap();
}

/* ------------------------------------------------------------------ */
/* L1.2 — sélection manuelle stricte (validation d'index côté moteur)   */
/* ------------------------------------------------------------------ */

#[tokio::test(flavor = "multi_thread")]
async fn l12_selection_manuelle_active_le_fichier_choisi() {
    let (engine, dir) = start_engine("l12a").await;
    let src = build_single_torrent(&dir);
    let out = engine
        .prepare_play(
            src.to_str().unwrap(),
            &req("Solo Show", None, None),
            Some(0),
            None,
        )
        .await
        .expect("préparation manuelle index 0");
    let PrepareOutcome::Ready {
        torrent_id,
        file_index,
        file_name,
        play_id,
        ..
    } = out
    else {
        panic!("attendu Ready : {out:?}");
    };
    assert_eq!(file_index, 0);
    assert!(file_name.contains("S01E01"), "{file_name}");
    // PREUVE L1.2 : only_files actif sur le handle réel du fichier choisi.
    let handle = engine
        .handles
        .lock()
        .await
        .get(&torrent_id)
        .cloned()
        .expect("handle");
    assert_eq!(
        handle.only_files(),
        Some(vec![0]),
        "sélection manuelle appliquée"
    );
    let sess = engine.play_session(&play_id).await.expect("session");
    assert_eq!(sess.file_index, 0);
    assert!(engine.play_stop(&play_id).await.expect("stop"));
}


#[tokio::test(flavor = "multi_thread")]
async fn preview_ne_demarre_pas_de_download_permanent() {
    let (engine, dir) = start_engine("preview-safe").await;
    let src = build_single_torrent(&dir);
    let preview = engine
        .preview_files(src.to_str().unwrap(), Some("Solo Show"), Some(1), Some(1))
        .await
        .expect("preview metadata");
    assert_eq!(preview.recommended_index, Some(0));
    assert_eq!(preview.files.len(), 1);
    assert!(engine.handles.lock().await.is_empty(), "preview ne doit pas enregistrer un handle permanent");
    assert!(
        engine.list_downloads(&dir).is_empty(),
        "preview ne doit pas créer une entrée Téléchargements"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn permanent_download_pause_resume_sont_operationnels() {
    let (engine, dir) = start_engine("download-pause-resume").await;
    let src = build_single_torrent(&dir);
    let download = engine
        .add_download(&dir, src.to_str().unwrap(), Some(vec![0]))
        .await
        .expect("add permanent download");
    assert!(engine.pause(&dir, &download.id).await.expect("pause download"));
    let paused = engine.status(&download.id).await.expect("status after pause");
    assert!(paused.paused, "le statut doit confirmer la pause immédiatement");
    assert_eq!(paused.state, "paused");

    assert!(engine.resume(&dir, &download.id).await.expect("resume download"));
    let resumed = engine.status(&download.id).await.expect("status after resume");
    assert!(!resumed.paused, "le statut doit confirmer la reprise immédiatement");
    assert_ne!(resumed.state, "paused");
}
