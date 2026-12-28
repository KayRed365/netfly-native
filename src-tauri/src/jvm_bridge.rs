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

pub struct JvmBridge { data_dir: PathBuf, bridge_jar: PathBuf, bundled_jre: Option<PathBuf>, child: Option<Child>, stdin: Option<ChildStdin>, stdout: Option<BufReader<ChildStdout>>,
    /// Phase 5.3 (P0-5) : bornage des respawn — un crash en boucle du JVM
    /// engendrait respawn sur respawn (fenêtre console à chaque fois avant le
    /// fix CREATE_NO_WINDOW, et un boot JVM = CPU saturé, ce qui affamait le
    /// renderer WebView → vidéo 2 fps constatée). 3 boots en 60 s => pause 30 s.
    starts_window: Vec<std::time::Instant>,
    /// Phase 5.11 (P0-5) — échec DÉFINITIF : après 3 démarrages ratés (ou un
    /// jar introuvable), PLUS AUCUN respawn. Les logs PowerShell de l'utilisateur
    /// montraient 12+ « ClassNotFoundException: ai.netfly.bridge.NetflyBridge »
    /// = 12+ spawns ratés au boot (un par requête PWA). Désormais : 3 essais
    /// max, puis UN message clair (log + événement `jvm-bridge-dead` pour le
    /// toast PWA) et plus rien — fini le spam silencieux.
    app: AppHandle, boot_failures: u32, definitive: bool }

/// Classe principale du pont — spawnee en forme CLASSPATH explicite
/// (`java -cp <jar> ai.netfly.bridge.NetflyBridge`) et non plus `java -jar` :
/// un manifeste Main-Class écrasé/cassé dans le fat-jar ne peut plus produire
/// le « ClassNotFoundException: ai.netfly.bridge.NetflyBridge » observé sur
/// EXE (logs PowerShell 5.11). Un seul classpath = un seul chemin.
const BRIDGE_MAIN_CLASS: &str = "ai.netfly.bridge.NetflyBridge";

/// P5.12 (P0 JVM) — SILENCIEUX mais décisif : `std::env::current_exe()` et les
/// résolutions Tauri peuvent renvoyer un chemin Windows « verbatim » préfixé
/// `\\?\` (PEB ImagePathName selon la façon dont l'EXE a été lancé).
/// La JVM ne sait PAS ouvrir une entrée de classpath en forme verbatim : la
/// conversion en URL jar produit un `file:` invalide, l'entrée est
/// SILENCIEUSEMENT ignorée, et le lanceur répond
/// `ClassNotFoundException: ai.netfly.bridge.NetflyBridge` — EXACTEMENT la
/// preuve Kay du 28/12 : `java -cp \\?\C:\Users\dell\AppData\Local\Netfly\
/// resources\jvm-bridge.jar ai.netfly.bridge.NetflyBridge` → CNFE répété.
/// On simplifie donc en forme DOS classique. Les chemins longs (>260 car.) ne
/// sont pas dégradés : CreateProcessW et la JVM acceptent les chemins longs
/// étendus sans le préfixe quand le système est configuré pour (LongPathsEnabled),
/// et une entrée de classpath en forme verbatim n'a JAMAIS fonctionné — la
/// simplification ne peut qu'améliorer. Sur Unix, la fonction est l'identité.
fn simplify_windows_verbatim(path: &std::path::Path) -> PathBuf {
    let Some(s) = path.as_os_str().to_str() else { return path.to_path_buf() };
    if let Some(rest) = s.strip_prefix("\\\\?\\UNC\\") {
        // \\?\UNC\server\share → \\server\share
        return PathBuf::from(format!("\\\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        // \\?\C:\dir\file → C:\dir\file
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}
impl JvmBridge {
    pub fn new(app: &AppHandle, data_dir: PathBuf) -> Self {
        // P5.12 : TOUT chemin passé au pont est simplifié (forme DOS) — le jar
        // (classpath), le JRE embarqué (binaire java.exe) et le répertoire de
        // travail du processus fils. Un préfixe `\\?\` sur l'UN d'eux rompt le
        // démarrage (classpath) ou la détection du jar (exists() peut échouer
        // sur certains résolveurs NT pour la forme verbatim).
        let bridge_jar = simplify_windows_verbatim(
            &app.path().resolve("resources/jvm-bridge.jar", tauri::path::BaseDirectory::Resource).unwrap_or_else(|_| data_dir.join("jvm-bridge.jar")),
        );
        let bundled_jre = app.path().resolve("resources/jre", tauri::path::BaseDirectory::Resource).ok().filter(|path| path.exists()).map(|p| simplify_windows_verbatim(&p));
        let data_dir = simplify_windows_verbatim(&data_dir);
        Self { data_dir, bridge_jar, bundled_jre, child: None, stdin: None, stdout: None, starts_window: Vec::new(), app: app.clone(), boot_failures: 0, definitive: false }
    }
    fn java_binary(&self) -> PathBuf { if let Some(jre) = &self.bundled_jre { let candidate = jre.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" }); if candidate.exists() { return candidate; } } PathBuf::from(if cfg!(windows) { "java.exe" } else { "java" }) }
    async fn ensure_started(&mut self) -> Result<(), String> {
        if self.definitive { return Err(self.definitive_error()); }
        if let Some(child) = self.child.as_mut() { match child.try_wait() { Ok(None) => return Ok(()), Ok(Some(status)) => log::warn!("pont JVM terminé ({status}); redémarrage"), Err(error) => log::warn!("état du pont JVM illisible ({error}); redémarrage") } self.child=None; self.stdin=None; self.stdout=None; }
        if !self.bridge_jar.exists() {
            // Un jar ABSENT ne peut pas se réparer tout seul (il vient de
            // l'installateur) : échec définitif immédiat — un seul message,
            // zéro respawn en boucle (la 12× ClassNotFoundException du P0-5).
            self.note_definitive(format!("NetflyBridge.jar introuvable à {}", self.bridge_jar.display()));
            return Err(self.definitive_error());
        }
        let now = std::time::Instant::now();
        self.starts_window.retain(|t| now.duration_since(*t).as_secs() < 60);
        if self.starts_window.len() >= 3 {
            log::warn!("pont JVM : 3 démarrages en 60 s — pause 30 s avant le prochain respawn");
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            self.starts_window.clear();
        }
        self.starts_window.push(now);
        // Commande POSSESSED (pas une référence d'une chaîne d'appels) : la
        // création par chaîne `Command::new(..).arg(..)` renvoie &mut Command
        // sur un TEMPORAIRE — liaison impossible hors d'une seule instruction
        // (E0716/E0596 vus en CI le 26/12).
        let java = self.java_binary();
        let mut cmd = Command::new(&java);
        // Forme CLASSPATH explicite (P0-5 étape 2) : `java -cp <jar> <Main>` —
        // plus de dépendance au manifeste du fat-jar. Un seul chemin de jar,
        // aucun séparateur `;`/`:` à gérer (classpath mono-entrée).
        log::info!("[jvm] démarrage du pont : {} -cp {} {}", java.display(), self.bridge_jar.display(), BRIDGE_MAIN_CLASS);
        cmd.arg("-cp").arg(&self.bridge_jar).arg(BRIDGE_MAIN_CLASS).current_dir(&self.data_dir)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true);
        #[cfg(windows)]
        { cmd.creation_flags(0x0800_0000); } // CREATE_NO_WINDOW (P0-5)
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.note_failure(format!("spawn impossible ({}): {e}", java.display()));
                return Err(format!("could not start JVM bridge ({}): {e}", java.display()));
            }
        };
        self.stdin=Some(child.stdin.take().ok_or("JVM bridge stdin unavailable")?); self.stdout=Some(BufReader::new(child.stdout.take().ok_or("JVM bridge stdout unavailable")?)); self.child=Some(child); Ok(())
    }
    async fn reset_process(&mut self) { if let Some(child)=self.child.as_mut(){let _=child.kill().await;} self.child=None;self.stdin=None;self.stdout=None; }

    /// Un échange JVM a RÉUSSI : la machine à échecs repart de zéro.
    fn note_success(&mut self) { self.boot_failures = 0; }

    /// Un échange a échoué (spawn mort, stdout fermé…) — comptabilise l'essai.
    /// 3 échecs consécutifs = échec DÉFINITIF : un seul message clair
    /// (log + événement `jvm-bridge-dead` → toast PWA), plus AUCUN respawn.
    fn note_failure(&mut self, why: String) {
        if self.definitive { return; }
        self.boot_failures += 1;
        log::error!("[jvm] échec du pont {}/3 : {}", self.boot_failures, why);
        if self.boot_failures >= 3 { self.note_definitive(why); }
    }

    /// Verrouille l'état définitif et diffuse l'information UNE fois.
    fn note_definitive(&mut self, why: String) {
        if self.definitive { return; }
        self.definitive = true;
        log::error!("[jvm] ÉCHEC DÉFINITIF : {} — les extracteurs CloudStream sont désactivés sur cette installation. Réinstallez l'application (le jar vient de l'installateur : {}).", why, self.bridge_jar.display());
        let payload = serde_json::json!({
            "path": self.bridge_jar.display().to_string(),
            "reason": why,
            "hint": "Extracteurs CloudStream indisponibles sur cette installation. Réinstallez l'application.",
        });
        let _ = self.app.emit("jvm-bridge-dead", payload);
    }

    fn definitive_error(&self) -> String {
        format!("[jvm] pont JVM indisponible (échec définitif) : {} — réinstallez l'application", self.bridge_jar.display())
    }

    async fn write_request(&mut self, request:&Value)->Result<(),String>{ self.ensure_started().await?; let mut line=serde_json::to_vec(request).map_err(|e|e.to_string())?;line.push(b'\n');let stdin=self.stdin.as_mut().ok_or("JVM bridge stdin unavailable")?;stdin.write_all(&line).await.map_err(|e|format!("write to JVM bridge failed: {e}"))?;stdin.flush().await.map_err(|e|format!("flush JVM bridge failed: {e}")) }
    async fn read_message(&mut self)->Result<Value,String>{let stdout=self.stdout.as_mut().ok_or("JVM bridge stdout unavailable")?;let mut line=String::new();let n=stdout.read_line(&mut line).await.map_err(|e|e.to_string())?;if n==0{return Err("JVM bridge closed stdout unexpectedly".into());}serde_json::from_str(line.trim_end()).map_err(|e|format!("malformed JVM bridge response: {e}"))}
    async fn send_once(&mut self,request:&Value)->Result<BridgeResponse,String>{self.write_request(request).await?;loop{let message=self.read_message().await?;if message.get("event").is_some(){continue;}return serde_json::from_value(message).map_err(|e|format!("invalid JVM bridge response: {e}"));}}
    async fn send(&mut self,request:Value)->Result<BridgeResponse,String>{
        if self.definitive { return Err(self.definitive_error()); }
        match self.send_once(&request).await {
            Ok(r) => { self.note_success(); Ok(r) }
            Err(first) => {
                log::warn!("requête pont JVM en échec ({first}); nouvel essai");
                self.reset_process().await;
                match self.send_once(&request).await {
                    Ok(r) => { self.note_success(); Ok(r) }
                    Err(second) => {
                        self.note_failure(format!("{first}; retry failed: {second}"));
                        Err(format!("{first}; retry failed: {second}"))
                    }
                }
            }
        }
    }
    async fn send_streamed(&mut self,request:Value,app:&AppHandle)->Result<BridgeResponse,String>{self.write_request(&request).await?;loop{let message=self.read_message().await?;if let Some(event)=message.get("event").and_then(Value::as_str){let _=app.emit("cloudstream-search-result",message.clone());log::debug!("événement de recherche CloudStream diffusé : {event}");continue;}return serde_json::from_value(message).map_err(|e|format!("invalid JVM bridge response: {e}"));}}
}

#[tauri::command] pub async fn jvm_bridge_health(app:AppHandle,state:State<'_,AppState>)->Result<BridgeResponse,String>{
    #[cfg(target_os="android")]
    {
        // Android : moteur dex natif (DexClassLoader + library-android), via le
        // plugin netflyplayer. Même forme de réponse que le pont desktop.
        let raw=tauri_plugin_netflyplayer::cs3_mobile(&app,"cs3Health",serde_json::json!({})).await?;
        return Ok(BridgeResponse{ok:raw.get("ok").and_then(Value::as_bool).unwrap_or(true),id:Some("health".into()),result:Some(raw.get("result").cloned().unwrap_or(Value::Null)),error:None});
    }
    #[cfg(not(target_os="android"))]
    { let _=&app; state.jvm.lock().await.send(serde_json::json!({"id":"health","action":"health"})).await }
}
#[tauri::command] pub async fn jvm_invoke_plugin(app:AppHandle,state:State<'_,AppState>,plugin_path:String,class_name:String,action:String,args:Value)->Result<BridgeResponse,String>{
    #[cfg(target_os="android")]
    {
        let args_json=serde_json::to_string(&args).map_err(|e|e.to_string())?;
        let raw=tauri_plugin_netflyplayer::cs3_mobile(&app,"cs3Invoke",serde_json::json!({"pluginPath":plugin_path,"className":class_name,"method":action,"argsJson":args_json})).await?;
        return Ok(BridgeResponse{ok:raw.get("ok").and_then(Value::as_bool).unwrap_or(false),id:Some(format!("plugin-{class_name}-{action}")),result:Some(raw.get("result").cloned().unwrap_or(Value::Null)),error:None});
    }
    #[cfg(not(target_os="android"))]
    { let _=&app; state.jvm.lock().await.send(serde_json::json!({"id":format!("plugin-{class_name}-{action}"),"action":"invoke","pluginPath":plugin_path,"className":class_name,"method":action,"args":args})).await }
}
/// Recherche multi-plugins. `timeout_ms` : borne par plugin (5000 ms par
/// défaut). Sur Android le PREMIER search inclut la création de la session
/// dex (purge odex + dex2oat + load()) — sur émulateur, 5 s ne suffisent pas
/// (E2E « recherche .cs3 : 0 résultat ») : le PWA/E2E peut passer une borne
/// plus large, plafonnée à 30 000 ms côté moteur.
#[tauri::command] pub async fn jvm_search_plugins(app:AppHandle,state:State<'_,AppState>,plugins:Value,query:String,timeout_ms:Option<u64>)->Result<BridgeResponse,String>{
    let timeout_ms=timeout_ms.unwrap_or(5000).clamp(500,30000);
    #[cfg(target_os="android")]
    {
        // Android : recherche parallèle dans le moteur dex, puis diffusion de
        // chaque plugin avec l'ENVELOPPE du pont desktop ({event:"plugin-result",
        // timestamp, data:{plugin, results:[...]}}) — le PWA écoute
        // 'cloudstream-search-result' et lit payload.data.results[].data||url.
        let plugins_json=serde_json::to_string(&plugins).map_err(|e|e.to_string())?;
        let raw=tauri_plugin_netflyplayer::cs3_mobile(&app,"cs3Search",serde_json::json!({"pluginsJson":plugins_json,"query":query,"timeoutMs":timeout_ms})).await?;
        let ts=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_millis() as i64).unwrap_or(0);
        if let Some(list)=raw.get("plugins").and_then(Value::as_array){
            for p in list{
                let evt=serde_json::json!({"event":"plugin-result","timestamp":ts,"data":p});
                let _=app.emit("cloudstream-search-result",evt);
            }
        }
        return Ok(BridgeResponse{ok:true,id:Some(format!("search-{query}")),result:Some(raw),error:None});
    }
    #[cfg(not(target_os="android"))]
    { let _=&app; state.jvm.lock().await.send_streamed(serde_json::json!({"id":format!("search-{query}"),"action":"searchMany","plugins":plugins,"query":query,"timeoutMs":timeout_ms}),&app).await }
}

/// Extracts a direct stream from ANY url (embed/iframe) via the library's
/// built-in extractor registry (Uqload, Dood, Voe, ...) — applied to the
/// non-plugin sources so nothing stays a bare embed if an extractor matches.
/// `plugin_path`/`class_name` are ignored: the extractors ship with the
/// library itself (desktop fat-jar / Android library-android).
#[tauri::command] pub async fn jvm_extract_url(app:AppHandle,state:State<'_,AppState>,url:String,referer:Option<String>)->Result<BridgeResponse,String>{
    #[cfg(target_os="android")]
    {
        let raw=tauri_plugin_netflyplayer::cs3_mobile(&app,"cs3Extract",serde_json::json!({"url":url,"referer":referer})).await?;
        return Ok(BridgeResponse{ok:raw.get("ok").and_then(Value::as_bool).unwrap_or(false),id:Some("extractUrl".into()),result:Some(raw.get("result").cloned().unwrap_or(Value::Null)),error:None});
    }
    #[cfg(not(target_os="android"))]
    { let _=&app; state.jvm.lock().await.send(serde_json::json!({"id":"extractUrl","action":"extractUrl","url":url,"referer":referer})).await }
}

/// Runs the provider's real `loadLinks()` and returns normalized direct streams
/// as `{host, lang, quality, url, type}`. `class_name` and `provider` are optional:
/// the bridge falls back to the manifest entry class and the first provider.
#[tauri::command] pub async fn jvm_load_links(app:AppHandle,state:State<'_,AppState>,plugin_path:String,class_name:Option<String>,provider:Option<String>,data:String)->Result<BridgeResponse,String>{
    #[cfg(target_os="android")]
    {
        // Android : moteur dex natif via netflyplayer (DexClassLoader sur le
        // .cs3 + library-android en parent). Le résultat suit EXACTEMENT la
        // forme de LinkExtractor.loadLinks du pont desktop (sources[{host,url,
        // quality,lang,type}], directCount, extractorsUsed, ...).
        let raw=tauri_plugin_netflyplayer::cs3_mobile(&app,"cs3LoadLinks",serde_json::json!({"pluginPath":plugin_path,"className":class_name,"provider":provider,"data":data})).await?;
        return Ok(BridgeResponse{ok:raw.get("ok").and_then(Value::as_bool).unwrap_or(false),id:Some("loadLinks".into()),result:Some(raw.get("result").cloned().unwrap_or(Value::Null)),error:None});
    }
    #[cfg(not(target_os="android"))]
    {
        let _=&app;
        let mut req=serde_json::json!({"id":"loadLinks","action":"loadLinks","pluginPath":plugin_path,"data":data});
        if let Some(cls)=class_name{req["className"]=Value::String(cls);}
        if let Some(prov)=provider{req["provider"]=Value::String(prov);}
        state.jvm.lock().await.send(req).await
    }
}

#[cfg(test)]
mod tests {
    use super::simplify_windows_verbatim;
    use std::path::{Path, PathBuf};

    /// Preuve Kay 28/12 : la forme verbatim `\\?\C:\...` passée à `java -cp`
    /// produit ClassNotFoundException (entrée classpath ignorée). La
    /// normalisation doit la réduire à la forme DOS classique.
    #[test]
    fn verbatim_drive_is_simplified() {
        let p = Path::new(r"\\?\C:\Users\dell\AppData\Local\Netfly\resources\jvm-bridge.jar");
        assert_eq!(
            simplify_windows_verbatim(p),
            PathBuf::from(r"C:\Users\dell\AppData\Local\Netfly\resources\jvm-bridge.jar")
        );
    }

    #[test]
    fn verbatim_unc_is_simplified_to_share() {
        let p = Path::new(r"\\?\UNC\server\share\Netfly\jvm-bridge.jar");
        assert_eq!(
            simplify_windows_verbatim(p),
            PathBuf::from(r"\\server\share\Netfly\jvm-bridge.jar")
        );
    }

    /// Un chemin déjà classique passe INTACT (aucune dégradation des
    /// plateformes/installs qui n'ont pas le problème).
    #[test]
    fn classic_windows_path_is_untouched() {
        let p = Path::new(r"C:\Users\dell\AppData\Local\Netfly\resources\jvm-bridge.jar");
        assert_eq!(simplify_windows_verbatim(p), p.to_path_buf());
    }

    #[test]
    fn unix_path_is_untouched() {
        let p = Path::new("/data/ai.netfly.app/files/jvm-bridge.jar");
        assert_eq!(simplify_windows_verbatim(p), p.to_path_buf());
    }

    /// Le préfixe seul (racine verbatim) est aussi simplifié.
    #[test]
    fn verbatim_root_is_simplified() {
        let p = Path::new(r"\\?\C:\");
        assert_eq!(simplify_windows_verbatim(p), PathBuf::from(r"C:\"));
    }
}
