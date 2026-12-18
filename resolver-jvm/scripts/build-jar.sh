#!/usr/bin/env bash
# Reconstruit resolver.jar à partir des sources (les jars de libs/ sont commités).
# Pour reconstruire libs/ entièrement : JDK 21 + accès Maven Central/JitPack,
# voir README « Versions des dépendances » et scripts/fetch-libs.sh.
#
# MISSION CHANTIER 12 (2026-12-18) : le jar embarque AUSSI les classes du pont
# JVM (ai/netfly/bridge — PluginLoader/dex2jvm, PluginExecutor, LoadResolver,
# LinkExtractor) : les nouvelles routes /plugin/* du ResolverServer exécutent
# les plugins .cs3 CÔTÉ SERVEUR, exactement comme le pont desktop de l'EXE.
# Règle Gradle de jvm-bridge reproduite : les mocks ai/netfly/bridge/mock/
# com/lagradost/ sont exclus SAUF plugins/Plugin.java (cf. jvm-bridge/build.gradle.kts).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
JAVAC=javac; JAR=jar
if [[ -n "${JDK_BIN:-}" ]]; then JAVAC="$JDK_BIN/javac"; JAR="$JDK_BIN/jar"; fi
rm -rf classes
mkdir -p classes

# Le pont JVM vit un cran au-dessus : ../jvm-bridge
BRIDGE_SRC="../jvm-bridge/src/main/java"
SOURCES=$(find src/main/java -name '*.java'; \
  find "$BRIDGE_SRC" -name '*.java' | grep -v 'ai/netfly/bridge/mock/com/lagradost/'; \
  find "$BRIDGE_SRC" -name 'Plugin.java' -path '*mock*')
echo "sources : $(echo "$SOURCES" | wc -l) fichiers (resolver + pont JVM)"
"$JAVAC" -cp "libs/*" -d classes $SOURCES
"$JAR" --create --file resolver.jar --main-class ai.netfly.resolver.ResolverServer -C classes .
echo "resolver.jar reconstruit : $(wc -c < resolver.jar) octets"
