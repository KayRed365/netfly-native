#!/usr/bin/env python3
"""Patch du projet Gradle Android généré par Tauri (src-tauri/gen/android).

Remplace l'ancien heredoc YAML des workflows (cassé : SyntaxError à cause de
l'échappement d'un Python imbriqué dans une chaîne — runs 49052461098).
Idempotent : appelé par la CI après `tauri android init`, puis ré-appliqué à
chaque invocation Gradle par le shim gradlew (--bump-only).

Pourquoi ces patchs (logs CI build-apk, runs 49051255626 / 49052461098) :

1. Kotlin : le template Tauri (CLI 2.13) épingle kotlin-gradle-plugin 2.2.10
   en classpath root. library-android (CloudStream via JitPack) est compilé
   avec Kotlin 2.4 : ses fichiers .kotlin_module (metadata 2.4.0) sont
   illisibles par le compilateur 2.2.x — « Module was compiled with an
   incompatible version of Kotlin. The binary version of its metadata is
   2.4.0, expected version is 2.2.0 ». On passe le Kotlin Gradle Plugin à
   2.4.0 (même version que kotlin-stdlib résolue par le POM de
   library-android, donc garanti disponible sur Maven Central).

2. compileSdk : l'AAR library-android exige compileSdk >= 37
   (checkReleaseAarMetadata : « :tauri-plugin-netflyplayer is currently
   compiled against android-36 »). Le template généré est déjà à 37 ; on
   harmonise toute valeur inférieure (plugin netflyplayer, etc.).

3. Dépôts : les dépôts du projet généré sont gérés au niveau SETTINGS
   (dependencyResolutionManagement) — un bloc allprojects project-level est
   ignoré. Un init script ~/.gradle/init.gradle.kts s'applique à toutes les
   invocations Gradle (warm-up, tauri android build, fallback) et injecte
   mavenLocal (POM épinglé) puis jitpack (transitives : NiceHttp,
   NewPipeExtractor).

4. POM JitPack : un build « master-<sha>-1 » se déclare master-SNAPSHOT dans
   son POM → Gradle refuse (« inconsistent module metadata »). On télécharge
   AAR + POM en m2 local et on épingle la version dans le POM.

5. Shim gradlew : le CLI Tauri peut re-rendre les fichiers Gradle entre deux
   invocations — le shim ré-applique les bumps avant chaque invocation.

P5.10 (28/12/2026) :
6. patch_android_manifest — cleartext LOOPBACK (usesCleartextTraffic +
   network_security_config.xml limité à 127.0.0.1/localhost) : le moteur
   torrent librqbit sert http://127.0.0.1:<port>/torrents/… et la WebView
   Android répondait net::ERR_CLEARTEXT_NOT_PERMITTED (écran noir 0:00/0:00
   sur les torrents, captures 5.7/5.9).
7. patch_main_activity — pont presse-papiers NATIF window.NetflyBridge
   (@JavascriptInterface) : navigator.clipboard.readText() est bloqué
   SILENCIEUSEMENT par la WebView Android (aucun popup OS).
"""

import glob
import os
import re
import subprocess
import sys

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GEN_ANDROID = os.path.join(REPO_ROOT, 'src-tauri', 'gen', 'android')
PLUGINS_DIR = os.path.join(REPO_ROOT, 'src-tauri', 'plugins')

# == kotlin-stdlib résolu par le POM library-android (metadata 2.4.0) ==
KVER = '2.4.0'
COMPILE_SDK = '37'
# API 28 compatibility: DynamicAnimation 1.1.0 references the API-33-only
# ValueAnimator.DurationScaleChangeListener; pin the final app graph to 1.0.0.
DYNAMICANIMATION_VER = '1.0.0'
# AGP 9.6.0-alpha05 embarque kotlin-gradle-plugin 2.4.20 (>= 2.4 requis par
# library-android). AGP 9.5.x embarque 2.2.10 et c'est CETTE instance qui
# compile les sources Kotlin (builtInKotlin=false déprécié/ignoré) — d'où les
# erreurs « metadata is 2.4.0, expected version is 2.2.0 » (runs CI
# 49065412407 / 49069117419). On monte AGP.
AGP_VER = '9.6.0-alpha05'

LIB_GROUP = 'com.github.recloudstream.cloudstream'
LIB_ART = 'library-android'
LIB_VER = 'master-5024ace292-1'

# Kotlin : toutes les formes de déclaration du plugin rencontrées dans le
# template Tauri et les modules générés.
_KOTLIN_SUBS = [
    # buildscript classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.2.10")
    (re.compile(r'(kotlin-gradle-plugin:)[0-9]+\.[0-9]+(?:\.[0-9]+)?'),
     lambda m: m.group(1) + KVER),
    # plugins { id("org.jetbrains.kotlin.android") version "x.y.z" apply false }
    (re.compile(r'(org\.jetbrains\.kotlin\.android"\s*version\s*")[0-9][^"]*(")'),
     lambda m: m.group(1) + KVER + m.group(2)),
    (re.compile(r'(kotlin\("android"\)\s*version\s*")[0-9][^"]*(")'),
     lambda m: m.group(1) + KVER + m.group(2)),
    # gradle.properties / ext: kotlinVersion=2.2.10
    (re.compile(r'(?i)(kotlin\.?version\s*[=:]\s*["\']?)[0-9][0-9.]+'),
     lambda m: m.group(1) + KVER),
]

# compileSdk : Kotlin DSL (`compileSdk = 36`) et Groovy (`compileSdkVersion 36`).
# On ne remonte jamais vers le bas : seule une valeur < 37 est relevée.
_AGP_SUBS = [
    # buildscript classpath("com.android.tools.build:gradle:9.5.2") (root)
    # et buildSrc implementation("com.android.tools.build:gradle:9.5.2")
    (re.compile(r'(com\.android\.tools\.build:gradle:)[0-9][0-9A-Za-z.\-]*'),
     lambda m: m.group(1) + AGP_VER),
]

_COMPILE_SDK_SUBS = [
    (re.compile(r'\b(compileSdk)\s*=\s*"?(3[0-6]|[12][0-9])\b"?'),
     lambda m: m.group(1) + ' = ' + COMPILE_SDK),
    (re.compile(r'\b(compileSdkVersion)\s+(3[0-6]|[12][0-9])\b'),
     lambda m: m.group(1) + ' ' + COMPILE_SDK),
]


def gradle_files():
    """Fichiers Gradle du projet généré + des plugins Android committés."""
    files = set()
    if os.path.isdir(GEN_ANDROID):
        for pat in ('**/*.gradle.kts', '**/*.gradle'):
            files.update(glob.glob(os.path.join(GEN_ANDROID, pat), recursive=True))
    if os.path.isdir(PLUGINS_DIR):
        for pat in ('**/*.gradle.kts', '**/*.gradle'):
            files.update(glob.glob(os.path.join(PLUGINS_DIR, pat), recursive=True))
    return sorted(f for f in files if os.path.isfile(f))


def install_m2():
    """library-android (AAR + POM épinglé) en m2 local."""
    if os.environ.get('NETFLY_SKIP_M2') == '1':
        print('m2: skipped (NETFLY_SKIP_M2=1)')
        return
    d = os.path.join(os.path.expanduser('~'), '.m2', 'repository',
                     LIB_GROUP.replace('.', '/'), LIB_ART, LIB_VER)
    os.makedirs(d, exist_ok=True)
    aar = os.path.join(d, '%s-%s.aar' % (LIB_ART, LIB_VER))
    pom = os.path.join(d, '%s-%s.pom' % (LIB_ART, LIB_VER))
    base = ('https://jitpack.io/' + LIB_GROUP.replace('.', '/') + '/' +
            LIB_ART + '/' + LIB_VER + '/' + LIB_ART + '-' + LIB_VER)
    for path, ext in ((aar, 'aar'), (pom, 'pom')):
        if os.path.exists(path) and os.path.getsize(path) > 0:
            continue
        tmp = path + '.tmp'
        subprocess.run(
            ['curl', '-fL', '--retry', '6', '--retry-all-errors',
             '--retry-delay', '10', '--max-time', '300', '-o', tmp,
             '%s.%s' % (base, ext)],
            check=True)
        if ext == 'pom':
            # Le POM jitpack d'un build master se déclare master-SNAPSHOT :
            # Gradle refuse ('inconsistent module metadata'). On épingle.
            with open(tmp, encoding='utf-8') as fh:
                s = fh.read().replace('master-SNAPSHOT', LIB_VER)
            with open(path, 'w', encoding='utf-8') as fh:
                fh.write(s)
            os.remove(tmp)
        else:
            os.replace(tmp, path)
    print('m2: %s:%s:%s installé (POM épinglé)' % (LIB_GROUP, LIB_ART, LIB_VER))


def write_init_script():
    """Init script Gradle : dépôts + FORCE de la version Kotlin.

    Deux raisons d'un init script plutôt que de patcher les fichiers du
    projet généré (le shim gradlew) :
    - le CLI Tauri RÉ-GÉNÈRE gen/android (gradlew compris, template 2.2.10
      restauré) juste avant d'invoquer Gradle : le shim est bypassé et le
      configuration-cache rejoue ensuite la config 2.2.x pour toutes les
      invocations suivantes (run 49063817212 : compileReleaseKotlin avec
      le compilateur 2.2.0 malgré le bump) ;
    - l'init script s'applique à TOUTES les invocations, avant l'évaluation
      des build scripts : la force s'applique donc à la première comme aux
      suivantes.
    """
    gradle_dir = os.path.join(os.path.expanduser('~'), '.gradle')
    os.makedirs(gradle_dir, exist_ok=True)
    # Nettoyage de l'ancien init .kts (contenu remplacé par ce fichier .gradle).
    for stale in ('init.gradle.kts',):
        stale_path = os.path.join(gradle_dir, stale)
        if os.path.exists(stale_path):
            os.remove(stale_path)
    init = os.path.join(gradle_dir, 'init.gradle')
    groovy = """// Écrit par scripts/android_gradle_patch.py (build-apk / e2e-android).
// 1. Dépôts : mavenLocal (library-android épinglé) + jitpack, injectés au
//    niveau settings pour toutes les invocations Gradle.
gradle.settingsEvaluated { settings ->
    settings.dependencyResolutionManagement {
        repositories {
            mavenLocal()
            maven { url 'https://jitpack.io' }
        }
    }
}

// 2. Force le Kotlin Gradle Plugin sur @@KVER@@ sur le buildscript de
//    TOUS les projets (le template Tauri épingle 2.2.10 et le CLI le
//    ré-écrit à chaque build) ; library-android est compilée avec
//    Kotlin @@KVER@@ (metadata 2.4.0 illisible par 2.2.x).
gradle.projectsLoaded {
    println 'NETFLY-INIT: projectsLoaded — force KGP @@KVER@@'
    rootProject.allprojects { proj ->
        proj.buildscript.configurations.all { configuration ->
            configuration.resolutionStrategy {
                force 'org.jetbrains.kotlin:kotlin-gradle-plugin:@@KVER@@'
                force 'org.jetbrains.kotlin:kotlin-gradle-plugin-api:@@KVER@@'
            }
        }
        // Force the generated :app runtime graph too; declaring 1.0.0 only
        // in the plugin library would still allow a newer transitive version.
        proj.configurations.configureEach { configuration ->
            configuration.resolutionStrategy.force(
                'androidx.dynamicanimation:dynamicanimation:@@DYNAMICANIMATION_VER@@'
            )
        }
    }
    // Preuve de la version réellement résolue : listener afterResolve (pas de
    // pré-résolution eager — résoudre le classpath AVANT l'évaluation du
    // buildscript root lèverait « Cannot mutate the dependencies of
    // configuration 'classpath' », run 49067344915).
    rootProject.buildscript.configurations.matching { it.name == 'classpath' }.all { configuration ->
        configuration.incoming.afterResolve { res ->
            res.dependencies.each { dep ->
                def s = dep.toString()
                if (s.contains('kotlin')) {
                    println 'NETFLY-INIT classpath: ' + s
                }
            }
        }
    }
}
""".replace('@@KVER@@', KVER).replace('@@DYNAMICANIMATION_VER@@', DYNAMICANIMATION_VER)
    with open(init, 'w', encoding='utf-8') as fh:
        fh.write(groovy)
    print('init script écrit :', init)


def write_settings_stub():
    """Stub tauri.settings.gradle pour que le warm-up atteigne buildSrc.

    Le fichier n'est écrit par tauri-build que pendant la compilation Rust
    android (generate_gradle_files). Sans lui, le warm-up échoue à
    l'évaluation des settings et ne pré-résout jamais les dépendances de
    buildSrc (kotlin-dsl / kotlin-stdlib 2.4.21) — Maven Central répond
    429 aux runners GitHub, le build réel n'a alors qu'une seule tentative.
    generate_gradle_files réécrit le vrai fichier pendant la compile Rust.
    """
    p = os.path.join(GEN_ANDROID, 'tauri.settings.gradle')
    if not os.path.exists(p):
        with open(p, 'w', encoding='utf-8') as fh:
            fh.write(
                '// Stub écrit par scripts/android_gradle_patch.py : permet au warm-up\n'
                '// (4 tentatives) de configurer buildSrc et de pré-résoudre kotlin-dsl.\n'
                '// generate_gradle_files réécrit ce fichier pendant la compile Rust.\n'
            )
        print('stub tauri.settings.gradle écrit')
    # Second fichier généré par generate_gradle_files : appliqué par
    # app/build.gradle.kts (ligne ~83). Sans lui le warm-up échoue au
    # configure de :app avant d'avoir pré-résolu les dépendances.
    app_stub = os.path.join(GEN_ANDROID, 'app', 'tauri.build.gradle.kts')
    if not os.path.exists(app_stub):
        os.makedirs(os.path.dirname(app_stub), exist_ok=True)
        with open(app_stub, 'w', encoding='utf-8') as fh:
            fh.write(
                '// Stub écrit par scripts/android_gradle_patch.py : permet au warm-up\n'
                '// de configurer :app. generate_gradle_files réécrit ce fichier avec\n'
                '// les vraies dépendances (lifecycle-process, tauri-android...) pendant\n'
                '// la compile Rust.\n'
            )
        print('stub app/tauri.build.gradle.kts écrit')


def bump_files():
    """Kotlin -> KVER, compileSdk -> 37 dans tous les fichiers Gradle."""
    changed = 0
    for gp in gradle_files():
        with open(gp, encoding='utf-8', errors='ignore') as fh:
            gs = fh.read()
        orig = gs
        for rx, sub in _KOTLIN_SUBS + _AGP_SUBS + _COMPILE_SDK_SUBS:
            gs = rx.sub(sub, gs)
        if gs != orig:
            with open(gp, 'w', encoding='utf-8') as fh:
                fh.write(gs)
            changed += 1
            rel = os.path.relpath(gp, REPO_ROOT)
            print('bump:', rel)
    print('bump kotlin %s / compileSdk %s : %d fichier(s) modifié(s)'
          % (KVER, COMPILE_SDK, changed))
    return changed


# Dépôts : le projet généré déclare ses propres repositories au niveau
# PROJET (root build.gradle.kts : allprojects + buildscript). En mode
# PREFER_PROJECT (défaut), ces dépôts project-level écrasent ceux du
# settings/init script — run 49062555404 : « Could not find
# library-android… Searched in: dl.google.com, repo.maven.apache.org »
# alors que mavenLocal+jitpack étaient déclarés dans l'init script.
# On injecte donc mavenLocal + jitpack DIRECTEMENT dans chaque bloc
# repositories du projet généré qui en manque.

def patch_repositories():
    """Injecte mavenLocal + jitpack dans chaque bloc repositories project."""
    changed = 0
    for gp in gradle_files():
        with open(gp, encoding='utf-8', errors='ignore') as fh:
            lines = fh.readlines()
        out = []
        touched = False
        i = 0
        while i < len(lines):
            ln = lines[i]
            out.append(ln)
            m = re.match(r'^(\s*)repositories\s*\{\s*$', ln)
            if m:
                depth = 1
                j = i + 1
                block_end = None
                while j < len(lines):
                    depth += lines[j].count('{') - lines[j].count('}')
                    if depth <= 0:
                        block_end = j
                        break
                    j += 1
                if block_end is not None:
                    block = ''.join(lines[i:block_end + 1])
                    if (('mavenCentral()' in block or 'google()' in block)
                            and 'jitpack.io' not in block
                            and 'mavenLocal()' not in block):
                        indent = m.group(1) + '    '
                        out.append(indent + 'mavenLocal()\n')
                        out.append(indent + 'maven(url = "https://jitpack.io")\n')
                        touched = True
                        print('repos +:', os.path.relpath(gp, REPO_ROOT))
            i += 1
        if touched:
            with open(gp, 'w', encoding='utf-8') as fh:
                fh.writelines(out)
            changed += 1
    print('patch repositories : %d fichier(s) modifié(s)' % changed)
    return changed


def install_shim():
    """gradlew -> gradlew.real + shim qui ré-applique les bumps à chaque appel."""
    gw = os.path.join(GEN_ANDROID, 'gradlew')
    real = gw + '.real'
    if not os.path.exists(gw):
        print('shim: gradlew absent (init pas encore passé)')
        return
    with open(gw, encoding='utf-8', errors='ignore') as fh:
        content = fh.read()
    is_shim = 'android_gradle_patch.py' in content
    if not is_shim:
        # gradlew est le wrapper réel (init ou re-généré par le CLI Tauri)
        os.replace(gw, real)
    shim = (
        '#!/bin/sh\n'
        '# Shim installé par scripts/android_gradle_patch.py : le CLI Tauri\n'
        '# peut re-générer les fichiers Gradle entre deux invocations — on\n'
        '# ré-applique les bumps (Kotlin %s / compileSdk %s) avant chaque\n'
        '# invocation de Gradle.\n'
        'python3 "%s" --bump-only >> "%s" 2>&1 || true\n'
        'exec "%s" "$@"\n'
    ) % (KVER, COMPILE_SDK, os.path.abspath(__file__),
         os.environ.get('LOG', os.path.join(GEN_ANDROID, '.bump-only.log')),
         os.path.abspath(real))
    with open(gw, 'w', encoding='utf-8') as fh:
        fh.write(shim)
    os.chmod(gw, 0o755)
    if os.path.exists(real):
        os.chmod(real, 0o755)
    print('shim gradlew installé :', gw)


def patch_android_manifest():
    """P5.10 B-1.3 : autorise le cleartext LOOPBACK (127.0.0.1 / localhost).

    Le moteur torrent librqbit sert son flux Range sur
    http://127.0.0.1:<port>/torrents/<id>/stream/<n> — en HTTP CLAIR. La
    politique Android par défaut (cleartext interdit depuis API 28) répond
    net::ERR_CLEARTEXT_NOT_PERMITTED : écran noir 0:00/0:00 sur TOUTES les
    lectures torrent APK (captures utilisateur 5.7/5.9).

    gen/android est EFFACÉ et régénéré par `tauri android init` à chaque
    build CI : le patch vit DONC dans ce script (ré-appliqué après init par
    build-apk/e2e-android, puis à chaque invocation Gradle via le shim
    --bump-only au cas où le CLI régénérerait le manifeste).

    Portée SÉCURITÉ : cleartext limité au loopback via
    network_security_config.xml (base-config=false) — aucun domaine public
    n'est autorisé en clair.
    """
    m = os.path.join(GEN_ANDROID, 'app', 'src', 'main', 'AndroidManifest.xml')
    if not os.path.isfile(m):
        print('manifest: absent (init pas encore passé)')
        return
    with open(m, encoding='utf-8') as fh:
        s = fh.read()
    orig = s
    if 'usesCleartextTraffic' not in s:
        mtag = re.search(r'<application\b', s)
        if mtag:
            s = s[:mtag.end()] + '\n        android:usesCleartextTraffic="true"' + s[mtag.end():]
            print('manifest: + usesCleartextTraffic="true"')
    if 'networkSecurityConfig' not in s:
        mtag = re.search(r'<application\b', s)
        if mtag:
            s = s[:mtag.end()] + '\n        android:networkSecurityConfig="@xml/network_security_config"' + s[mtag.end():]
            print('manifest: + networkSecurityConfig="@xml/network_security_config"')
    res_xml = os.path.join(GEN_ANDROID, 'app', 'src', 'main', 'res', 'xml')
    os.makedirs(res_xml, exist_ok=True)
    nsc = os.path.join(res_xml, 'network_security_config.xml')
    if not os.path.isfile(nsc):
        with open(nsc, 'w', encoding='utf-8') as fh:
            fh.write(
                '<?xml version="1.0" encoding="utf-8"?>\n'
                '<!-- P5.10 B-1.3 : cleartext limité au LOOPBACK (moteur\n'
                '     torrent librqbit sur 127.0.0.1). Jamais de cleartext\n'
                '     public : base-config reste false. -->\n'
                '<network-security-config>\n'
                '    <base-config cleartextTrafficPermitted="false">\n'
                '        <trust-anchors>\n'
                '            <certificates src="system" />\n'
                '        </trust-anchors>\n'
                '    </base-config>\n'
                '    <domain-config cleartextTrafficPermitted="true">\n'
                '        <domain includeSubdomains="false">127.0.0.1</domain>\n'
                '        <domain includeSubdomains="false">localhost</domain>\n'
                '        <domain includeSubdomains="false">10.0.2.2</domain>\n'
                '    </domain-config>\n'
                '</network-security-config>\n'
            )
        print('network_security_config.xml écrit (loopback uniquement)')
    if s != orig:
        with open(m, 'w', encoding='utf-8') as fh:
            fh.write(s)
        print('AndroidManifest.xml patché (cleartext loopback)')
    else:
        print('manifest: déjà à jour')


def patch_main_activity():
    """P5.10 B-6 : pont presse-papiers NATIF (@JavascriptInterface).

    La WebView Android bloque navigator.clipboard.readText() SILENCIEUSEMENT
    (aucun popup OS, politique différente de Chrome) — « il n'y a toujours
    aucun pop-up pour dire autoriser le copier-coller ». Le pont Java
    window.NetflyBridge.readClipboard() lit le ClipboardManager système
    directement, sans permission runtime ni popup.

    Hook : WryActivity (père de TauriActivity) expose
    `open fun onWebViewCreate(webView: WebView)` (source wry/dev) — override
    avec la signature exacte, addJavascriptInterface injecté dans TOUTES les
    pages (PWA Railway incluse).

    gen/android est régénéré par `tauri android init` à chaque build CI : le
    patch vit ici, ré-appliqué après init et via le shim --bump-only.
    Idempotent : ne réécrit que si le pont est absent.
    """
    mains = glob.glob(os.path.join(GEN_ANDROID, 'app', 'src', 'main', 'java', '**', 'MainActivity.kt'), recursive=True)
    if not mains:
        print('MainActivity.kt: absent (init pas encore passé)')
        return
    p = mains[0]
    with open(p, encoding='utf-8') as fh:
        s = fh.read()
    if 'NetflyBridge' in s:
        print('MainActivity.kt: pont presse-papiers déjà présent')
        return
    # 1) imports requis (idempotent)
    imports_needed = [
        'import android.content.ClipboardManager',
        'import android.content.Context',
        'import android.webkit.WebView',
    ]
    pm = re.search(r'^(\s*package\s+\S+\s*)$', s, re.M)
    if pm:
        add = '\n'.join(i for i in imports_needed if i not in s)
        if add:
            s = s[:pm.end()] + '\n\n' + add + s[pm.end():]
    # 2) override onWebViewCreate dans le corps de MainActivity
    cls = re.search(r'class\s+MainActivity\s*:\s*TauriActivity\s*\(\s*\)\s*\{', s)
    override_block = '''
    // P5.10 B-6 : expose window.NetflyBridge à la PWA chargée dans la WebView
    // — navigator.clipboard.readText() est bloqué silencieusement par la
    // WebView Android (aucun popup OS). Lecture directe ClipboardManager.
    override fun onWebViewCreate(webView: WebView) {
        super.onWebViewCreate(webView)
        webView.addJavascriptInterface(NetflyBridge(this), "NetflyBridge")
    }
'''
    if cls:
        s = s[:cls.end()] + override_block + s[cls.end():]
    else:
        print('!! classe MainActivity non trouvée — pont non injecté')
        return
    # 3) classe du pont, en fin de fichier
    bridge = '''
/** P5.10 B-6 — pont presse-papiers exposé sous window.NetflyBridge.
 *  readClipboard() est appelé SYNCHRONE depuis la PWA (Torrent.tsx) ; les
 *  méthodes @JavascriptInterface tournent sur un thread de fond — le
 *  ClipboardManager reste lisible hors UI thread. */
class NetflyBridge(private val ctx: Context) {
    @android.webkit.JavascriptInterface
    fun readClipboard(): String? {
        return try {
            val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            val clip = cm?.primaryClip ?: return null
            if (clip.itemCount == 0) null else clip.getItemAt(0)?.coerceToText(ctx)?.toString()
        } catch (e: Exception) {
            null
        }
    }
}
'''
    s = s.rstrip() + '\n' + bridge
    with open(p, 'w', encoding='utf-8') as fh:
        fh.write(s)
    print('MainActivity.kt : pont presse-papiers NetflyBridge injecté')


def main():
    if '--bump-only' in sys.argv[1:]:
        bump_files()
        patch_repositories()
        patch_android_manifest()
        patch_main_activity()
        return
    print('== android_gradle_patch ==')
    install_m2()
    write_init_script()
    bump_files()
    patch_repositories()
    patch_android_manifest()
    patch_main_activity()
    write_settings_stub()
    install_shim()


if __name__ == '__main__':
    main()
