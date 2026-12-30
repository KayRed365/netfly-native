/**
 * Préparation de compte E2E : création d'un compte jetable + profil via les
 * RPC Supabase REST, puis TOTP confirmé, sans passer par l'UI.
 *
 * Utilisé par les tests E2E Windows (tauri-driver) et Android (Appium) :
 * le test a besoin d'un compte authentifié pour atteindre /extensions et
 * prouver que la synchronisation des plugins fonctionne dans l'EXE / l'APK.
 *
 * La config Supabase (URL + clé publique) est extraite du bundle JS servi par
 * Railway : ce sont exactement les valeurs que la PWA utilise en production.
 */

import crypto from 'node:crypto';

// E2E can target the matching PWA preview for cross-repository integration tests.
export const PWA_URL = process.env.NETFLY_PWA_URL || 'https://netfly-pwa-temp-production.up.railway.app';

const USERNAME_PREFIX = 'ci_e2e_';

function rnd(n) {
  return Array.from(crypto.randomBytes(n)).map((b) => (b % 36).toString(36)).join('').padEnd(n, '0').slice(0, n);
}

/** Extrait { supabaseUrl, anonKey } du bundle PWA.
 * Un deploy-preview peut être indisponible ou servir une page Netlify sans bundle.
 * Dans ce cas, la config Supabase est récupérée depuis la PWA de production :
 * elle pointe vers le même backend partagé, tandis que l'app testée garde sa
 * propre URL de preview.
 */
export async function extractSupabaseConfig() {
  const fallbackUrl = process.env.NETFLY_PWA_FALLBACK_URL || 'https://netfly-pwa-temp-production.up.railway.app';
  const candidates = [...new Set([PWA_URL, fallbackUrl])];
  const failures = [];
  for (const baseUrl of candidates) {
    try {
      const page = await fetch(baseUrl, { redirect: 'follow' });
      if (!page.ok) throw new Error(`HTTP ${page.status}`);
      const html = await page.text();
      const scripts = [...html.matchAll(/src=["']([^"']+\\.js)(?:\\?[^"']*)?["']/g)].map((m) => m[1]);
      if (!scripts.length) throw new Error('aucun bundle JavaScript trouvé');
      let supabaseUrl = null;
      let anonKey = null;
      for (const s of scripts) {
        const url = s.startsWith('http') ? s : new URL(s, baseUrl).toString();
        let js = '';
        try {
          const response = await fetch(url);
          if (!response.ok) continue;
          js = await response.text();
        } catch {
          continue;
        }
        supabaseUrl ||= js.match(/https:\\/\\/[a-z0-9-]+\\.supabase\\.co/)?.[0] || null;
        const key = js.match(/["'](sb_publishable_[A-Za-z0-9_-]{20,}|eyJhbGciOi[A-Za-z0-9_-]{80,}?\\.[A-Za-z0-9_-]{20,}?\\.[A-Za-z0-9_-]{20,}?)["']/);
        if (key && !anonKey) anonKey = key[1];
        if (supabaseUrl && anonKey) return { supabaseUrl, anonKey };
      }
      throw new Error(`config Supabase introuvable (url=${supabaseUrl}, clé=${anonKey ? 'ok' : 'absente'})`);
    } catch (error) {
      failures.push(`${baseUrl}: ${error.message}`);
    }
  }
  throw new Error(`impossible d'extraire la config Supabase — ${failures.join(' ; ')}`);
}

async function rpc(config, fn, args) {
  const r = await fetch(`${config.supabaseUrl}/rest/v1/rpc/${fn}`, {
    method: 'POST',
    headers: {
      apikey: config.anonKey,
      Authorization: `Bearer ${config.anonKey}`,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify(args),
  });
  const text = await r.text();
  if (!r.ok) throw new Error(`rpc ${fn} -> HTTP ${r.status} : ${text.slice(0, 400)}`);
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

/* --------------------------- TOTP (RFC 6238) --------------------------- */

const B32 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';

function base32Decode(secret) {
  const clean = secret.toUpperCase().replace(/=+$/, '').replace(/\s+/g, '');
  let bits = 0;
  let value = 0;
  const out = [];
  for (const c of clean) {
    const idx = B32.indexOf(c);
    if (idx < 0) continue;
    value = (value << 5) | idx;
    bits += 5;
    if (bits >= 8) {
      out.push((value >>> (bits - 8)) & 0xff);
      bits -= 8;
    }
  }
  return Buffer.from(out);
}

export function totpCode(secret, at = Date.now()) {
  const counter = Math.floor(at / 30000);
  const buf = Buffer.alloc(8);
  buf.writeUInt32BE(Math.floor(counter / 2 ** 32), 0);
  buf.writeUInt32BE(counter >>> 0, 4);
  const hmac = crypto.createHmac('sha1', base32Decode(secret)).update(buf).digest();
  const offset = hmac[hmac.length - 1] & 0xf;
  const code = ((hmac[offset] & 0x7f) << 24) | (hmac[offset + 1] << 16) | (hmac[offset + 2] << 8) | hmac[offset + 3];
  return String(code % 1_000_000).padStart(6, '0');
}

/* ------------------------ Compte E2E jetable ------------------------ */

export async function createE2EAccount() {
  const config = await extractSupabaseConfig();
  const username = `${USERNAME_PREFIX}${rnd(8)}`;
  const password = `CiE2e-${rnd(12)}!`;
  const deviceId = `ci-device-${rnd(10)}`;

  const signup = await rpc(config, 'account_signup', {
    p_username: username,
    p_password: password,
    p_device_id: deviceId,
  });
  if (signup?.ok !== true || !signup.token || !signup.totp_secret) {
    throw new Error(`account_signup inattendu : ${JSON.stringify(signup).slice(0, 400)}`);
  }

  const confirm = await rpc(config, 'account_confirm_totp', {
    p_token: signup.token,
    p_code: totpCode(signup.totp_secret),
  });
  if (confirm?.ok !== true) {
    throw new Error(`account_confirm_totp refusé : ${JSON.stringify(confirm).slice(0, 400)}`);
  }

  const profileName = `CI ${rnd(4).toUpperCase()}`;
  const profile = await rpc(config, 'profile_upsert', {
    p_token: signup.token,
    p_profile_id: null,
    p_name: profileName,
    p_avatar: null,
    p_is_kid: false,
    p_max_age: 18,
    p_pin: null,
    p_clear_pin: false,
    p_parent_pin: null,
  });
  if (profile?.ok !== true || !profile.profile) {
    throw new Error(`profile_upsert inattendu : ${JSON.stringify(profile).slice(0, 400)}`);
  }

  return {
    config,
    username,
    password,
    token: signup.token,
    totpSecret: signup.totp_secret,
    profileName,
    profileId: profile.profile.id,
  };
}

/**
 * CHANTIER 2 (recadrage 17/12) : simule le PROFIL PERIMÉ de l'utilisateur —
 * des dépôts intégrés dont l'URL amont est morte (CuxPlug supprimé, CNC.json
 * déplacé de main/ vers builds/), comme ils étaient enregistrés en base avant
 * le déménagement. La PWA doit les MIGRER au chargement (migration
 * loadProfileRepos) : l'écran Extensions ne doit plus afficher ces URLs, et
 * la synchronisation doit réussir.
 */
export async function seedStaleProfileRepos(account, repos) {
  for (const r of repos) {
    const d = await rpc(account.config, 'profile_repos_set', {
      p_token: account.token,
      p_profile_id: account.profileId,
      p_repo_url: r.url,
      p_repo_name: r.name,
      p_enabled: r.enabled !== false,
    });
    if (d?.ok !== true) throw new Error(`profile_repos_set(${r.url}) inattendu : ${JSON.stringify(d).slice(0, 300)}`);
  }
}
