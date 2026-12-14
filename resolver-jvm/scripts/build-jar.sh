#!/usr/bin/env bash
# Reconstruit resolver.jar à partir des sources (les jars de libs/ sont commités).
# Pour reconstruire libs/ entièrement : JDK 21 + accès Maven Central/JitPack,
# voir README « Versions des dépendances » et scripts/fetch-libs.sh.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
JAVAC=javac; JAR=jar
if [[ -n "${JDK_BIN:-}" ]]; then JAVAC="$JDK_BIN/javac"; JAR="$JDK_BIN/jar"; fi
rm -rf classes
mkdir -p classes
"$JAVAC" -cp "libs/*" -d classes src/main/java/ai/netfly/resolver/*.java
"$JAR" --create --file resolver.jar --main-class ai.netfly.resolver.ResolverServer -C classes .
echo "resolver.jar reconstruit : $(wc -c < resolver.jar) octets"
