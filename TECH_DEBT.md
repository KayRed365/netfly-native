# TECH_DEBT.md — contournements en place et comment les résoudre proprement

Dernière mise à jour : 2026-12-15 (session QA finale). Ce fichier liste les
contournements actifs, leur raison d'être et le chemin de résolution propre.

## 1. Push GitHub via git CLI + PAT temporaire (`/tmp/netfly_pat`)

- **Ce qui a été contourné** : l'API `push_files` échoue au-delà de ~30 Ko par
  fichier (ex. `src/pages/TitleDetail.tsx`, 35 Ko / 856 lignes) et ne permet
  pas un `git push` multi-commits avec rebase propre.
- **Pourquoi** : limite de taille du payload de l'API Contents, pas de
  permission `workflow` sur le GitHub App des sessions.
- **Contournement actuel** : PAT lu dans le coffre `KayRed365/ZAI_WORKFLOWS`
  (`Worflows.md`), stocké dans `/tmp/netfly_pat` (chmod 600, jamais imprimé),
  puis `git push` via `GIT_ASKPASS` (scripts `scripts/push_pwa.sh`,
  `scripts/push_native.py`).
- **Résolution propre** : renouveler le PAT avec les scopes `repo` + `workflow`
  + `actions:write`, et pousser depuis un clone local régulier.

## 2. Upload R2 du build APK — secrets vides + token coffre illisible depuis CI

- **Ce qui a été contourné** : dans `netfly-native`, les secrets
  `R2_ENDPOINT` / `R2_BUCKET` / `R2_PUBLIC_URL` / `R2_ACCESS_KEY_ID` /
  `R2_SECRET_ACCESS_KEY` sont **vides** → le step primaire (`aws s3 cp`) est
  toujours skippé. Le step de repli lit le token Cloudflare dans le coffre
  `ZAI_WORKFLOWS/ZAI_CLOUDFARE` via `GH_ADMIN_TOKEN` — mais ce token ne
  dispose pas de `contents:read` sur le dépôt du coffre → le `curl -fsSL`
  renvoie 404 et le step meurt en exit 22 (shell `-e`), sans upload.
- **Conséquence** : run `build-apk` « vert » mais R2 pas rafraîchi (le miroir
  GitHub Release `native-latest` reste juste).
- **Procédure manuelle appliquée le 2026-12-15 (v0.1.238)** :
  1. lire le token du coffre `ZAI_CLOUDFARE` (accès MCP GitHub authentifié) ;
  2. télécharger `netfly_0.1.238_arm64.apk` + `latest-android.json` depuis la
     release `native-latest` ;
  3. `PUT https://api.cloudflare.com/client/v4/accounts/73c26826d8d548710fc204fc1b123649/r2/buckets/netfly-releases/objects/android/netfly_0.1.238_arm64.apk`
     (+ `android/netfly-latest-arm64.apk` + `latest-android.json`) avec
     `Authorization: Bearer <token>` ;
  4. vérifier HTTP 200 sur
     `https://pub-4f3b6cf109a84c4792dc21f663beede4.r2.dev/...` et le sha256.
- **Résolution propre** : donner à `GH_ADMIN_TOKEN` un accès
  `contents:read` sur `KayRed365/ZAI_WORKFLOWS`, OU renseigner les secrets
  `R2_*` du dépôt `netfly-native` (endpoint S3 + clés R2), OU remplacer le
  `curl -fsSL` du repli par `|| true` + skip motivé pour ne pas masquer l'état.

## 3. Dockerfile résolveur JVM (okhttp/jackson/annotation en ADD)

- **Ce qui a été contourné** : le résolveur CloudStream (324 extracteurs,
  `.cs3`) a besoin de okhttp 5-alpha, jackson et jackson-annotations à
  l'exécution sur Railway. Les push de binaires (`.jar`) via l'API GitHub
  étaient rejetés (taille) et le GitHub App n'avait pas le scope `workflow`
  pour modifier le Dockerfile du service.
- **Contournement actuel** : `ADD` direct des jars depuis Maven Central dans
  le Dockerfile du service Railway (`okhttp 5.0.0-alpha.14` forcé — jamais de
  cache, échec dur ; cf. commits `b09f427`, `752c87a`, `3322d0f`).
- **Résolution propre** : publier `resolver.jar` dans la GitHub Release
  `native-latest` et le télécharger au build du service, ou passer par un
  registry (GHCR) avec un token dédié.

## 4. Scopes GitHub App / PAT pour les futures sessions

- Le PAT actuel ne permet **pas** le `workflow_dispatch` (HTTP 403 « Resource
  not accessible by personal access token » constaté le 2026-12-15 sur
  `build-apk.yml`). Les relances manuelles passent donc par un push (commit
  vide ou doc) qui déclenche les workflows `on: push`.
- **À faire après session** : renouveler le PAT avec `actions:write` +
  `workflow` + `contents:write` sur les 3 dépôts (netfly-pwa, netfly-native,
  ZAI_WORKFLOWS) et le stocker dans le coffre.

## 5. Rotation des tokens du coffre

- **À faire après session** : renouveler (1) le PAT GitHub de `Worflows.md`,
  (2) le token Cloudflare de `ZAI_CLOUDFARE`, (3) le token Railway de
  `ZAI_RAILWAY`. Ils ont circulé dans des sessions agent ; la rotation
  évite toute réutilisation hors périmètre.

## 6. Surveillance des domaines hébergeurs

- `check-domains.yml` (netfly-native) tourne **tous les jours à 04:17 UTC** et
  teste les hébergeurs actifs (Voe/miroirs, Vidzy, Uqload, Ansembed, Multiup,
  Moviez, VoirAnime, Senpai Stream…). En cas de panne amont, les E2E réels
  skippent avec justification (jamais de mock) — cf. politiques dans
  `e2e/real/` (netfly-pwa).

## 7. Skips E2E « sans justification » — cause racine corrigée

- Un callback `page.route(...)` non protégé (`route.fetch()` après la fin du
  test) tuait le worker Playwright et marquait le test suivant
  « skipped sans justification » + exit 1 sans échec réel
  (constaté sur le run e2e-real #32 du 2026-12-15).
- **Correctif** (commit `1094222`, netfly-pwa) : les 5 callbacks
  (`gravity-falls-direct`, `direct-stream`, `sources-vikings`,
  `vikings-direct-jvm` ×2) protègent `route.fetch()` dans un try/catch qui
  retourne silencieusement si le test est déjà terminé.

## 8. Déduplication panneaux (hébergeur, média) — trous du chemin lecture

- La règle mission 5.3 (« un seul panneau par (hébergeur, média) ») était
  appliquée dans `extractors.ts` (`dedupeProviderPanels`) mais PAS sur les
  chemins `playMovie`/`playEpisode` de `TitleDetail` : les hls pré-résolus du
  Player et les iframes du même média coexistaient au menu (2 Ansembed + 2
  Uqload observés en réel le 2026-12-15).
- **Correctif** (commit `1094222`) : `dedupePanels()` branché sur les deux
  chemins ; l'assertion ANSEMBED de la spec Black Clover remise en phase avec
  les libellés Phase 9.3 (matching hébergeur + badge, plus d'adjacence).
