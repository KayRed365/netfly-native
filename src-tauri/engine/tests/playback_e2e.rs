//! End-to-end proof: real librqbit peer transfer -> Netfly Range stream -> MPV decode.
//! This test intentionally uses a valid generated MP4, not arbitrary fixture bytes.
mod common;

use common::*;
use librqbit_sha1_wrapper::{ISha1, Sha1};
use netfly_torrent_engine::PrepareOutcome;
use std::io::{BufRead, Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn build_video_torrent(dir: &std::path::Path, video: &[u8]) -> std::path::PathBuf {
    const PIECE: usize = 16 * 1024;
    let mut pieces = Vec::new();
    for chunk in video.chunks(PIECE) {
        let mut hash = Sha1::new();
        hash.update(chunk);
        pieces.extend_from_slice(&hash.finish());
    }
    let name = b"Netfly.Test.S01E01.mp4";
    let info = benc_dict(&[
        (b"length".to_vec(), benc_int(video.len() as i64)),
        (b"name".to_vec(), benc_bytes(name)),
        (b"piece length".to_vec(), benc_int(PIECE as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);
    let torrent = benc_dict(&[
        (b"announce".to_vec(), benc_bytes(b"http://127.0.0.1:1/announce")),
        (b"info".to_vec(), info),
    ]);
    let path = dir.join("netfly-playback-test.torrent");
    std::fs::write(&path, torrent).expect("write torrent metadata");
    std::fs::create_dir_all(dir.join("Downloads")).expect("create seeder directory");
    std::fs::write(dir.join("Downloads").join("Netfly.Test.S01E01.mp4"), video)
        .expect("write seeder video");
    path
}

#[cfg(unix)]
fn mpv_property(socket: &std::path::Path, property: &str) -> Option<serde_json::Value> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(800))).ok()?;
    let request = serde_json::json!({
        "command": ["get_property", property],
        "request_id": 41
    });
    stream.write_all(format!("{}\n", request).as_bytes()).ok()?;
    let mut reader = std::io::BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).ok()? > 0 {
        let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        if value["request_id"] == 41 && value["error"] == "success" {
            return Some(value["data"].clone());
        }
        line.clear();
    }
    None
}

#[cfg(unix)]
fn mpv_command(socket: &std::path::Path, command: serde_json::Value) -> bool {
    use std::os::unix::net::UnixStream;
    let Ok(mut stream) = UnixStream::connect(socket) else { return false };
    if stream.set_read_timeout(Some(Duration::from_secs(2))).is_err() { return false; }
    let request = serde_json::json!({ "command": command, "request_id": 42 });
    if stream.write_all(format!("{}\n", request).as_bytes()).is_err() { return false; }
    let mut reader = std::io::BufReader::new(stream);
    let mut line = String::new();
    while let Ok(n) = reader.read_line(&mut line) {
        if n == 0 { break; }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim()) {
            if value["request_id"] == 42 {
                return value["error"] == "success";
            }
        }
        line.clear();
    }
    false
}

#[cfg(unix)]
fn stop_mpv(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn real_torrent_stream_is_decoded_and_advances_in_mpv() {
    let missing_tool = ["ffmpeg", "mpv"].into_iter().find(|tool| {
        !Command::new(tool)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    });
    if let Some(tool) = missing_tool {
        if std::env::var("NETFLY_PLAYBACK_E2E_REQUIRED").as_deref() == Ok("1") {
            panic!("{tool} is required by the dedicated playback E2E workflow");
        }
        eprintln!("[PLAYBACK_E2E] skipped: {tool} is not installed (set NETFLY_PLAYBACK_E2E_REQUIRED=1 to make this fatal)");
        return;
    }

    let root = temp_dir("playback-e2e");
    let source_video = root.join("source.mp4");
    let generated = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
            "testsrc2=size=640x360:rate=24", "-f", "lavfi", "-i",
            "sine=frequency=440:sample_rate=48000", "-t", "12", "-c:v", "libx264",
            "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac",
            "-movflags", "+faststart"])
        .arg(&source_video)
        .status()
        .expect("run ffmpeg");
    assert!(generated.success(), "ffmpeg failed to generate valid H.264/AAC MP4");
    let video = std::fs::read(&source_video).expect("read generated MP4");
    assert!(video.len() > 100_000, "fixture unexpectedly small");

    // Real seeder and real leecher, connected as BitTorrent peers on loopback.
    let (seeder, seed_dir) = start_engine("playback-seeder").await;
    let torrent_path = build_video_torrent(&seed_dir, &video);
    let seed = seeder.add_download(&seed_dir, torrent_path.to_str().unwrap(), None)
        .await.expect("start real torrent seeder");
    let seeded = wait_for(Duration::from_secs(60), || async {
        seeder.status(&seed.id).await.map(|s| s.finished).unwrap_or(false)
    }).await;
    assert!(seeded, "local BitTorrent seeder did not verify its source file");
    let peer = seeder.session.listen_addr().expect("seeder listen address");

    let (leecher, _) = start_engine("playback-leecher").await;
    let prepared = leecher.prepare_play(
        torrent_path.to_str().unwrap(),
        &req("Netfly Test", Some(1), Some(1)),
        None,
        Some(vec![peer]),
    ).await.expect("prepare real torrent playback");
    let PrepareOutcome::Ready { play_id, torrent_id, stream_url, file_index, .. } = prepared else {
        panic!("torrent_prepare did not return Ready: {prepared:?}");
    };
    assert_eq!(file_index, 0);
    println!("[PLAYBACK_E2E] torrent_prepare=Ready torrent_id={torrent_id} file_index={file_index}");

    // Verify a non-zero Range request against the actual torrent HTTP server.
    let parsed = url::Url::parse(&stream_url).expect("parse stream URL");
    let host = parsed.host_str().expect("stream host");
    let port = parsed.port_or_known_default().expect("stream port");
    let mut range = std::net::TcpStream::connect((host, port)).expect("connect torrent HTTP server");
    range.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(range, "GET {} HTTP/1.1\r\nHost: {}\r\nRange: bytes=32768-65535\r\nConnection: close\r\n\r\n",
        parsed.path(), host).unwrap();
    let mut response = Vec::new();
    range.read_to_end(&mut response).expect("read Range response");
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").expect("HTTP headers");
    let headers = String::from_utf8_lossy(&response[..split]).to_ascii_lowercase();
    assert!(headers.starts_with("http/1.1 206"), "Range response was not 206: {headers}");
    assert!(headers.contains(&format!("content-range: bytes 32768-65535/{}", video.len())),
        "wrong Content-Range: {headers}");
    assert_eq!(response.len() - split - 4, 32768, "wrong Range body length");
    println!("[PLAYBACK_E2E] range=206 content_range=bytes 32768-65535/{} body_bytes=32768", video.len());

    let socket = root.join("mpv-ipc.sock");
    let mut mpv = Command::new("mpv")
        .args(["--no-config", "--no-terminal", "--vo=null", "--ao=null",
            "--hwdec=no", "--profile=low-latency", "--keep-open=no"])
        .arg(format!("--input-ipc-server={}", socket.display()))
        .arg(&stream_url)
        .stdout(Stdio::null()).stderr(Stdio::piped())
        .spawn().expect("launch MPV against the real torrent stream");

    let deadline = Instant::now() + Duration::from_secs(25);
    let mut dimensions = None;
    while Instant::now() < deadline && mpv.try_wait().unwrap().is_none() {
        if let Some(params) = mpv_property(&socket, "video-params") {
            if params["w"].as_u64().unwrap_or(0) >= 320 && params["h"].as_u64().unwrap_or(0) >= 180 {
                dimensions = Some(params);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let dimensions = dimensions.unwrap_or_else(|| {
        let stderr = mpv.stderr.take().map(|mut s| { let mut b=String::new(); let _=s.read_to_string(&mut b); b }).unwrap_or_default();
        stop_mpv(&mut mpv);
        panic!("MPV never exposed decoded video parameters. stderr={stderr}");
    });
    let start = mpv_property(&socket, "time-pos").and_then(|v| v.as_f64()).expect("MPV time-pos after decode");
    std::thread::sleep(Duration::from_secs(3));
    let end = mpv_property(&socket, "time-pos").and_then(|v| v.as_f64()).expect("MPV time-pos after 3s");
    assert!(end - start >= 2.0, "MPV did not advance: start={start}, end={end}");
    assert!(dimensions["w"].as_u64().unwrap() > 0 && dimensions["h"].as_u64().unwrap() > 0);
    let status = leecher.status(&torrent_id).await.expect("leecher status after playback");
    assert!(status.downloaded_bytes > 0, "torrent engine reports no received bytes");
    println!("[PLAYBACK_E2E] mpv_decoded={}x{} position_start={start:.3}s position_end={end:.3}s delta={:.3}s torrent_received_bytes={}",
        dimensions["w"], dimensions["h"], end - start, status.downloaded_bytes);

    // Exercise an actual absolute seek through MPV IPC on the torrent-backed URL.
    assert!(mpv_command(&socket, serde_json::json!(["seek", 8, "absolute", "exact"])),
        "MPV rejected the seek command");
    let seek_deadline = Instant::now() + Duration::from_secs(5);
    let mut seek_position = None;
    while Instant::now() < seek_deadline && mpv.try_wait().unwrap().is_none() {
        if let Some(position) = mpv_property(&socket, "time-pos").and_then(|v| v.as_f64()) {
            if position >= 7.5 {
                seek_position = Some(position);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let seek_position = seek_position.expect("MPV did not reach the requested seek position");
    println!("[PLAYBACK_E2E] seek=success target=8.000s actual={seek_position:.3}s");

    stop_mpv(&mut mpv);
    assert!(leecher.play_stop(&play_id).await.expect("stop PLAY session"));
    let _ = std::fs::remove_dir_all(root);
}


#[cfg(windows)]
fn mpv_ipc_powershell(script: &str) -> Option<std::process::Output> {
    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                break child.wait().ok()?;
            }
        }
    };
    let mut stdout = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        pipe.read_to_end(&mut stdout).ok()?;
    }
    Some(std::process::Output { status, stdout, stderr: Vec::new() })
}

#[cfg(windows)]
fn mpv_windows_property(pipe_name: &str, property: &str) -> Option<serde_json::Value> {
    let script = format!(r#"
$ErrorActionPreference = 'Stop'
$p = [System.IO.Pipes.NamedPipeClientStream]::new('.', '{pipe_name}', [System.IO.Pipes.PipeDirection]::InOut)
$p.Connect(2500)
$p.ReadTimeout = 2500
$w = [System.IO.StreamWriter]::new($p); $w.AutoFlush = $true
$r = [System.IO.StreamReader]::new($p)
$w.WriteLine('{{"command":["get_property","{property}"],"request_id":71}}')
while ($true) {{
  $line = $r.ReadLine()
  if ($null -eq $line) {{ break }}
  $v = $line | ConvertFrom-Json
  if ($v.request_id -eq 71) {{ $v.data | ConvertTo-Json -Compress -Depth 12; break }}
}}
$p.Dispose()
"#);
    let out = mpv_ipc_powershell(&script)?;
    if !out.status.success() { return None; }
    serde_json::from_slice(out.stdout.trim_ascii()).ok()
}

#[cfg(windows)]
fn mpv_windows_command(pipe_name: &str, command: &str) -> bool {
    let script = format!(r#"
$ErrorActionPreference = 'Stop'
$p = [System.IO.Pipes.NamedPipeClientStream]::new('.', '{pipe_name}', [System.IO.Pipes.PipeDirection]::InOut)
$p.Connect(2500)
$p.ReadTimeout = 2500
$w = [System.IO.StreamWriter]::new($p); $w.AutoFlush = $true
$r = [System.IO.StreamReader]::new($p)
$w.WriteLine('{{"command":{command},"request_id":72}}')
while ($true) {{
  $line = $r.ReadLine()
  if ($null -eq $line) {{ break }}
  $v = $line | ConvertFrom-Json
  if ($v.request_id -eq 72) {{ if ($v.error -eq 'success') {{ exit 0 }} else {{ exit 2 }} }}
}}
exit 3
"#);
    mpv_ipc_powershell(&script).map(|out| out.status.success()).unwrap_or(false)
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn real_torrent_stream_is_decoded_and_seekable_in_bundled_mpv_windows() {
    let ffmpeg = std::env::var("NETFLY_FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".into());
    let mpv = std::env::var("NETFLY_MPV_PATH").unwrap_or_else(|_| "mpv.exe".into());
    for tool in [&ffmpeg, &mpv] {
        let ok = Command::new(tool).arg(if tool == &ffmpeg { "-version" } else { "--version" })
            .stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "required Windows playback tool unavailable: {tool}");
    }

    let root = temp_dir("playback-windows-e2e");
    let source_video = root.join("source.mp4");
    let generated = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
            "testsrc2=size=640x360:rate=24", "-f", "lavfi", "-i",
            "sine=frequency=440:sample_rate=48000", "-t", "12", "-c:v", "libx264",
            "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "+faststart"])
        .arg(&source_video).status().expect("run ffmpeg");
    assert!(generated.success(), "ffmpeg failed to generate H.264/AAC fixture");
    let video = std::fs::read(&source_video).expect("read fixture");
    assert!(video.len() > 100_000);

    let (seeder, seed_dir) = start_engine("playback-windows-seeder").await;
    let torrent_path = build_video_torrent_windows(&seed_dir, &video);
    println!("[PLAYBACK_E2E_WINDOWS] seeder_add=start");
    let seed = tokio::time::timeout(
        Duration::from_secs(30),
        seeder.add_download(&seed_dir, torrent_path.to_str().unwrap(), None),
    ).await.expect("Windows seeder add timed out")
        .expect("start Windows torrent seeder");
    assert!(wait_for(Duration::from_secs(60), || async {
        seeder.status(&seed.id).await.map(|s| s.finished).unwrap_or(false)
    }).await, "Windows seeder did not verify fixture");
    let peer = seeder.session.listen_addr().expect("seeder peer address");
    println!("[PLAYBACK_E2E_WINDOWS] seeder_ready=true peer={peer}");

    let (leecher, _) = start_engine("playback-windows-leecher").await;
    println!("[PLAYBACK_E2E_WINDOWS] torrent_prepare=start");
    let prepared = tokio::time::timeout(
        Duration::from_secs(60),
        leecher.prepare_play(torrent_path.to_str().unwrap(),
            &req("Netfly Test", Some(1), Some(1)), None, Some(vec![peer])),
    ).await.expect("Windows torrent_prepare timed out")
        .expect("prepare Windows torrent playback");
    let PrepareOutcome::Ready { play_id, torrent_id, stream_url, file_index, .. } = prepared else {
        panic!("torrent_prepare not Ready: {prepared:?}");
    };
    assert_eq!(file_index, 0);
    println!("[PLAYBACK_E2E_WINDOWS] torrent_prepare=Ready torrent_id={torrent_id} file_index={file_index}");

    let parsed = url::Url::parse(&stream_url).expect("parse stream URL");
    let host = parsed.host_str().expect("stream host");
    let port = parsed.port_or_known_default().expect("stream port");
    let mut range = std::net::TcpStream::connect((host, port)).expect("connect torrent Range server");
    range.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(range, "GET {} HTTP/1.1\r\nHost: {}\r\nRange: bytes=32768-65535\r\nConnection: close\r\n\r\n",
        parsed.path(), host).unwrap();
    let mut response = Vec::new();
    range.read_to_end(&mut response).expect("read Range response");
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").expect("HTTP headers");
    let headers = String::from_utf8_lossy(&response[..split]).to_ascii_lowercase();
    assert!(headers.starts_with("http/1.1 206"), "Range response not 206: {headers}");
    assert!(headers.contains(&format!("content-range: bytes 32768-65535/{}", video.len())));
    assert_eq!(response.len() - split - 4, 32768);
    println!("[PLAYBACK_E2E_WINDOWS] range=206 body_bytes=32768");

    let pipe_name = format!("netfly-playback-e2e-{}", std::process::id());
    let pipe_path = format!(r"\\.\pipe\{pipe_name}");
    let log_path = root.join("mpv-windows-e2e.log");
    println!("[PLAYBACK_E2E_WINDOWS] mpv_launch=start pipe={pipe_name}");
    let mut child = Command::new(&mpv)
        .args(["--no-config", "--no-terminal", "--vo=null", "--ao=null", "--hwdec=no",
            "--profile=low-latency", "--keep-open=no"])
        .arg(format!("--input-ipc-server={pipe_path}"))
        .arg(format!("--log-file={}", log_path.display()))
        .arg(&stream_url)
        .stdout(Stdio::null()).stderr(Stdio::piped())
        .spawn().expect("launch bundled MPV on real torrent URL");

    println!("[PLAYBACK_E2E_WINDOWS] mpv_ipc=waiting_first_frame");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut dimensions = None;
    while Instant::now() < deadline && child.try_wait().unwrap().is_none() {
        if let Some(params) = mpv_windows_property(&pipe_name, "video-params") {
            if params["w"].as_u64().unwrap_or(0) >= 320 && params["h"].as_u64().unwrap_or(0) >= 180 {
                dimensions = Some(params); break;
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    let dimensions = dimensions.unwrap_or_else(|| {
        let stderr = child.stderr.take().map(|mut s| { let mut b=String::new(); let _=s.read_to_string(&mut b); b }).unwrap_or_default();
        let _ = child.kill(); let _ = child.wait();
        panic!("bundled MPV never decoded a video frame. stderr={stderr}");
    });
    let start = mpv_windows_property(&pipe_name, "time-pos").and_then(|v| v.as_f64()).expect("MPV start position");
    std::thread::sleep(Duration::from_secs(3));
    let end = mpv_windows_property(&pipe_name, "time-pos").and_then(|v| v.as_f64()).expect("MPV end position");
    assert!(end - start >= 2.0, "MPV did not advance: {start} -> {end}");
    let status = leecher.status(&torrent_id).await.expect("leecher status");
    assert!(status.downloaded_bytes > 0, "no BitTorrent bytes received");
    println!("[PLAYBACK_E2E_WINDOWS] mpv_decoded={}x{} position_start={start:.3}s position_end={end:.3}s delta={:.3}s torrent_received_bytes={}",
        dimensions["w"], dimensions["h"], end-start, status.downloaded_bytes);

    assert!(mpv_windows_command(&pipe_name, r#"["seek",8,"absolute","exact"]"#), "MPV rejected seek");
    let seek_deadline = Instant::now() + Duration::from_secs(8);
    let mut seek_position = None;
    while Instant::now() < seek_deadline && child.try_wait().unwrap().is_none() {
        if let Some(p) = mpv_windows_property(&pipe_name, "time-pos").and_then(|v| v.as_f64()) {
            if p >= 7.5 { seek_position = Some(p); break; }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let seek_position = seek_position.expect("MPV did not reach seek target");
    println!("[PLAYBACK_E2E_WINDOWS] seek=success target=8.000s actual={seek_position:.3}s");
    let _ = child.kill(); let _ = child.wait();
    assert!(leecher.play_stop(&play_id).await.expect("stop PLAY session"));
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
fn build_video_torrent_windows(dir: &std::path::Path, video: &[u8]) -> std::path::PathBuf {
    const PIECE: usize = 16 * 1024;
    let mut pieces = Vec::new();
    for chunk in video.chunks(PIECE) { let mut h = Sha1::new(); h.update(chunk); pieces.extend_from_slice(&h.finish()); }
    let info = benc_dict(&[
        (b"length".to_vec(), benc_int(video.len() as i64)),
        (b"name".to_vec(), benc_bytes(b"Netfly.Test.S01E01.mp4")),
        (b"piece length".to_vec(), benc_int(PIECE as i64)),
        (b"pieces".to_vec(), benc_bytes(&pieces)),
    ]);
    let torrent = benc_dict(&[
        (b"announce".to_vec(), benc_bytes(b"http://127.0.0.1:1/announce")),
        (b"info".to_vec(), info),
    ]);
    let path = dir.join("netfly-playback-test-windows.torrent");
    std::fs::write(&path, torrent).expect("write torrent metadata");
    std::fs::create_dir_all(dir.join("Downloads")).expect("create seeder directory");
    std::fs::write(dir.join("Downloads").join("Netfly.Test.S01E01.mp4"), video).expect("write seeder video");
    path
}
