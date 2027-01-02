//! Host-side BitTorrent fixture for Android ExoPlayer instrumentation.
//! Runs a real librqbit seeder + leecher and publishes only the resulting
//! local Range URL. The Android test then decodes this torrent-backed stream.
use librqbit_sha1_wrapper::{ISha1, Sha1};
use netfly_torrent_engine::{Engine, PlayRequest, PrepareOutcome};
use std::{path::{Path, PathBuf}, time::Duration};

fn benc_int(i: i64) -> Vec<u8> { format!("i{i}e").into_bytes() }
fn benc_bytes(s: &[u8]) -> Vec<u8> {
    let mut out = format!("{}:", s.len()).into_bytes();
    out.extend_from_slice(s);
    out
}
fn benc_dict(pairs: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"d".to_vec();
    for (key, value) in pairs {
        out.extend_from_slice(&benc_bytes(key));
        out.extend_from_slice(value);
    }
    out.push(b'e');
    out
}
fn build_torrent(root: &Path, video: &[u8]) -> PathBuf {
    const PIECE: usize = 16 * 1024;
    let mut pieces = Vec::new();
    for chunk in video.chunks(PIECE) {
        let mut hash = Sha1::new();
        hash.update(chunk);
        pieces.extend_from_slice(&hash.finish());
    }
    let info = benc_dict(&[
        (b"length".to_vec(), benc_int(video.len() as i64)),
        (b"name".to_vec(), benc_bytes(b"Netfly.Android.E2E.S01E01.mp4")),
        (b"piece length".to_vec(), benc_int(PIECE as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);
    let torrent = benc_dict(&[
        (b"announce".to_vec(), benc_bytes(b"http://127.0.0.1:1/announce")),
        (b"info".to_vec(), info),
    ]);
    let path = root.join("android-player-e2e.torrent");
    std::fs::write(&path, torrent).expect("write test torrent");
    path
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    anyhow::ensure!(args.len() == 3, "usage: android_playback_fixture <video.mp4> <url-output-file>");
    let video_path = PathBuf::from(&args[1]);
    let url_path = PathBuf::from(&args[2]);
    let video = std::fs::read(&video_path)?;
    anyhow::ensure!(video.len() > 100_000, "fixture MP4 is unexpectedly small");

    let root = std::env::temp_dir().join(format!("netfly-android-torrent-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&root)?;
    let torrent_path = build_torrent(&root, &video);

    let seed_root = root.join("seed");
    let (seeder, _) = start_engine(&seed_root).await?;
    std::fs::create_dir_all(seed_root.join("Downloads"))?;
    std::fs::copy(&video_path, seed_root.join("Downloads/Netfly.Android.E2E.S01E01.mp4"))?;
    let seed = tokio::time::timeout(Duration::from_secs(30), seeder.add_download(&seed_root, torrent_path.to_str().unwrap(), None))
        .await.map_err(|_| anyhow::anyhow!("Android fixture seeder add timed out"))?
        .map_err(anyhow::Error::msg)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if seeder.status(&seed.id).await.map(|s| s.finished).unwrap_or(false) { break; }
        anyhow::ensure!(tokio::time::Instant::now() < deadline, "seeder did not verify fixture");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let peer = seeder.session.listen_addr().ok_or_else(|| anyhow::anyhow!("seeder has no listen address"))?;

    let leecher_root = root.join("leecher");
    let (leecher, _) = start_engine(&leecher_root).await?;
    let prepared = tokio::time::timeout(Duration::from_secs(60), leecher.prepare_play(
        torrent_path.to_str().unwrap(),
        &PlayRequest { title: "Netfly Android E2E".into(), season: Some(1), episode: Some(1) },
        None,
        Some(vec![peer]),
    )).await.map_err(|_| anyhow::anyhow!("Android fixture torrent_prepare timed out"))?
        .map_err(anyhow::Error::msg)?;
    let PrepareOutcome::Ready { play_id: _, torrent_id, stream_url, file_index, .. } = prepared else {
        anyhow::bail!("torrent_prepare not Ready: {prepared:?}");
    };
    anyhow::ensure!(file_index == 0, "unexpected fixture file index: {file_index}");
    let parsed = url::Url::parse(&stream_url)?;
    let port = parsed.port_or_known_default().ok_or_else(|| anyhow::anyhow!("Range URL has no port"))?;
    anyhow::ensure!(parsed.host_str() == Some("127.0.0.1"), "expected loopback stream URL, got {stream_url}");
    std::fs::write(&url_path, &stream_url)?;
    println!("[ANDROID_TORRENT_FIXTURE] torrent_id={torrent_id} peer={peer} stream_url={stream_url}");
    println!("[ANDROID_TORRENT_FIXTURE] adb_reverse=tcp:{port}");
    std::io::Write::flush(&mut std::io::stdout())?;

    // Keep both real engines alive and expose leecher counters while ExoPlayer reads.
    loop {
        let status = leecher.status(&torrent_id).await;
        let received = status.as_ref().map(|s| s.downloaded_bytes).unwrap_or(0);
        println!("[ANDROID_TORRENT_FIXTURE] received_bytes={received}");
        std::io::Write::flush(&mut std::io::stdout())?;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn start_engine(root: &Path) -> anyhow::Result<(std::sync::Arc<Engine>, PathBuf)> {
    let data = root.to_path_buf();
    std::fs::create_dir_all(data.join("Downloads"))?;
    let engine = Engine::start(&data.join("Downloads"), &data.join("PlayCache")).await.map_err(anyhow::Error::msg)?;
    Ok((engine, data))
}
