//! Desktop client for the persistent JVM bridge. JSONL events are streamed to Tauri.
use std::path::PathBuf;
use std::process::Stdio;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use crate::AppState;

#[derive(Debug, Serialize, Deserialize)]
pub struct BridgeResponse<T = Value> { pub ok: bool, #[serde(default)] pub id: Option<String>, #[serde(default)] pub result: Option<T>, #[serde(default)] pub error: Option<BridgeError> }
#[derive(Debug, Serialize, Deserialize)]
pub struct BridgeError { pub code: String, pub message: String, #[serde(default)] pub details: Option<String> }

pub struct JvmBridge { data_dir: PathBuf, bridge_jar: PathBuf, bundled_jre: Option<PathBuf>, child: Option<Child>, stdin: Option<ChildStdin>, stdout: Option<BufReader<ChildStdout>> }
impl JvmBridge {
    pub fn new(app: &AppHandle, data_dir: PathBuf) -> Self {
        let bridge_jar = app.path().resolve("resources/jvm-bridge.jar", tauri::path::BaseDirectory::Resource).unwrap_or_else(|_| data_dir.join("jvm-bridge.jar"));
        let bundled_jre = app.path().resolve("resources/jre", tauri::path::BaseDirectory::Resource).ok().filter(|path| path.exists());
        Self { data_dir, bridge_jar, bundled_jre, child: None, stdin: None, stdout: None }
    }
    fn java_binary(&self) -> PathBuf { if let Some(jre) = &self.bundled_jre { let candidate = jre.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" }); if candidate.exists() { return candidate; } } PathBuf::from(if cfg!(windows) { "java.exe" } else { "java" }) }
    async fn ensure_started(&mut self) -> Result<(), String> {
        if let Some(child) = self.child.as_mut() { match child.try_wait() { Ok(None) => return Ok(()), Ok(Some(status)) => log::warn!("pont JVM terminé ({status}); redémarrage"), Err(error) => log::warn!("état du pont JVM illisible ({error}); redémarrage") } self.child=None; self.stdin=None; self.stdout=None; }
        if !self.bridge_jar.exists() { return Err(format!("jvm-bridge.jar not found at {}", self.bridge_jar.display())); }
        let java=self.java_binary(); let mut child=Command::new(&java).arg("-jar").arg(&self.bridge_jar).current_dir(&self.data_dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true).spawn().map_err(|e| format!("could not start JVM bridge ({}): {e}",java.display()))?;
        self.stdin=Some(child.stdin.take().ok_or("JVM bridge stdin unavailable")?); self.stdout=Some(BufReader::new(child.stdout.take().ok_or("JVM bridge stdout unavailable")?)); self.child=Some(child); Ok(())
    }
    async fn reset_process(&mut self) { if let Some(child)=self.child.as_mut(){let _=child.kill().await;} self.child=None;self.stdin=None;self.stdout=None; }
    async fn write_request(&mut self, request:&Value)->Result<(),String>{ self.ensure_started().await?; let mut line=serde_json::to_vec(request).map_err(|e|e.to_string())?;line.push(b'\n');let stdin=self.stdin.as_mut().ok_or("JVM bridge stdin unavailable")?;stdin.write_all(&line).await.map_err(|e|format!("write to JVM bridge failed: {e}"))?;stdin.flush().await.map_err(|e|format!("flush JVM bridge failed: {e}")) }
    async fn read_message(&mut self)->Result<Value,String>{let stdout=self.stdout.as_mut().ok_or("JVM bridge stdout unavailable")?;let mut line=String::new();let n=stdout.read_line(&mut line).await.map_err(|e|format!("read from JVM bridge failed: {e}"))?;if n==0{return Err("JVM bridge closed stdout unexpectedly".into());}serde_json::from_str(line.trim_end()).map_err(|e|format!("malformed JVM bridge response: {e}"))}
    async fn send_once(&mut self,request:&Value)->Result<BridgeResponse,String>{self.write_request(request).await?;loop{let message=self.read_message().await?;if message.get("event").is_some(){continue;}return serde_json::from_value(message).map_err(|e|format!("invalid JVM bridge response: {e}"));}}
    async fn send(&mut self,request:Value)->Result<BridgeResponse,String>{match self.send_once(&request).await{Ok(r)=>Ok(r),Err(first)=>{log::warn!("requête pont JVM en échec ({first}); nouvel essai");self.reset_process().await;self.send_once(&request).await.map_err(|second|format!("{first}; retry failed: {second}"))}}}
    async fn send_streamed(&mut self,request:Value,app:&AppHandle)->Result<BridgeResponse,String>{self.write_request(&request).await?;loop{let message=self.read_message().await?;if let Some(event)=message.get("event").and_then(Value::as_str){let _=app.emit("cloudstream-search-result",message.clone());log::debug!("événement de recherche CloudStream diffusé : {event}");continue;}return serde_json::from_value(message).map_err(|e|format!("invalid JVM bridge response: {e}"));}}
}

#[tauri::command] pub async fn jvm_bridge_health(state:State<'_,AppState>)->Result<BridgeResponse,String>{if cfg!(target_os="android"){return Err("pont JVM indisponible sur Android : les plugins .cs3 (CloudStream) ne s'exécutent que dans l'application Windows. La recherche continue via les sources natives directes.".into());}state.jvm.lock().await.send(serde_json::json!({"id":"health","action":"health"})).await}
#[tauri::command] pub async fn jvm_invoke_plugin(state:State<'_,AppState>,plugin_path:String,class_name:String,action:String,args:Value)->Result<BridgeResponse,String>{if cfg!(target_os="android"){return Err("invocation JVM indisponible sur Android : les plugins .cs3 s'exécutent uniquement dans l'application Windows.".into());}state.jvm.lock().await.send(serde_json::json!({"id":format!("plugin-{class_name}-{action}"),"action":"invoke","pluginPath":plugin_path,"className":class_name,"method":action,"args":args})).await}
#[tauri::command] pub async fn jvm_search_plugins(app:AppHandle,state:State<'_,AppState>,plugins:Value,query:String)->Result<BridgeResponse,String>{if cfg!(target_os="android"){return Err("recherche JVM indisponible sur Android : les plugins .cs3 s'exécutent uniquement dans l'application Windows. Les sources natives directes restent disponibles.".into());}state.jvm.lock().await.send_streamed(serde_json::json!({"id":format!("search-{query}"),"action":"searchMany","plugins":plugins,"query":query,"timeoutMs":5000}),&app).await}

/// Runs the provider's real `loadLinks()` and returns normalized direct streams
/// as `{host, lang, quality, url, type}`. `class_name` and `provider` are optional:
/// the bridge falls back to the manifest entry class and the first provider.
#[tauri::command] pub async fn jvm_load_links(state:State<'_,AppState>,plugin_path:String,class_name:Option<String>,provider:Option<String>,data:String)->Result<BridgeResponse,String>{
    if cfg!(target_os="android"){return Err("chargement de liens JVM indisponible sur Android : les plugins .cs3 s'exécutent uniquement dans l'application Windows.".into());}
    let mut req=serde_json::json!({"id":"loadLinks","action":"loadLinks","pluginPath":plugin_path,"data":data});
    if let Some(cls)=class_name{req["className"]=Value::String(cls);}
    if let Some(prov)=provider{req["provider"]=Value::String(prov);}
    state.jvm.lock().await.send(req).await
}
