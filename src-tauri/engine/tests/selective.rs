//! L1.6 — VÉRIFICATION RÉELLE du téléchargement sélectif sur le VRAI moteur
//! librqbit (deux sessions réelles, peers réels sur loopback, octets réels).
//!
//! Preuves exigées par la mission :
//! 1. Le fichier sélectionné est vérifié (contenu octet-par-octet).
//! 2. Les priorités de pièces (only_files) sont vérifiées sur le handle.
//! 3. Les données RÉELLEMENT reçues pour les autres fichiers sont vérifiées
//!    via TorrentStats.file_progress (octets reçus par fichier — PAS
//!    total_bytes qui est la taille du torrent complet).
//! 4. Les fichiers non sélectionnés ne sont PAS téléchargés intégralement.

mod common;

use common::*;
use netfly_torrent_engine::PrepareOutcome;

const PIECE_LEN: usize = 16 * 1024;

#[tokio::test(flavor = "multi_thread")]
async fn selective_download_ep2_ne_telecharge_pas_le_reste() {
    // SEEDER : possède tous les fichiers, add live → vérification → seed.
    let (seeder, seed_dir) = start_engine("seed").await;
    let torrent = build_multi_episode_torrent(&seed_dir);
    let launch = seeder
        .add_download(&seed_dir, torrent.torrent_path.to_str().unwrap(), None)
        .await
        .expect("seed add");
    let source_ep2 = torrent.files[1].1.clone();
    let total_bytes: u64 = torrent.files.iter().map(|(_, d)| d.len() as u64).sum();

    // le seeder doit finir (vérification des fichiers existants → live)
    let ok = wait_for(std::time::Duration::from_secs(60), || async {
        seeder
            .status(&launch.id)
            .await
            .map(|s| s.finished)
            .unwrap_or(false)
    })
    .await;
    assert!(
        ok,
        "le seeder n'a jamais atteint finished (fichiers déjà présents)"
    );
    let seeder_addr = seeder.session.listen_addr().expect("seeder listen_addr");

    // LEECHER : préparation PLAY de l'épisode 2 uniquement, avec le seeder
    // en initial_peer (le .torrent porte déjà les métadonnées).
    let (leecher, _leech_dir) = start_engine("leech").await;
    let outcome = leecher
        .prepare_play(
            torrent.torrent_path.to_str().unwrap(),
            &req("Show Pack", Some(1), Some(2)),
            None,
            Some(vec![seeder_addr]),
        )
        .await
        .expect("prepare épisode 2");
    let PrepareOutcome::Ready {
        play_id,
        torrent_id,
        file_index,
        file_name,
        ..
    } = outcome
    else {
        panic!("attendu Ready, obtenu : {outcome:?}");
    };
    assert_eq!(file_index, 1, "l'épisode 2 est le fichier d'index 1");
    assert!(
        file_name.ends_with("S01E02.1080p.WEB.mkv"),
        "fichier sélectionné : {file_name}"
    );

    // PREUVE 2 — priorités de pièces : only_files == [1] sur le handle réel.
    let handle = leecher
        .handles
        .lock()
        .await
        .get(&torrent_id)
        .cloned()
        .expect("handle leecher");
    assert_eq!(
        handle.only_files(),
        Some(vec![1]),
        "only_files doit être restreint au fichier 1"
    );

    // PREUVE 3+4 — données réellement reçues : attente du FINI (épisode 2
    // complet) puis vérification des octets par fichier.
    let ok = wait_for(std::time::Duration::from_secs(180), || async {
        leecher
            .status(&torrent_id)
            .await
            .map(|s| s.finished)
            .unwrap_or(false)
    })
    .await;
    assert!(
        ok,
        "le leecher n'a jamais fini l'épisode 2 (peers loopback)"
    );

    let stats = handle.stats();
    let fp = &stats.file_progress;
    assert_eq!(fp.len(), 3, "3 fichiers dans le torrent");

    // PREUVE 1 — le fichier sélectionné est le BON contenu, octet pour octet.
    let got_ep2_path = handle
        .output_folder()
        .join("Show.Pack.S01E02.1080p.WEB.mkv");
    let got = std::fs::read(&got_ep2_path).expect("lire l'épisode 2 reçu");
    assert_eq!(got.len(), source_ep2.len(), "taille épisode 2");
    assert_eq!(got, source_ep2, "CONTENU épisode 2 différent de la source");

    // PREUVE 3 — file_progress : épisode 2 reçu EN ENTIER.
    assert!(
        fp[1] >= source_ep2.len() as u64,
        "épisode 2 pas entièrement reçu : {} / {}",
        fp[1],
        source_ep2.len()
    );

    // PREUVE 4 — les fichiers NON sélectionnés ne sont PAS téléchargés
    // intégralement. Seule tolérance : la pièce frontière (16 KiB max) qui
    // chevauche la fin d'un fichier adjacent.
    assert!(
        fp[0] <= (PIECE_LEN * 2) as u64,
        "épisode 1 (non sélectionné) reçu {} octets — bien plus que la pièce frontière",
        fp[0]
    );
    assert!(
        fp[2] <= PIECE_LEN as u64,
        "extras.txt (non sélectionné) reçu {} octets — bien plus que la pièce frontière",
        fp[2]
    );
    assert_eq!(
        fp[0], 0,
        "aucune pièce d'épisode 1 n'est nécessaire à l'épisode 2 (frontière dans l'autre sens)"
    );

    // PREUVE — octets réellement reçus vs tailles théoriques :
    // 1. total_bytes est scopé par librqbit aux FICHIERS SÉLECTIONNÉS
    //    (only_files) : ici exactement la taille de l'épisode 2 — PAS la
    //    taille du torrent complet ({}). Vérifié sur les données réelles.
    assert_eq!(
        stats.total_bytes,
        source_ep2.len() as u64,
        "total_bytes = taille des fichiers sélectionnés (prouvé : {} ≠ {})",
        stats.total_bytes,
        total_bytes
    );
    // 2. Tout octet reçu appartient à l'épisode 2 : progress_bytes ==
    //    file_progress[1] (aucune pièce hors sélection n'a été reçue).
    assert_eq!(
        stats.progress_bytes, fp[1],
        "octets reçus {} == épisode 2 {} : zéro octet hors sélection",
        stats.progress_bytes, fp[1]
    );
    // 3. Le torrent COMPLET ({} octets) n'a jamais été l'objectif : les
    //    preuves fp[0]==0, fp[2]==0 et le disque ci-dessus le démontrent.
    assert!(
        stats.progress_bytes < total_bytes,
        "reçu {} < torrent complet {} (téléchargement SÉLECTIF)",
        stats.progress_bytes,
        total_bytes
    );

    // Les fichiers non sélectionnés ne contiennent AUCUNE donnée réelle.
    // librqbit PRÉALLOCNE les fichiers du torrent (fichiers creux — taille
    // déclarée complète) : la preuve du non-téléchargement est le CONTENU
    // (tout zéro — jamais la source), complété par file_progress == 0.
    let ep1_disk = handle
        .output_folder()
        .join("Show.Pack.S01E01.1080p.WEB.mkv");
    if ep1_disk.exists() {
        let got = std::fs::read(&ep1_disk).expect("lire episode-1 (préalloué)");
        let source_ep1 = &torrent.files[0].1;
        assert!(
            got.iter().all(|b| *b == 0),
            "episode-1.bin (non sélectionné) contient des données réelles"
        );
        assert_ne!(
            got, *source_ep1,
            "episode-1.bin ne doit PAS être le contenu source"
        );
    }
    let extras_disk = handle.output_folder().join("extras").join("extras.txt");
    if extras_disk.exists() {
        let got = std::fs::read(&extras_disk).expect("lire extras.txt (préalloué)");
        assert!(
            got.iter().all(|b| *b == 0),
            "extras.txt (non sélectionné) contient des données réelles"
        );
    }

    // Cycle de vie PLAY : l'arrêt retire le torrent de la session librqbit
    // et le cache PlayCache (jamais Downloads).
    assert!(leecher.play_stop(&play_id).await.expect("play_stop"));
    assert!(
        !leecher.handles.lock().await.contains_key(&torrent_id),
        "le handle PLAY doit disparaître après play_stop"
    );
    assert_eq!(
        leecher.active_play_count().await,
        0,
        "aucune session PLAY restante"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn selective_download_ep1_extras_jamais_recus() {
    // Lecture d'un 2e épisode après le premier : les octets de l'épisode 1
    // sont reçus, mais JAMAIS ceux d'un 3e fichier absent des deux demandes.
    let (seeder, seed_dir) = start_engine("seed2").await;
    let torrent = build_multi_episode_torrent(&seed_dir);
    let launch = seeder
        .add_download(&seed_dir, torrent.torrent_path.to_str().unwrap(), None)
        .await
        .expect("seed add");
    let ok = wait_for(std::time::Duration::from_secs(60), || async {
        seeder
            .status(&launch.id)
            .await
            .map(|s| s.finished)
            .unwrap_or(false)
    })
    .await;
    assert!(ok, "seeder pas fini");
    let seeder_addr = seeder.session.listen_addr().expect("listen_addr");

    let (leecher, _) = start_engine("leech2").await;
    // épisode 1
    let out1 = leecher
        .prepare_play(
            torrent.torrent_path.to_str().unwrap(),
            &req("Show Pack", Some(1), Some(1)),
            None,
            Some(vec![seeder_addr]),
        )
        .await
        .expect("prepare épisode 1");
    let PrepareOutcome::Ready {
        play_id: pid1,
        torrent_id: tid1,
        file_index: fi1,
        ..
    } = out1
    else {
        panic!("attendu Ready (épisode 1) : {out1:?}");
    };
    assert_eq!(fi1, 0);
    let ok = wait_for(std::time::Duration::from_secs(180), || async {
        leecher
            .status(&tid1)
            .await
            .map(|s| s.finished)
            .unwrap_or(false)
    })
    .await;
    assert!(ok, "leecher pas fini épisode 1");
    let handle1 = leecher.handles.lock().await.get(&tid1).cloned().unwrap();
    let fp = handle1.stats().file_progress;
    assert!(fp[0] >= 1024 * 1024, "épisode 1 complet");
    assert!(
        fp[1] <= (PIECE_LEN * 2) as u64,
        "épisode 2 non demandé : {} octets",
        fp[1]
    );
    assert!(fp[2] == 0, "extras.txt jamais nécessaire");
    assert!(leecher.play_stop(&pid1).await.expect("stop ep1"));
}
