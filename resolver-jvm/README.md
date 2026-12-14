# netfly-resolver-jvm — résolveur CloudStream (library-jvm) pour Netfly PWA

Microservice JVM exposant les **324 extracteurs CloudStream** (`library-jvm`,
recloudstream) sous forme d'API HTTP, pour que le navigateur PWA transforme les
iframes hébergeurs (Uqload, Dood, Voe, Filemoon, StreamWish, Vidmoly, …) en
flux directs `.m3u8` / `.mp4`.

## Pourquoi

Règle QA netfly (2026-12) : **les extracteurs partout, l'iframe en dernier
recours**. Les extracteurs JVM existaient déjà côté EXE (`LinkExtractor.java`)
et APK (`Cs3Host.kt`) ; la PWA n'appelait qu'Onyx-tv (~6-10 extracteurs).
Ce service mobilise le registre complet côté serveur.

## Chaîne d'extraction (par URL)

1. **Registre CloudStream** — tous les extracteurs dont le domaine couvre
   l'URL (matching par domaine exact ET par famille `uqload.to ↔ uqload.com`),
   chacun essayé avec 2 passes de Referer (origine puis hébergeur) ;
2. **Extracteurs maison** — Moviez (`api.moviez.ac` : token `window.P2` 15 min
   → `POST /api/v2/stream` → HLS), extensible ;
3. **Page-walker** — lecture de la page (HTML/JSON), déballage P.A.C.K.E.R.,
   découverte des hébergeurs réels référencés (iframes, multi-hébergeurs), puis
   récursion sur ces URLs avec le registre.

L'iframe n'est renvoyée par le BFF que si TOUS les extracteurs ont échoué.

## API

- `GET /health` → `{status, jvmVersion, extractors, inFlight, maxConcurrent}`
- `GET|POST /extract` — `url` requis, `referer` conseillé.
  Réponse : `{ok, direct, url, type, hoster, extractor, links, attempts[], tried[], elapsedMs}`.
  `attempts[]` trace chaque tentative : extractor, pass, result, reason, links.

Auth : `RESOLVER_KEY` (env) — en-tête `x-api-key` ou `?key=`.

## Démarrage local

```bash
java -cp "resolver.jar:libs/*" ai.netfly.resolver.ResolverServer   # PORT=8080
java -cp "resolver.jar:libs/*" ai.netfly.resolver.Runner <url> [referer] …   # CLI
java -cp "resolver.jar:libs/*" ai.netfly.resolver.Runner candidates <url> …  # diagnostics
```

## Reconstruction des artefacts

`resolver.jar` (23 Ko) et `libs/` (jars de `library-jvm` + runtime) sont
commités pour un build Docker instantané et reproductible.
`scripts/build-libs.sh` les reconstruit (JDK 21 requis).

## Versions des dépendances

- `cloudstream-library.jar` : `com.github.recloudstream.cloudstream:library-jvm:master-5024ace292-1` (JitPack)
- kotlin-stdlib/reflect 2.4.0, coroutines 1.11.0, serialization 1.11.0,
  atomicfu 0.33.0, datetime 0.8.0, io-core 0.9.1, ksoup 0.2.6, ktor-http 3.5.0,
  jackson-module-kotlin 2.13.1, jsoup 1.22.1, rhino 1.8.1,
  cryptography-{core,provider-base,provider-jdk,provider-optimal,random}-jvm 0.6.0,
  NiceHttp 0.4.18 (JitPack), NewPipeExtractor v0.26.3 (JitPack),
  okhttp 4.12.0, okio 3.9.0, gson 2.11.0, slf4j-api 2.0.13, annotation-jvm 1.9.1.

## Déploiement Railway

Dockerfile : image `eclipse-temurin:21-jre-alpine`, copie du jar + libs,
`java -Xmx512m -cp "resolver.jar:libs/*" ai.netfly.resolver.ResolverServer`.
Variables : `PORT` (fourni par Railway), `RESOLVER_KEY`, `RESOLVER_MAX_CONCURRENT` (4).
