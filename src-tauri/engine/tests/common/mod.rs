//! Helpers partagés des tests d'intégration (VRAI librqbit, VRAI réseau
//! loopback — aucune simulation).
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use librqbit_sha1_wrapper::{ISha1, Sha1};
use netfly_torrent_engine::{Engine, PlayRequest};

/// Bencode — encodage minimal (tests uniquement).
pub fn benc_int(i: i64) -> Vec<u8> {
    format!("i{i}e").into_bytes()
}

pub fn benc_bytes(s: &[u8]) -> Vec<u8> {
    let mut out = format!("{}:", s.len()).into_bytes();
    out.extend_from_slice(s);
    out
}

pub fn benc_list(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"l".to_vec();
    for it in items {
        out.extend_from_slice(it);
    }
    out.extend_from_slice(b"e");
    out
}

/// paires déjà triées par clé (exigence bencode canonique).
pub fn benc_dict(pairs: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"d".to_vec();
    for (k, v) in pairs {
        out.extend_from_slice(&benc_bytes(k));
        out.extend_from_slice(v);
    }
    out.extend_from_slice(b"e");
    out
}

/// Contenu DÉTERMINISTE (aucun RNG) : byte i dérivé de i.
pub fn gen_content(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| {
            let x = (i as u64).wrapping_mul(0x9E3779B97F4A7C15) >> 24;
            x as u8
        })
        .collect()
}

pub struct TestTorrent {
    pub torrent_path: PathBuf,
    pub files: Vec<(Vec<String>, Vec<u8>)>, // (path segments, contenu)
    pub name: String,
}

/// Construit un .torrent multi-fichiers (2 épisodes + annexes) et écrit son
/// arborescence de contenu dans `content_dir` (pour le seeder).
pub fn build_multi_episode_torrent(content_dir: &Path) -> TestTorrent {
    let piece_len: usize = 16 * 1024;
    let name = "Show Pack S01".to_string();
    let files: Vec<(Vec<String>, Vec<u8>)> = vec![
        (
            vec!["Show.Pack.S01E01.1080p.WEB.mkv".into()],
            gen_content(1024 * 1024),
        ), // 1 MiB
        (
            vec!["Show.Pack.S01E02.1080p.WEB.mkv".into()],
            gen_content(2 * 1024 * 1024),
        ), // 2 MiB
        (
            vec!["extras".into(), "extras.txt".into()],
            gen_content(8 * 1024),
        ), // 8 KiB
    ];

    // concat des données + hash des pièces
    let mut all: Vec<u8> = Vec::new();
    for (_, data) in &files {
        all.extend_from_slice(data);
    }
    let mut pieces = Vec::new();
    for chunk in all.chunks(piece_len) {
        let mut h = Sha1::new();
        h.update(chunk);
        pieces.extend_from_slice(&h.finish());
    }

    let file_dicts: Vec<Vec<u8>> = files
        .iter()
        .map(|(path, data)| {
            benc_dict(&[
                (b"length".to_vec(), benc_int(data.len() as i64)),
                (
                    b"path".to_vec(),
                    benc_list(
                        &path
                            .iter()
                            .map(|p| benc_bytes(p.as_bytes()))
                            .collect::<Vec<_>>(),
                    ),
                ),
            ])
        })
        .collect();

    let info = benc_dict(&[
        (b"files".to_vec(), benc_list(&file_dicts)),
        (b"name".to_vec(), benc_bytes(name.as_bytes())),
        (b"piece length".to_vec(), benc_int(piece_len as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);

    let torrent = benc_dict(&[
        // tracker inatteignable volontairement : les tests pilotent les peers
        // via initial_peers (aucun réseau sortant requis).
        (
            b"announce".to_vec(),
            benc_bytes(b"http://127.0.0.1:1/announce"),
        ),
        (b"info".to_vec(), info),
    ]);

    let torrent_path = content_dir.join("show-pack-s01.torrent");
    let mut f = std::fs::File::create(&torrent_path).expect("create torrent file");
    f.write_all(&torrent).expect("write torrent");

    // arborescence du SEEDER : le moteur de test démarre sur
    // <dir>/Downloads — le subfolder par défaut de librqbit pour un torrent
    // multi-fichiers est le nom du torrent.
    for (path, data) in &files {
        let mut p = content_dir.join("Downloads").join(&name).to_path_buf();
        for seg in path {
            p = p.join(seg);
        }
        std::fs::create_dir_all(p.parent().unwrap()).expect("mkdir");
        std::fs::write(&p, data).expect("write content");
    }

    TestTorrent {
        torrent_path,
        files,
        name,
    }
}

/// Répertoire de test unique.
pub fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "netfly-l11-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).expect("mkdir temp");
    d
}

/// Démarre un moteur sur des répertoires temporaires.
pub async fn start_engine(tag: &str) -> (Arc<Engine>, PathBuf) {
    let data = temp_dir(tag);
    let engine = Engine::start(&data.join("Downloads"), &data.join("PlayCache"))
        .await
        .expect("engine start");
    (engine, data)
}

pub fn req(title: &str, season: Option<u32>, episode: Option<u32>) -> PlayRequest {
    PlayRequest {
        title: title.to_string(),
        season,
        episode,
    }
}

/// Attend qu'une condition (async) soit vraie (polling 250 ms).
pub async fn wait_for<F, Fut>(timeout: std::time::Duration, mut cond: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if cond().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}
