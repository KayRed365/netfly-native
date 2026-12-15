#!/usr/bin/env bash
# Télécharge library-jvm (CloudStream) + dépendances runtime pour valider
# l'extraction en local (Runner) ou dans la CI (workflow resolver-jar).
# Aucune sortie ne contient de secret.
set -euo pipefail
# Chemin par défaut : libs/ du projet, quel que soit l'environnement
# (CI GitHub : resolver-jvm/libs ; sandbox local : même arborescence).
OUT="${RESOLVER_LIBS_DIR:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/libs}"
mkdir -p "$OUT"
cd "$OUT"
CS_VERSION="${CLOUDSTREAM_LIBRARY_VERSION:-master-5024ace292-1}"
CS_BASE="https://jitpack.io/com/github/recloudstream/cloudstream/library-jvm"

dl() { # url -> fichier ; -f pour échouer visiblement
  local url="$1" out="$2"
  if [[ -s "$out" ]]; then echo "ok (cache) $out"; return 0; fi
  curl -fL --silent --show-error --retry 4 --retry-delay 8 --connect-timeout 30 --max-time 600 -o "$out" "$url" \
    && echo "ok $out ($(wc -c < "$out" | tr -d ' ') o)" || echo "ECHEC $url"
}

dl "$CS_BASE/$CS_VERSION/library-jvm-$CS_VERSION.jar" cloudstream-library.jar
# Maven Central
MC=https://repo1.maven.org/maven2
dl "$MC/org/jetbrains/kotlin/kotlin-stdlib/2.4.0/kotlin-stdlib-2.4.0.jar" kotlin-stdlib.jar
dl "$MC/org/jetbrains/kotlin/kotlin-reflect/2.4.0/kotlin-reflect-2.4.0.jar" kotlin-reflect.jar
dl "$MC/org/jetbrains/kotlinx/kotlinx-coroutines-core-jvm/1.11.0/kotlinx-coroutines-core-jvm-1.11.0.jar" kotlinx-coroutines-core-jvm.jar
dl "$MC/org/jetbrains/kotlinx/kotlinx-serialization-json-jvm/1.11.0/kotlinx-serialization-json-jvm-1.11.0.jar" kotlinx-serialization-json-jvm.jar
dl "$MC/org/jetbrains/kotlinx/kotlinx-serialization-core-jvm/1.11.0/kotlinx-serialization-core-jvm-1.11.0.jar" kotlinx-serialization-core-jvm.jar
dl "$MC/org/jetbrains/kotlinx/atomicfu-jvm/0.33.0/atomicfu-jvm-0.33.0.jar" atomicfu-jvm.jar
dl "$MC/org/jetbrains/kotlinx/kotlinx-datetime-jvm/0.8.0/kotlinx-datetime-jvm-0.8.0.jar" kotlinx-datetime-jvm.jar
dl "$MC/org/jetbrains/kotlinx/kotlinx-io-core-jvm/0.9.1/kotlinx-io-core-jvm-0.9.1.jar" kotlinx-io-core-jvm.jar
dl "$MC/org/jetbrains/kotlinx/kotlinx-io-bytestring-jvm/0.9.1/kotlinx-io-bytestring-jvm-0.9.1.jar" kotlinx-io-bytestring-jvm.jar
dl "$MC/com/fleeksoft/ksoup/ksoup-jvm/0.2.6/ksoup-jvm-0.2.6.jar" ksoup-jvm.jar
dl "$MC/io/ktor/ktor-http-jvm/3.5.0/ktor-http-jvm-3.5.0.jar" ktor-http-jvm.jar
dl "$MC/io/ktor/ktor-utils-jvm/3.5.0/ktor-utils-jvm-3.5.0.jar" ktor-utils-jvm.jar
dl "$MC/io/ktor/ktor-io-jvm/3.5.0/ktor-io-jvm-3.5.0.jar" ktor-io-jvm.jar
dl "$MC/org/jsoup/jsoup/1.22.1/jsoup-1.22.1.jar" jsoup.jar
dl "$MC/com/fasterxml/jackson/module/jackson-module-kotlin/2.13.1/jackson-module-kotlin-2.13.1.jar" jackson-module-kotlin.jar
dl "$MC/com/fasterxml/jackson/core/jackson-databind/2.13.1/jackson-databind-2.13.1.jar" jackson-databind.jar
dl "$MC/com/fasterxml/jackson/core/jackson-core/2.13.1/jackson-core-2.13.1.jar" jackson-core.jar
dl "$MC/com/fasterxml/jackson/core/jackson-annotations/2.13.1/jackson-annotations-2.13.1.jar" jackson-annotations.jar
dl "$MC/org/mozilla/rhino/1.8.1/rhino-1.8.1.jar" rhino.jar
# QA (2026-12) : le set complet des providers cryptography est nécessaire pour
# CHARGER le registre (ExtractorApiKt.<clinit> -> Rabbitstream -> provider).
# provider-jdk-jvm enregistre le provider JDK via SPI ; sans lui le registre
# ne monte pas (« No providers registered »).
dl "$MC/dev/whyoleg/cryptography/cryptography-core-jvm/0.6.0/cryptography-core-jvm-0.6.0.jar" cryptography-core-jvm.jar
dl "$MC/dev/whyoleg/cryptography/cryptography-provider-base-jvm/0.6.0/cryptography-provider-base-jvm-0.6.0.jar" cryptography-provider-base-jvm.jar
dl "$MC/dev/whyoleg/cryptography/cryptography-provider-jdk-jvm/0.6.0/cryptography-provider-jdk-jvm-0.6.0.jar" cryptography-provider-jdk-jvm.jar
dl "$MC/dev/whyoleg/cryptography/cryptography-provider-optimal-jvm/0.6.0/cryptography-provider-optimal-jvm-0.6.0.jar" cryptography-provider-optimal-jvm.jar
dl "$MC/dev/whyoleg/cryptography/cryptography-random-jvm/0.6.0/cryptography-random-jvm-0.6.0.jar" cryptography-random-jvm.jar
# QA (2026-12) : androidx annotation-jvm N'EST PAS sur Maven Central (404
# vérifié en CI) — l'artefact vit sur le Google Maven. La 1.10.0 n'existe pas
# non plus ; la version réellement utilisée est 1.9.1 (cf. README « Versions »).
dl "https://dl.google.com/dl/android/maven2/androidx/annotation/annotation-jvm/1.9.1/annotation-jvm-1.9.1.jar" annotation-jvm.jar
dl "$MC/org/slf4j/slf4j-api/2.0.13/slf4j-api-2.0.13.jar" slf4j-api.jar
# JitPack (NiceHttp + NewPipeExtractor)
dl "https://jitpack.io/com/github/Blatzar/NiceHttp/0.4.18/NiceHttp-0.4.18.jar" NiceHttp.jar
dl "https://jitpack.io/com/github/teamnewpipe/NewPipeExtractor/v0.26.3/NewPipeExtractor-v0.26.3.jar" NewPipeExtractor.jar
# Dépendances transitives de NiceHttp / NewPipeExtractor (okhttp coroutines + Rhino pour JS)
# QA Phase 5.2 (2026-12) : library-jvm est compilé contre okhttp 5-alpha — son
# code référence okhttp3.internal._UtilCommonKt, absent de la 4.12.0. Avec la
# 4.12.0, TOUS les extracteurs passant par les internals okhttp (Voe, Filemoon,
# etc.) échouaient en NoClassDefFoundError — cause racine du « toutes les
# chaînes ont échoué » côté prod pour ces familles. La 5.0.0-alpha.14 est la
# version d'alignement de library-jvm master-5024ace292-1.
# JAMAIS de cache pour okhttp : un okhttp.jar périmé committé = jar reconstruit
# contre 5-alpha mais exécuté avec la 4.12.0 = NoClassDefFoundError en prod.
# Échec DUR si le téléchargement rate (pas de jar silencieusement faux).
rm -f okhttp.jar
curl -fL --silent --show-error --retry 4 --retry-delay 8 --connect-timeout 30 --max-time 600 \
  -o okhttp.jar "$MC/com/squareup/okhttp3/okhttp/5.0.0-alpha.14/okhttp-5.0.0-alpha.14.jar" \
  && echo "ok okhttp.jar 5.0.0-alpha.14 ($(wc -c < okhttp.jar | tr -d ' ') o)"
dl "$MC/com/squareup/okio/okio-jvm/3.9.0/okio-jvm-3.9.0.jar" okio-jvm.jar
dl "$MC/com/squareup/okio/okio/3.9.0/okio-3.9.0.jar" okio.jar
dl "$MC/com/google/code/gson/gson/2.11.0/gson-2.11.0.jar" gson.jar
dl "$MC/com/fasterxml/jackson/dataformat/jackson-dataformat-cbor/2.13.1/jackson-dataformat-cbor-2.13.1.jar" jackson-dataformat-cbor.jar
echo "--- inventaire"
ls -la "$OUT" | awk '{print $5, $9}' | tail -n +2
