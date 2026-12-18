FROM eclipse-temurin:21-jre-alpine
WORKDIR /app

# MISSION CHANTIER 13 (2026-12-18) : FFmpeg est REQUIS — l'extraction de la
# piste audio (/audio/extract -> AudioExtract) appelle `ffmpeg -map 0:a:0 -vn
# -c:a copy` pour produire l'AAC servi par /audio/file (mixage VF sur VO).
# curl : HEALTHCHECK.
RUN apk add --no-cache ffmpeg curl

# Artefacts commités (voir scripts/build-jar.sh pour la reconstruction) :
# résolveur compilé (routes /extract, /plugin/*, /audio/*) + pont JVM
# (ai/netfly/bridge : PluginLoader dex2jvm, PluginExecutor, LoadResolver,
# LinkExtractor) + jars runtime de library-jvm et de ses dépendances.
# NB : le contexte de build Railway = racine du dépôt (railway.json racine
# pointe dockerfilePath sur resolver-jvm/Dockerfile), d'où le préfixe.
COPY resolver-jvm/resolver.jar /app/resolver.jar
COPY resolver-jvm/libs /app/libs

# Phase 5.2 (QA 2026-12) : alignement du classpath runtime sur celui de la CI.
# Le dossier libs/ committé est INCOMPLET : jackson-annotations.jar et
# annotation-jvm.jar n'y ont JAMAIS été commités (la CI les télécharge via
# fetch-libs.sh, le Dockerfile non) — en prod, la chaîne Voe s'arrêtait sur
# NoClassDefFoundError com/fasterxml/jackson/annotation/JsonValue une fois le
# problème okhttp réglé. Et okhttp.jar y est resté en 4.12.0 alors que
# library-jvm exige la 5-alpha (okhttp3.internal._UtilCommonKt).
# Committer ces binaires exigerait le scope « workflow » de l'App GitHub
# (403 Resource not accessible by integration) : ces ADD les téléchargent
# depuis Maven Central / Google Maven (artefacts publics, aucun secret) et
# écrasent/complètent libs/ — l'image exécute EXACTEMENT le classpath validé
# par le smoke CI (registre 324 extracteurs + chaîne Voe).
# NB CHANTIER 12 : dex2jvm.jar + org-json.jar SONT committés (runtime plugin).
ADD https://repo1.maven.org/maven2/com/squareup/okhttp3/okhttp/5.0.0-alpha.14/okhttp-5.0.0-alpha.14.jar /app/libs/okhttp.jar
ADD https://repo1.maven.org/maven2/com/fasterxml/jackson/core/jackson-annotations/2.13.1/jackson-annotations-2.13.1.jar /app/libs/jackson-annotations.jar
ADD https://dl.google.com/dl/android/maven2/androidx/annotation/annotation-jvm/1.9.1/annotation-jvm-1.9.1.jar /app/libs/annotation-jvm.jar

ENV PORT=8080 \
    RESOLVER_MAX_CONCURRENT=4 \
    JAVA_TOOL_OPTIONS="-XX:MaxRAMPercentage=70"

EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --retries=3 CMD curl -sf http://localhost:${PORT}/health || exit 1
CMD ["java", "-XX:MaxRAMPercentage=70", "-cp", "resolver.jar:libs/*", "ai.netfly.resolver.ResolverServer"]
