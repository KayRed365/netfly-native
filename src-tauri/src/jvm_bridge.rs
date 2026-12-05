//! Client side of the JVM Bridge (EXE only).
//!
//! Spawns the embedded JRE running `jvm-bridge/`'s `NetflyBridge` main class,
//! and talks to it over stdio with newline-delimited JSON (one request per
//! line in, one response per line out). The JVM process is started lazily on
//! first use and kept alive for the app's lifetime, since cold-starting a
//! JVM per plugin call would cost ~150-300ms every time.
//!
//! Wire format (both directions are one JSON object per line):
//!   -> { "id": "...", "action": "invoke", "pluginPath": "...", "className": "...", "method": "...", "args": { } }
//!   <- { "id": "...", "ok": true, "result": ... }
//!   <- { "id": "...", "ok": false, "error": { "code": "...", "message": "..." } }
//!
//! On Android there is no embedded JRE: plugins load natively through
//! `DexClassLoader` in Kotlin (see android/.../Cs3Plugin.kt), so these
//! commands return a clear error there instead of trying to spawn a JVM
//! that does not exist on-device.

use std::path::PathBuf;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};

use crate::AppState;

#[derive(Debug, Serialize, Deserialize)]
pub struct BridgeResponse<T = Value> {
    pub ok: bool,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub result: Option<T>,
    #[serde(default)]
    pub error: Option<BridgeError>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BridgeError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Option<String>,
}

pub struct JvmBridge {
    data_dir: PathBuf,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl JvmBridge {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            child: None,
            stdin: None,
        }
    }

    fn jre_dir(&self) -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .map(|d| d.join("resources").join("jre"))
            .unwrap_or_else(|| self.data_dir.join("jre"))
    }

    fn java_binary(&self) -> PathBuf {
        let candidate = self
            .jre_dir()
            .join("bin")
            .join(if cfg!(windows) { "java.exe" } else { "java" });
        if candidate.exists() {
            candidate
        } else {
            PathBuf::from(if cfg!(windows) { "java.exe" } else { "java" })
        }
    }

    fn bridge_jar(&self) -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .map(|d| d.join("resources").join("jvm-bridge.jar"))
            .unwrap_or_else(|| self.data_dir.join("jvm-bridge.jar"))
    }

    async fn ensure_started(&mut self) -> Result<(), String> {
        if self.child.is_some() {
            return Ok(());
        }

        let jar = self.bridge_jar();
        if !jar.exists() {
            return Err(format!(
                "jvm-bridge.jar not found at {} (build jvm-bridge/ and place it under resources/)",
                jar.display()
            ));
        }

        let mut child = Command::new(self.java_binary())
            .arg("-jar")
            .arg(&jar)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                format!(
                    "could not start embedded JVM ({}): {e}",
                    self.java_binary().display()
                )
            })?;

        self.stdin = child.stdin.take();
        self.child = Some(child);
        Ok(())
    }

    async fn send(&mut self, request: Value) -> Result<BridgeResponse, String> {
        self.ensure_started().await?;

        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "JVM bridge stdin unavailable".to_string())?;
        let mut line = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
        line.push(b'\n');
        stdin
            .write_all(&line)
            .await
            .map_err(|e| format!("write to JVM bridge failed: {e}"))?;
        stdin.flush().await.ok();

        let stdout = self
            .child
            .as_mut()
            .and_then(|c| c.stdout.take())
            .ok_or_else(|| "JVM bridge stdout unavailable (already consumed?)".to_string())?;
        let mut reader = BufReader::new(stdout).lines();
        let response_line = reader
            .next_line()
            .await
            .map_err(|e| format!("read from JVM bridge failed: {e}"))?
            .ok_or_else(|| "JVM bridge closed its stdout unexpectedly".to_string())?;

        // Hand stdout back so the next call can keep reading from the same
        // child process instead of treating it as consumed.
        if let Some(c) = self.child.as_mut() {
            c.stdout = Some(reader.into_inner().into_inner());
        }

        serde_json::from_str(&response_line)
            .map_err(|e| format!("malformed JVM bridge response: {e}"))
    }
}

#[tauri::command]
pub async fn jvm_bridge_health(state: State<'_, AppState>) -> Result<BridgeResponse, String> {
    if cfg!(target_os = "android") {
        return Err("the JVM bridge only runs on desktop; Android loads .cs3 plugins natively via DexClassLoader".into());
    }
    let mut bridge = state.jvm.lock().await;
    bridge.send(serde_json::json!({ "action": "health" })).await
}

#[tauri::command]
pub async fn jvm_invoke_plugin(
    state: State<'_, AppState>,
    plugin_path: String,
    class_name: String,
    action: String,
    args: Value,
) -> Result<BridgeResponse, String> {
    if cfg!(target_os = "android") {
        return Err("the JVM bridge only runs on desktop; Android loads .cs3 plugins natively via DexClassLoader".into());
    }
    let mut bridge = state.jvm.lock().await;
    bridge
        .send(serde_json::json!({
            "action": "invoke",
            "pluginPath": plugin_path,
            "className": class_name,
            "method": action,
            "args": args,
        }))
        .await
}
