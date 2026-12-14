FROM eclipse-temurin:21-jre-alpine
WORKDIR /app

# Artefacts commités (voir scripts/build-jar.sh pour la reconstruction) :
# résolveur compilé + jars runtime de library-jvm et de ses dépendances.
# NB : le contexte de build Railway = racine du dépôt (railway.json racine
# pointe dockerfilePath sur resolver-jvm/Dockerfile), d'où le préfixe.
COPY resolver-jvm/resolver.jar /app/resolver.jar
COPY resolver-jvm/libs /app/libs

ENV PORT=8080 \
    RESOLVER_MAX_CONCURRENT=4 \
    JAVA_TOOL_OPTIONS="-XX:MaxRAMPercentage=70"

EXPOSE 8080
CMD ["java", "-cp", "resolver.jar:libs/*", "ai.netfly.resolver.ResolverServer"]
