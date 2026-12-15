FROM eclipse-temurin:21-jre-alpine
WORKDIR /app

# Artefacts commités (voir scripts/build-jar.sh pour la reconstruction) :
# résolveur compilé + jars runtime de library-jvm et de ses dépendances.
# NB : le contexte de build Railway = racine du dépôt (railway.json racine
# pointe dockerfilePath sur resolver-jvm/Dockerfile), d'où le préfixe.
COPY resolver-jvm/resolver.jar /app/resolver.jar
COPY resolver-jvm/libs /app/libs

# Phase 5.2 (QA 2026-12) : okhttp 5-alpha À L'EXÉCUTION. library-jvm
# (master-5024ace292-1) référence okhttp3.internal._UtilCommonKt, absent de
# la 4.12.0 encore committée dans libs/ (le resolver.jar est déjà compilé
# contre la 5-alpha par la CI). La mise à jour du binaire committé exige le
# scope « workflow » de l'App GitHub (indisponible : 403 sur
# .github/workflows/) — ADD depuis Maven Central écrase donc le jar committé
# au moment du build Docker Railway. Aucun secret, artefact public.
ADD https://repo1.maven.org/maven2/com/squareup/okhttp3/okhttp/5.0.0-alpha.14/okhttp-5.0.0-alpha.14.jar /app/libs/okhttp.jar

ENV PORT=8080 \
    RESOLVER_MAX_CONCURRENT=4 \
    JAVA_TOOL_OPTIONS="-XX:MaxRAMPercentage=70"

EXPOSE 8080
CMD ["java", "-cp", "resolver.jar:libs/*", "ai.netfly.resolver.ResolverServer"]
