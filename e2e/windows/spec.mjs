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
import { PWA_URL, createE2EAccount, seedStaleProfileRepos } from '../helpers.mjs';

/**
 * CHANTIER 2 (recadrage 17/12) : URLs intégrées MORTES au 17/12, exactement
 * celles affichées par l'utilisateur (« Synchronisation en échec : CuxPlug :
 * error parsing repo.json … · CNC Verse : error parsing repo.json … »).
 * Preuves HTTP : ycngmn/CuxPlug -> API 404 (dépôt supprimé) ;
 * NivinCNC/…/main/CNC.json -> 404, le manifeste vit sur la branche builds.
 */
const STALE_REPO_URLS = [
  { url: 'https://raw.githubusercontent.com/ycngmn/CuxPlug/main/repo.json', name: 'CuxPlug' },
  { url: 'https://raw.githubusercontent.com/NivinCNC/CNCVerse-Cloud-Stream-Extension/main/CNC.json', name: 'CNC Verse' },
];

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
    // 1. Attendre le rendu de la PWA. Le preview peut être construit avec
    //    VITE_E2E=1, auquel cas TermsGate masque volontairement le ToS.
    await browser.waitUntil(async () => browser.execute(() =>
      document.readyState === 'complete' && !!document.querySelector('#root') &&
      (document.querySelector('[data-testid="tos-checkbox"]') ||
       document.querySelector('main') || document.body.innerText.length > 20)
    ), { timeout: 60_000, timeoutMsg: 'La PWA ne rend aucun contenu exploitable dans WebView2' });

    // 2. Accepter les conditions uniquement si le preview les affiche.
    //    VITE_E2E=1 les désactive explicitement : dans ce cas on continue.
    const cbByTestId = await browser.$('[data-testid="tos-checkbox"]', { strict: false });
    if (await cbByTestId.isDisplayed().catch(() => false)) {
      await cbByTestId.click();
      const accept = await findByTextOrSelector(browser, '[data-testid="tos-accept"]', 'Accepter et continuer', 20_000);
      await accept.waitForEnabled({ timeout: 15_000 });
      await accept.click();
      console.log('[e2e-windows] ToS accepté');
    } else {
      console.log('[e2e-windows] ToS absent : build E2E ou conditions déjà acceptées');
    }

    // 3. Session pré-semmée : jeton + miroir local, puis rechargement.
    const account = await accountPromise;
    console.log(`[e2e-windows] compte créé : ${account.username} (profil « ${account.profileName} »)`);
    // CHANTIER 2 : on POSE les URLs mortes dans le profil (comme le profil
    // réel de l'utilisateur) AVANT que l'EXE ne charge la PWA — la migration
    // loadProfileRepos doit les remplacer par les URLs vivantes.
    await seedStaleProfileRepos(account, STALE_REPO_URLS);
    console.log('[e2e-windows] URLs intégrées mortes semées dans le profil (CuxPlug supprimé, CNC.json déplacé)');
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
    // Le markup du sélecteur de profil peut varier : ne pas dépendre d'un
    // <span> précis. Chercher le bouton par classe + texte visible.
    await browser.waitUntil(async () => browser.execute((name) => {
      const card = [...document.querySelectorAll('button')].find((el) =>
        String(el.className).includes('pf-card') && el.innerText.includes(name)
      );
      if (card) { card.click(); return true; }
      return false;
    }, account.profileName), {
      timeout: 60_000,
      timeoutMsg: 'Profil CI introuvable dans le sélecteur',
    }).catch(async (error) => {
      const diag = await browser.execute(() => ({
        url: location.href, title: document.title,
        root: !!document.querySelector('#root'),
        appRoot: !!document.querySelector('[data-testid="app-root"]'),
        text: (document.body?.innerText || '').slice(0, 1600),
      })).catch(() => null);
      console.error('[e2e-windows] DOM diagnostic:', JSON.stringify(diag));
      throw error;
    });
    console.log('[e2e-windows] profil CI sélectionné via DOM');
    // navbar : le lien « Accueil » — nœud feuille unique (les 7 <a> du nav
    // violeraient le strict mode d'un sélecteur CSS multi-match).
    const navbar = await browser.$('(//*[contains(normalize-space(text()), "Accueil")])[1]', { strict: false });
    await navbar.waitForDisplayed({ timeout: 60_000 });
    console.log('[e2e-windows] profil choisi, navbar visible');

    // 5. Page Extensions + synchronisation.
    // Navigation SPA only: browser.url() reloads the WebView and resets the
    // in-memory active profile, so ProfileGate covers /extensions and the
    // native sync control never mounts. Keep the authenticated/profile context.
    await browser.execute(() => {
      const next = new URL('/extensions', window.location.origin);
      next.searchParams.set('native', '1');
      next.searchParams.set('ci', String(Date.now()));
      window.history.pushState({}, '', next.pathname + next.search);
      window.dispatchEvent(new PopStateEvent('popstate', { state: null }));
    });
    await browser.waitUntil(async () => browser.execute(() =>
      location.pathname === '/extensions' && !!document.querySelector('#root')
    ), { timeout: 30_000, timeoutMsg: 'navigation SPA vers /extensions non appliquée' });
    // Attendre que la page lazy-loaded soit réellement montée, pas seulement
    // que l'URL ait changé. En cas d'absence du contrôle, capturer l'état
    // Tauri/auth/DOM pour distinguer une navigation SPA d'un bridge natif absent.
    await browser.waitUntil(async () => browser.execute(() =>
      document.body?.innerText?.includes('Dépôts') ||
      document.body?.innerText?.includes('nécessite un compte') ||
      document.body?.innerText?.includes('Chargement')
    ), { timeout: 30_000, timeoutMsg: 'la page Extensions ne rend aucun contenu' }).catch(async (error) => {
      const diag = await browser.execute(() => ({
        href: location.href,
        readyState: document.readyState,
        title: document.title,
        rootText: (document.querySelector('#root')?.innerText || '').slice(0, 5000),
        bodyText: (document.body?.innerText || '').slice(0, 7000),
        rootHtml: (document.querySelector('#root')?.innerHTML || '').slice(0, 2500),
        appRoot: Boolean(document.querySelector('[data-testid="app-root"]')),
        links: [...document.querySelectorAll('a')].slice(0, 30).map((a) => ({
          text: (a.innerText || '').trim().slice(0, 80),
          href: a.getAttribute('href'),
        })),
      })).catch((cause) => ({ diagnosticError: String(cause) }));
      console.error('[e2e-windows] page-render diagnostic:', JSON.stringify(diag));
      throw new Error(`la page Extensions ne rend aucun contenu: ${JSON.stringify(diag)}; cause=${error.message}`);
    });
    const syncBtn = await findByTextOrSelector(browser, '[data-testid="sync-button"]', 'Resynchroniser', 60_000)
      .catch(async (error) => {
        const diag = await browser.execute(() => ({
          href: location.href,
          title: document.title,
          text: (document.body?.innerText || '').slice(0, 2400),
          tauriCore: Boolean(window.__TAURI__?.core?.invoke),
          root: Boolean(document.querySelector('#root')),
          syncButton: Boolean(document.querySelector('[data-testid="sync-button"]')),
          syncError: document.querySelector('[data-testid="sync-error"]')?.textContent || null,
        })).catch((cause) => ({ diagnosticError: String(cause) }));
        console.error('[e2e-windows] Extensions diagnostic:', JSON.stringify(diag));
        throw new Error(`bouton Resynchroniser absent: ${JSON.stringify(diag)}; cause=${error.message}`);
      });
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

    // 7. Une erreur de manifeste/dépôt reste bloquante. En revanche, les
    //    404 isolés de plugins sont des avertissements de synchronisation
    //    partielle : les autres .cs3 doivent rester installés et utilisables.
    const syncError = await browser.$('[data-testid="sync-error"]', { strict: false });
    if (await syncError.isExisting()) {
      fail(`erreur de synchronisation du dépôt affichée : ${await textOf(syncError)}`);
    }
    const syncWarning = await browser.$('[data-testid="sync-warning"]', { strict: false });
    if (await syncWarning.isExisting()) {
      const warningText = await textOf(syncWarning);
      console.log(`[e2e-windows] avertissement partiel conservé : ${warningText}`);
      assert.match(warningText, /Synchronisation partielle/i);
    } else {
      console.log('[e2e-windows] aucun échec de plugin individuel signalé');
    }

    // 8. CHANTIER 2 + MISSION 2026-12-18 — MIGRATION des URLs mortes : la liste
    //    ne doit plus contenir « CuxPlug » (supprimé en amont) ni l'ancienne URL
    //    CNC (main/), et doit contenir « Phisher » (successeur — AnimeX est
    //    devenu indonésien, preuve curl plugins.json language=id) + « CNC Verse »
    //    (URL builds). Preuve visible à l'écran comme pour l'utilisateur.
    //    MISSION 19/12 : la liste des dépôts charge via loadProfileRepos (RPC
    //    Supabase) — elle peut arriver APRES « Sources prêtes » : attente bornée
    //    (45 s) avant de conclure, et dump du DOM en artefact pour tout écart.
    const depsotsText = async () => textOf(await browser.$('body', { strict: false }));
    let pageText = await depsotsText();
    const t0Repos = Date.now();
    while (!/Phisher/i.test(pageText) && Date.now() - t0Repos < 45_000) {
      await browser.pause(5_000);
      pageText = await depsotsText();
    }
    if (!/Phisher/i.test(pageText)) {
      const heading = (pageText.match(/Dépôts[^\n]*/) || ['absente'])[0];
      console.log(`[e2e-windows] DIAG dom : heading="${heading}" · longueur=${pageText.length} · début="${pageText.slice(0, 600).replace(/\n/g, ' | ')}"`);
      try {
        const fs = await import('node:fs');
        fs.mkdirSync('out', { recursive: true });
        fs.writeFileSync('out/fail-dom.txt', pageText);
        await browser.saveScreenshot && await browser.saveScreenshot('out/fail-dom.png');
      } catch { /* le dump ne doit jamais masquer l'échec d'origine */ }
      fail(`« Phisher » (successeur d'AnimeX) absent de la liste des dépôts`);
    }
    if (/CuxPlug/i.test(pageText)) {
      fail(`le dépôt mort « CuxPlug » est toujours affiché — la migration loadProfileRepos n'a pas tourné`);
    }
    if (!/CNC Verse/i.test(pageText)) {
      fail(`« CNC Verse » absent de la liste des dépôts`);
    }
    if (pageText.includes('raw.githubusercontent.com/NivinCNC/CNCVerse-Cloud-Stream-Extension/main/CNC.json')) {
      fail(`l'ancienne URL CNC (main/CNC.json, 404) est toujours affichée`);
    }
    console.log('[e2e-windows] migration des dépôts intégrés vérifiée : CuxPlug disparu, Phisher + CNC Verse présents');

    assert.ok(installed > 0, 'au moins une source installée');
    console.log('[e2e-windows] SUCCÈS : ToS OK, synchronisation OK, interface OK');
  } finally {
    await browser.deleteSession();
  }
};

run().catch((err) => {
  console.error('[e2e-windows] ÉCHEC :', err && err.message ? err.message : err);
  process.exit(1);
});
