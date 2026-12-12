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

export const PWA_URL = 'https://netfly-pwa-temp-production.up.railway.app';

const USERNAME_PREFIX = 'ci_e2e_';

function rnd(n) {
  return Array.from(crypto.randomBytes(n)).map((b) => (b % 36).toString(36)).join('').padEnd(n, '0').slice(0, n);
}

/** Extrait { supabaseUrl, anonKey } du bundle servi par Railway. */
export async function extractSupabaseConfig() {
  const html = await (await fetch(PWA_URL, { redirect: 'follow' })).text();
  const scripts = [...html.matchAll(/src="([^"]+\.js)"/g)].map((m) => m[1]);
  if (!scripts.length) throw new Error(`aucun script trouvé dans ${PWA_URL}`);
  let supabaseUrl = null;
  let anonKey = null;
  for (const s of scripts) {
    const url = s.startsWith('http') ? s : new URL(s, PWA_URL).toString();
    let js = '';
    try {
      js = await (await fetch(url)).text();
    } catch {
      continue;
    }
    supabaseUrl ||= js.match(/https:\/\/[a-z0-9-]+\.supabase\.co/)?.[0] || null;
    // Clé publique Supabase : ancien format JWT (eyJ...) ou nouveau format
    // « sb_publishable_... » (migration Supabase 2025) — les deux passent en
    // second argument de createClient.
    const key = js.match(/["'](sb_publishable_[A-Za-z0-9_-]{20,}|eyJhbGciOi[A-Za-z0-9_-]{80,}?\.[A-Za-z0-9_-]{20,}?\.[A-Za-z0-9_-]{20,}?)["']/);
    if (key && !anonKey) anonKey = key[1];
    if (supabaseUrl && anonKey) break;
  }
  if (!supabaseUrl || !anonKey) throw new Error(`config Supabase introuvable dans le bundle (url=${supabaseUrl}, key=${anonKey ? 'ok' : 'absente'})`);
  return { supabaseUrl, anonKey };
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
