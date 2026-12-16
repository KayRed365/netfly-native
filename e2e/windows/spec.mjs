/**
 * E2E Windows (EXE) — tauri-driver + WebdriverIO.
 *
 * Preuves attendues (la CI est ROUGE si l'une échoue) :
 *  1. l'EXE se lance et l'écran ToS s'affiche (le WebView charge la PWA
 *     Railway — sinon, rien n'apparaît) ;
 *  2. le ToS est acceptable (checkbox + bouton) ;
 *  3. la connexion par jeton pré-semmé fonctionne, un profil est choisi,
 *     la navbar s'affiche (interface non cassée) ;
 *  4. sur /extensions, le bouton « Resynchroniser » déclenche la
 *     synchronisation : les commandes Rust (repo_install_all) téléchargent
 *     les .cs3 — la section « Sources prête (N) » passe à N > 0 ;
 *  5. aucune erreur de synchronisation n'est affichée (data-testid
 *     sync-error absent).
 *
 * Les requêtes émises sont prouvées par l'artefact app.log (une ligne
 * « téléchargé <url> » par .cs3, CHANTIER 1) et par l'état final N > 0.
 *
 * Lancement : voir .github/workflows/e2e-windows.yml
 *   npx tauri-driver &  # port 4444
 *   node e2e/windows/spec.mjs
 */

import assert from 'node:assert/strict';
import { remote } from 'webdriverio';
import { existsSync } from 'node:fs';
import { PWA_URL, createE2EAccount } from '../helpers.mjs';

const EXE = process.env.NETFLY_EXE || 'src-tauri/target/debug/netfly-native.exe';
if (!existsSync(EXE)) {
  console.error(`EXE introuvable : ${EXE} (NETFLY_EXE pour changer le chemin)`);
  process.exit(2);
}
console.log(`[e2e-windows] EXE : ${EXE}`);

const SYNC_TIMEOUT_MS = 8 * 60_000;

function fail(msg) {
  throw new Error(msg);
}

async function textOf(el) {
  return (await el.getText()).trim();
}

/** Cherche un élément par sélecteur préféré, avec repli texte.
 *
 * Le repli XPath est parenthésé puis indexé : `//x[1]` renvoie le premier
 * x sous CHAQUE parent (plusieurs nœuds), `(/…)[1]` un seul nœud global —
 * WebdriverIO (strict mode) exige l'unicité. strict:false en ceinture.
 */
async function findByTextOrSelector(browser, selector, containsText, timeout = 30_000) {
  const bySel = await browser.$(selector, { strict: false });
  try {
    await bySel.waitForDisplayed({ timeout: Math.max(timeout, 20_000) });
    return bySel;
  } catch {
    /* sélecteur absent : repli XPath texte (nœud feuille, global [1]) */
  }
  const byText = await browser.$(
    `(//*[contains(normalize-space(text()), "${containsText}")])[1]`,
    { strict: false },
  );
  await byText.waitForDisplayed({ timeout });
  return byText;
}

const run = async () => {
  // 0. Compte jetable (REST) pendant que le driver démarre.
  const accountPromise = createE2EAccount();
  console.log('[e2e-windows] connexion à tauri-driver (127.0.0.1:4444)…');
  const browser = await remote({
    hostname: '127.0.0.1',
    port: 4444,
    path: '/',
    capabilities: {
      'tauri:options': { application: EXE },
    },
    logLevel: 'error',
  });
  console.log('[e2e-windows] session WebDriver ouverte');

  try {
    // 1. Écran ToS : le WebView a chargé la PWA Railway.
    const tos = await findByTextOrSelector(browser, '[data-testid="tos-checkbox"]', 'Bienvenue sur Netfly', 60_000);
    await tos.waitForDisplayed({ timeout: 60_000 });

    // 2. Coche la checkbox ToS : le testid est prioritaire ; sinon la première
    //    checkbox visible de la page (cliquer le titre ne la bascule pas).
    //    Puis le bouton « Accepter et continuer » (activé une fois cochée).
    let checked = false;
    const cbByTestId = await browser.$('[data-testid="tos-checkbox"]');
    try {
      await cbByTestId.waitForDisplayed({ timeout: 8_000 });
      await cbByTestId.click();
      checked = true;
    } catch { /* testid absent ou non affiché */ }
    if (!checked) {
      const cb = await browser.$('input[type="checkbox"]');
      await cb.waitForDisplayed({ timeout: 15_000 });
      await cb.click();
    }
    const accept = await findByTextOrSelector(browser, '[data-testid="tos-accept"]', 'Accepter et continuer', 20_000);
    await accept.waitForEnabled({ timeout: 15_000 });
    await accept.click();
    console.log('[e2e-windows] ToS accepté');

    // 3. Session pré-semmée : jeton + miroir local, puis rechargement.
    const account = await accountPromise;
    console.log(`[e2e-windows] compte créé : ${account.username} (profil « ${account.profileName} »)`);
    await browser.execute(
      (token, userJson) => {
        localStorage.setItem('netfly.account.token', token);
        localStorage.setItem('netfly.account.user', userJson);
        localStorage.setItem('nf_app_promo_off', '1');
      },
      account.token,
      JSON.stringify({ username: account.username, avatar: {} }),
    );
    await browser.url(`${PWA_URL}/?native=1&ci=${Date.now()}`);

    // 4. Sélecteur de profil : notre unique profil, puis la navbar.
    // FIX 16/12 (run be50c02) : le listage des profils peut dépasser 60 s
    // (Supabase lent au moment du run). On attend app-root, puis la carte ;
    // si elle n'apparaît pas, UN rechargement (cache-bust) avant d'abandonner
    // avec un extrait du texte réel de la page pour diagnostic.
    let profileCard;
    try {
      await browser.waitUntil(
        async () => (await browser.$('[data-testid="app-root"]', { strict: false })).isExisting(),
        { timeout: 90_000, timeoutMsg: 'app-root jamais monté après la navigation' },
      );
      profileCard = await browser.$(`//button[contains(@class,"pf-card")][.//span[contains(text(),"${account.profileName}")]]`, { strict: false });
      await profileCard.waitForDisplayed({ timeout: 60_000 });
    } catch (e) {
      await browser.url(`${PWA_URL}/?native=1&ci=${Date.now()}`);
      profileCard = await browser.$(`//button[contains(@class,"pf-card")][.//span[contains(text(),"${account.profileName}")]]`, { strict: false });
      try {
        await profileCard.waitForDisplayed({ timeout: 60_000 });
        console.log('[e2e-windows] carte profil visible après rechargement');
      } catch {
        const body = await browser.execute(() => document.body.innerText.slice(0, 600));
        fail(`carte du profil « ${account.profileName} » jamais affichée — texte réel : « ${String(body).replace(/\s+/g, ' ').slice(0, 400)} » (${e.message})`);
      }
    }
    await profileCard.click();
    // navbar : le lien « Accueil » — nœud feuille unique (les 7 <a> du nav
    // violeraient le strict mode d'un sélecteur CSS multi-match).
    const navbar = await browser.$('(//*[contains(normalize-space(text()), "Accueil")])[1]', { strict: false });
    await navbar.waitForDisplayed({ timeout: 60_000 });
    console.log('[e2e-windows] profil choisi, navbar visible');

    // 5. Page Extensions + synchronisation.
    await browser.url(`${PWA_URL}/extensions?native=1&ci=${Date.now()}`);

    // FIX 16/12 (run 49816801659) : après une navigation complète, le
    // sélecteur de profil peut réapparaître (l'actif est restauré de façon
    // asynchrone) et le GuestGate attend l'auth Supabase. On attend que
    // l'app soit montée, on re-choisit le profil SI le picker s'est reposé,
    // PUIS on attend le bouton — et en cas d'échec on jette un extrait du
    // texte réel de la page pour diagnostic (app.log reste l'artefact clé).
    await browser.waitUntil(
      async () => (await browser.$('[data-testid="app-root"]', { strict: false })).isExisting(),
      { timeout: 90_000, timeoutMsg: '/extensions : app-root jamais monté' },
    );
    await browser.pause(1_500);
    const profileAgain = await browser.$(`//button[contains(@class,"pf-card")][.//span[contains(text(),"${account.profileName}")]]`, { strict: false });
    if (await profileAgain.isDisplayed().catch(() => false)) {
      await profileAgain.click();
      console.log('[e2e-windows] profil re-choisi après navigation');
    }
    let syncBtn;
    try {
      syncBtn = await findByTextOrSelector(browser, '[data-testid="sync-button"]', 'Resynchroniser', 60_000);
    } catch (e) {
      const body = await browser.execute(() => document.body.innerText.slice(0, 600));
      fail(`bouton Resynchroniser introuvable sur /extensions — texte réel de la page : « ${String(body).replace(/\s+/g, ' ').slice(0, 400)} » (${e.message})`);
    }
    await syncBtn.waitForEnabled({ timeout: 60_000 });

    // La réconciliation automatique peut tourner : on attend la fin du
    // premier passage (bouton réactivé) avant de cliquer nous-mêmes.
    await browser.waitUntil(async () => syncBtn.isEnabled(), { timeout: SYNC_TIMEOUT_MS });
    await syncBtn.click();
    console.log('[e2e-windows] synchronisation déclenchée');

    // 6. « Sources prêtes (N) » avec N > 0 — la preuve que les commandes
    //    Rust passent l'ACL et téléchargent les .cs3. La page contient
    //    plusieurs h2 (le premier est « Dépôts ») : viser le TEXTE du titre.
    let installed = -1;
    let lastHeading = '';
    const t0 = Date.now();
    while (Date.now() - t0 < SYNC_TIMEOUT_MS) {
      const heading = await browser.$(
        '(//h2[contains(normalize-space(text()), "Sources prêtes")])[1]',
        { strict: false },
      );
      if (await heading.isExisting()) {
        lastHeading = await textOf(heading);
        const m = lastHeading.match(/\((\d+)\)/);
        if (m) {
          installed = Number(m[1]);
          if (installed > 0) break;
        }
      }
      await browser.pause(10_000);
    }
    if (installed <= 0) {
      fail(`aucune source installée après ${Math.round(SYNC_TIMEOUT_MS / 60000)} min (dernier titre : « ${lastHeading} »)`);
    }
    console.log(`[e2e-windows] ${installed} source(s) prête(s) — titre : « ${lastHeading} »`);

    // 7. Aucune erreur affichée.
    const syncError = await browser.$('[data-testid="sync-error"]', { strict: false });
    if (await syncError.isExisting()) {
      fail(`erreur de synchronisation affichée : ${await textOf(syncError)}`);
    }

    // 8. PHASE 6.1 — F11 plein écran : l'API fenêtre Tauri est exposée à la
    //    PWA distante (capabilities) et la bascule fullscreen répond.
    //    On appelle la même API que la touche F11 (setFullscreen + isFullscreen).
    const fsState = await browser.execute(async () => {
      const tauri = window.__TAURI__ || {};
      const cur = tauri.window && tauri.window.getCurrentWindow && tauri.window.getCurrentWindow();
      if (!cur || !cur.setFullscreen || !cur.isFullscreen) return { ok: false, reason: 'api-absente' };
      const before = await cur.isFullscreen();
      await cur.setFullscreen(!before);
      const after = await cur.isFullscreen();
      await cur.setFullscreen(before); // remise en état pour la suite
      return { ok: true, before, after };
    }).catch((e) => ({ ok: false, reason: String((e && e.message) || e).slice(0, 120) }));
    if (!fsState || fsState.ok !== true) {
      fail(`PHASE 6.1 : F11 plein écran indisponible dans l'EXE (${fsState && fsState.reason ? fsState.reason : 'réponse vide'})`);
    }
    if (fsState.before === fsState.after) {
      fail(`PHASE 6.1 : setFullscreen sans effet (before=${fsState.before} after=${fsState.after})`);
    }
    console.log(`[e2e-windows] PHASE 6.1 OK : fullscreen ${fsState.before} -> ${fsState.after} (F11 opérationnel)`);

    // 9. PHASE 4.2 — PiP natif : la fenêtre peut passer en vignette compacte
    //    always-on-top (setAlwaysOnTop + setSize) puis revenir à son format.
    const pipState = await browser.execute(async () => {
      const tauri = window.__TAURI__ || {};
      const cur = tauri.window && tauri.window.getCurrentWindow && tauri.window.getCurrentWindow();
      if (!cur || !cur.setAlwaysOnTop || !cur.setSize) return { ok: false, reason: 'api-absente' };
      await cur.setAlwaysOnTop(true);
      await cur.setSize({ type: 'Logical', width: 480, height: 270 });
      await cur.setAlwaysOnTop(false);
      await cur.setSize({ type: 'Logical', width: 1280, height: 800 });
      return { ok: true };
    }).catch((e) => ({ ok: false, reason: String((e && e.message) || e).slice(0, 120) }));
    if (!pipState || pipState.ok !== true) {
      fail(`PHASE 4.2 : PiP natif indisponible dans l'EXE (${pipState && pipState.reason ? pipState.reason : 'réponse vide'})`);
    }
    console.log('[e2e-windows] PHASE 4.2 OK : fenêtre PiP 480x270 always-on-top aller-retour');

    assert.ok(installed > 0, 'au moins une source installée');
    console.log('[e2e-windows] SUCCÈS : ToS OK, synchronisation OK, interface OK, F11 OK');
  } finally {
    await browser.deleteSession();
  }
};

run().catch((err) => {
  console.error('[e2e-windows] ÉCHEC :', err && err.message ? err.message : err);
  process.exit(1);
});
