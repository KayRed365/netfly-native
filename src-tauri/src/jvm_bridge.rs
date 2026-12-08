//! Client side of the JVM Bridge (desktop only).
//!
//! The bridge is bundled as a Tauri resource and speaks newline-delimited
//! JSON over stdio. It starts lazily on first use and stays alive for the
//! application's lifetime.

use std::path::PathBuf;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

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
    bridge_jar: PathBuf,
    bundled_jre: Option<PathBuf>,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
}

impl JvmBridge {
    pub fn new(app: &AppHandle, data_dir: PathBuf) -> Self {
        let bridge_jar = app
            .path()
            .resolve("resources/jvm-bridge.jar", tauri::path::BaseDirectory::Resource)
            .unwrap_or_else(|_| data_dir.join("jvm-bridge.jar"));
        let bundled_jre = app
            .path()
            .resolve("resources/jre", tauri::path::BaseDirectory::Resource)
            .ok()
            .filter(|path| path.exists());
        Self {
            data_dir,
            bridge_jar,
            bundled_jre,
            child: None,
            stdin: None,
            stdout: None,
        }
    }

    fn java_binary(&self) -> PathBuf {
        if let Some(jre) = &self.bundled_jre {
            let candidate = jre
                .join("bin")
                .join(if cfg!(windows) { "java.exe" } else { "java" });
            if candidate.exists() {
                return candidate;
            }
        }
        PathBuf::from(if cfg!(windows) { "java.exe" } else { "java" })
    }

    async fn ensure_started(&mut self) -> Result<(), String> {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => return Ok(()),
                Ok(Some(status)) => tracing::warn!(%status, "JVM bridge exited; restarting"),
                Err(error) => tracing::warn!(%error, "could not inspect JVM bridge; restarting"),
            }
            self.child = None;
            self.stdin = None;
            self.stdout = None;
        }

        if !self.bridge_jar.exists() {
            return Err(format!(
                "jvm-bridge.jar not found at {}",
                self.bridge_jar.display()
            ));
        }

        let java = self.java_binary();
        let mut child = Command::new(&java)
            .arg("-jar")
            .arg(&self.bridge_jar)
            .current_dir(&self.data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("could not start JVM bridge ({}): {error}", java.display()))?;

        let stdin = child.stdin.take().ok_or("JVM bridge stdin unavailable")?;
        let stdout = child.stdout.take().ok_or("JVM bridge stdout unavailable")?;
        self.stdin = Some(stdin);
        self.stdout = Some(BufReader::new(stdout));
        self.child = Some(child);
        Ok(())
    }

    async fn reset_process(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill().await;
        }
        self.child = None;
        self.stdin = None;
        self.stdout = None;
    }

    async fn send_once(&mut self, request: &Value) -> Result<BridgeResponse, String> {
        self.ensure_started().await?;

        let stdin = self.stdin.as_mut().ok_or("JVM bridge stdin unavailable")?;
        let mut line = serde_json::to_vec(request).map_err(|error| error.to_string())?;
        line.push(b'\n');
        stdin
            .write_all(&line)
            .await
            .map_err(|error| format!("write to JVM bridge failed: {error}"))?;
        stdin
            .flush()
            .await
            .map_err(|error| format!("flush JVM bridge failed: {error}"))?;

        let stdout = self.stdout.as_mut().ok_or("JVM bridge stdout unavailable")?;
        let mut response_line = String::new();
        let read = stdout
            .read_line(&mut response_line)
            .await
            .map_err(|error| format!("read from JVM bridge failed: {error}"))?;
        if read == 0 {
            return Err("JVM bridge closed stdout unexpectedly".into());
        }

        serde_json::from_str(response_line.trim_end())
            .map_err(|error| format!("malformed JVM bridge response: {error}"))
    }

    async fn send(&mut self, request: Value) -> Result<BridgeResponse, String> {
        match self.send_once(&request).await {
            Ok(response) => Ok(response),
            Err(first_error) => {
                tracing::warn!(%first_error, "JVM bridge request failed; retrying once");
                self.reset_process().await;
                self.send_once(&request)
                    .await
                    .map_err(|second_error| format!("{first_error}; retry failed: {second_error}"))
            }
        }
    }
}

#[tauri::command]
pub async fn jvm_bridge_health(state: State<'_, AppState>) -> Result<BridgeResponse, String> {
    if cfg!(target_os = "android") {
        return Err("the JVM bridge only runs on desktop".into());
    }
    let mut bridge = state.jvm.lock().await;
    bridge.send(serde_json::json!({ "id": "health", "action": "health" })).await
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
        return Err("desktop JVM invocation is unavailable on Android".into());
    }
    let mut bridge = state.jvm.lock().await;
    bridge
        .send(serde_json::json!({
            "id": format!("plugin-{class_name}-{action}"),
            "action": "invoke",
            "pluginPath": plugin_path,
            "className": class_name,
            "method": action,
            "args": args,
        }))
        .await
}
