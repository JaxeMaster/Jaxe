// The tester login, for launchers that offer it. Whoever has a tester role in the Fluxer community gets the tester
// limits by logging in with that account. Nobody handles a key: the one made here stays inside the launcher. The keys
// made on the admin page (worker.js) work with or without it.
//
// Fluxer's OAuth2 only tells who somebody is (scope identify): no scope shows a member's roles. So the
// application's bot, a member of the community, reads them. The client secret and the bot token stay in this
// Worker; the user's own Fluxer token is used once here, then revoked. The launcher never gets it.
//
//   GET  /v1/login    -> { ok, authorize, client_id }: where the launcher sends the browser. Fluxer sends it back
//                        to a port of 127.0.0.1 the launcher listens on, with a code (PKCE).
//   POST /v1/login    { code, verifier, redirect_uri } -> { ok, key, name }
//   POST /v1/logout   { key } -> { ok }
//
// The launcher sends the key with its reports in X-Jaxe-Tester. The role is looked up again at the
// first report an hour or more after the last look: who lost it is logged out.

import { fail, fromLauncher, HOUR_MS, DAY_MS, json, randomToken, sha256Hex } from './util.js';

const CHECK_MS = HOUR_MS;
const RETRY_MS = 5 * 60_000; // after a failed look, so a refused bot token is not tried at every report
const TRUST_MS = 7 * DAY_MS; // how long the last answer holds while Fluxer cannot be asked
const UNUSED_MS = 90 * DAY_MS;
const TRIES_PER_HOUR = 20; // per address
const KEYS_PER_USER = 10; // one per PC; the oldest goes
const FLUXER_TIMEOUT_MS = 8000;

const SNOWFLAKE = /^\d{5,25}$/;
const REDIRECT_URI = /^http:\/\/127\.0\.0\.1:\d{4,5}\/callback$/;
const VERIFIER = /^[A-Za-z0-9_-]{43,128}$/;

// The login's settings; null (login off) while any is missing.
export function loginConfig(env) {
    const roles = String(env.FLUXER_TESTER_ROLE_IDS || '').split(/[\s,]+/).filter(Boolean);
    const cfg = {
        api: String(env.FLUXER_API || 'https://fluxer.com/api/v1').replace(/\/+$/, ''),
        clientId: String(env.FLUXER_CLIENT_ID || '').trim(),
        clientSecret: String(env.FLUXER_CLIENT_SECRET || '').trim(),
        botToken: String(env.FLUXER_BOT_TOKEN || '').trim(),
        guildId: String(env.FLUXER_GUILD_ID || '').trim(),
        roles,
    };
    const ids = [cfg.clientId, cfg.guildId, ...roles];
    return roles.length && cfg.clientSecret && cfg.botToken && ids.every((id) => SNOWFLAKE.test(id)) ? cfg : null;
}

// ---- in the Durable Object ----

// The keys made by logging in, kept only as hashes. checked: when the role was last seen; next: when to look again.
export function openLogins(sql) {
    sql.exec(
        'CREATE TABLE IF NOT EXISTS logins (key_hash TEXT PRIMARY KEY, fluxer_id TEXT NOT NULL, name TEXT NOT NULL, ' +
            'created INTEGER NOT NULL, checked INTEGER NOT NULL, next INTEGER NOT NULL)',
    );
    return {
        byHash: (h) => sql.exec('SELECT fluxer_id AS fluxerId, name, checked, next FROM logins WHERE key_hash = ?', h).toArray()[0],
        add: (h, fluxerId, name, now) => {
            sql.exec('INSERT INTO logins (key_hash, fluxer_id, name, created, checked, next) VALUES (?, ?, ?, ?, ?, ?)', h, fluxerId, name, now, now, now + CHECK_MS);
            sql.exec(
                'DELETE FROM logins WHERE fluxer_id = ? AND key_hash NOT IN ' +
                    '(SELECT key_hash FROM logins WHERE fluxer_id = ? ORDER BY created DESC, rowid DESC LIMIT ?)',
                fluxerId, fluxerId, KEYS_PER_USER,
            );
        },
        confirm: (fluxerId, now) => sql.exec('UPDATE logins SET checked = ?, next = ? WHERE fluxer_id = ?', now, now + CHECK_MS, fluxerId),
        postpone: (fluxerId, now) => sql.exec('UPDATE logins SET next = ? WHERE fluxer_id = ?', now + RETRY_MS, fluxerId),
        remove: (h) => sql.exec('DELETE FROM logins WHERE key_hash = ?', h),
        removeUser: (fluxerId) => sql.exec('DELETE FROM logins WHERE fluxer_id = ?', fluxerId),
        sweep: (now) => sql.exec('DELETE FROM logins WHERE checked < ?', now - UNUSED_MS),
    };
}

// The login behind a key, or null. `role` is what the Worker just read, when it did (see admitKey).
//   check    the role is due for a look: read it and ask again
//   trusted  the last look is recent enough to count
export function findLogin(logins, keyHash, role, now) {
    const row = logins.byHash(keyHash);
    if (!row) return null;
    const { fluxerId, name } = row;
    if (role === 'no') {
        logins.removeUser(fluxerId);
        return null;
    }
    if (role === 'yes') logins.confirm(fluxerId, now);
    if (role === 'unknown') logins.postpone(fluxerId, now);
    return { fluxerId, name, check: !role && now >= row.next, trusted: role === 'yes' || now - row.checked < TRUST_MS };
}

export function handleLogin(store, logins, ask, now) {
    if (ask.op === 'login.try') {
        const key = `login:${ask.ipHash}:${Math.floor(now / HOUR_MS)}`;
        if (store.get(key) >= TRIES_PER_HOUR) return { ok: false };
        store.bump(key, now + HOUR_MS);
    } else if (ask.op === 'login.add') {
        logins.add(ask.keyHash, ask.fluxerId, ask.name, now);
    } else {
        logins.remove(ask.keyHash);
    }
    return { ok: true };
}

// ---- Fluxer ----

const callFluxer = (cfg, path, init = {}) =>
    fetch(cfg.api + path, { ...init, redirect: 'manual', signal: AbortSignal.timeout(FLUXER_TIMEOUT_MS) });
const postForm = (cfg, path, fields) =>
    callFluxer(cfg, path, { method: 'POST', body: new URLSearchParams({ ...fields, client_id: cfg.clientId, client_secret: cfg.clientSecret }) });

// Whether a user has a tester role: 'yes', 'no', or 'unknown' when Fluxer gave no clear answer.
export async function readRole(cfg, fluxerId) {
    if (!cfg) return 'unknown';
    try {
        const res = await callFluxer(cfg, `/guilds/${cfg.guildId}/members/${fluxerId}`, { headers: { authorization: `Bot ${cfg.botToken}` } });
        const body = await res.json().catch(() => null);
        if (res.ok && Array.isArray(body?.roles)) return body.roles.some((r) => cfg.roles.includes(String(r))) ? 'yes' : 'no';
        // Only this 404 is about the user. Any other failure is the bot's (token, not in the community) or Fluxer's.
        if (res.status === 404 && body?.code === 'UNKNOWN_MEMBER') return 'no';
        console.error(`login: reading roles failed: HTTP ${res.status} ${body?.code || ''}`);
    } catch (e) {
        console.error(`login: reading roles failed: ${e?.name}`);
    }
    return 'unknown';
}

// Who logged in: { id, name }, or null when Fluxer does not take the code. Throws when Fluxer gave no clear answer.
async function readUser(cfg, code, verifier, redirectUri) {
    const res = await postForm(cfg, '/oauth2/token', { grant_type: 'authorization_code', code, code_verifier: verifier, redirect_uri: redirectUri });
    const token = await res.json().catch(() => null);
    if (token?.error === 'invalid_grant') return null;
    if (!res.ok || !token?.access_token) throw new Error(`token: HTTP ${res.status} ${token?.error || ''}`);
    try {
        const who = await callFluxer(cfg, '/oauth2/userinfo', { headers: { authorization: `Bearer ${token.access_token}` } });
        const user = await who.json().catch(() => null);
        const id = String(user?.id || '');
        if (!who.ok || !SNOWFLAKE.test(id)) throw new Error(`userinfo: HTTP ${who.status}`);
        const tag = `${user.username}#${user.discriminator}`;
        return { id, name: /^\w{1,32}#\d{1,6}$/.test(tag) ? tag : id };
    } finally {
        // Not needed again: from here on only the bot looks. (Revokes the refresh token with it.)
        await postForm(cfg, '/oauth2/token/revoke', { token: token.access_token, token_type_hint: 'access_token' }).catch(() => {});
    }
}

// ---- the calls ----

export async function login(request, env, url, askLimiter) {
    if (!fromLauncher(request)) return fail(403, 'forbidden');
    const cfg = loginConfig(env);
    if (request.method === 'GET' && url.pathname === '/v1/login') {
        return cfg ? json(200, { ok: true, authorize: `${cfg.api}/oauth2/authorize`, client_id: cfg.clientId }) : fail(503, 'login_off');
    }
    if (request.method !== 'POST') return fail(405, 'method');
    const length = Number(request.headers.get('content-length'));
    if (!(length > 0 && length <= 2048)) return fail(413, 'too_large');
    const body = await request.json().catch(() => null);
    try {
        if (url.pathname === '/v1/logout') {
            await askLimiter(env, { op: 'login.end', keyHash: await sha256Hex(String(body?.key)) });
            return json(200, { ok: true });
        }
        if (!cfg) return fail(503, 'login_off');
        const { code, verifier, redirect_uri: redirectUri } = body || {};
        if (typeof code !== 'string' || !code || code.length > 256 || !VERIFIER.test(verifier) || !REDIRECT_URI.test(redirectUri)) return fail(400, 'bad_login');
        const ip = request.headers.get('cf-connecting-ip') || 'unknown';
        const ipHash = (await sha256Hex(`${env.IP_SALT || ''}:login:${ip}`)).slice(0, 24);
        if (!(await askLimiter(env, { op: 'login.try', ipHash })).ok) return fail(429, 'too_many_logins');

        const user = await readUser(cfg, code, verifier, redirectUri);
        if (!user) return fail(400, 'bad_login');
        const role = await readRole(cfg, user.id);
        if (role === 'no') return fail(403, 'not_tester');
        if (role !== 'yes') return fail(502, 'fluxer_failed');
        const key = `jxt_fx_${randomToken()}`;
        await askLimiter(env, { op: 'login.add', keyHash: await sha256Hex(key), fluxerId: user.id, name: user.name });
        return json(200, { ok: true, key, name: user.name });
    } catch (e) {
        console.error(`login: ${e?.message}`);
        return fail(502, 'fluxer_failed');
    }
}
