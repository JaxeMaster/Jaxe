// jaxe report relay: a Cloudflare Worker between the launcher and a Fluxer channel.
//
// The launcher is open source, so it can hold no secret: it posts crash reports and feedback here, and only this
// Worker knows the channel's webhook URL (the FLUXER_WEBHOOK_URL secret). Everything a client sends is untrusted:
// it is rate limited per address, checked against a fixed schema, cut to size and rendered inside code blocks
// before anything reaches the channel. Nothing is stored but short-lived counters (addresses only as salted hashes),
// the tester keys and who logged in as a tester (Fluxer ID, tag, a hash of the login's key).
//
// This file takes the reports; login.js logs testers in with Fluxer (/v1/login), admin.js is the admin page.
//
// POST /v1/report   multipart/form-data
//   meta   JSON: { kind: "crash" | "feedback", version, gpu, cpu, vram_gb, ram_gb, os, profile, lang,
//                  signature (16 hex, crash), summary (crash headline), message (the user's words),
//                  launcher_version, engine_sha256, run_mode, started_utc (optional crash fields) }
//   logs   optional .zip of text logs (flat; .log .err .txt .ini entries only)
//   header X-Jaxe-Tester (optional): a tester key (made on the admin page, /admin, or by logging in with Fluxer).
//          A known key gets the tester limits instead of the address's, every report in full and its tester's
//          name on the message; an unknown one is refused (bad_tester_key), so a tester notices a mistyped key.
// Answers JSON: { ok: true, id, duplicate } or { ok: false, error }.

import { ADMIN_CSS, ADMIN_HTML, ADMIN_JS } from './admin.js';
import { findLogin, handleLogin, login, loginConfig, openLogins, readRole } from './login.js';
import { DAY_MS, fail, fromLauncher, HOUR_MS, json, randomToken, sha256Hex } from './util.js';

// A crash signature past its full reports only posts a one-line count at these totals.
const MILESTONES = new Set([5, 10, 25, 50, 100, 250, 500, 1000]);
const ZIP_ENTRY_NAME = /^[\w .()+-]{1,120}\.(log|err|txt|ini)$/i;
const MAX_ZIP_ENTRIES = 16;
const MAX_UNPACKED_BYTES = 64 * 1024 * 1024;

function limits(env) {
    const num = (v, d) => {
        const n = Number(v);
        return Number.isFinite(n) && n > 0 ? Math.floor(n) : d;
    };
    return {
        maxZipBytes: num(env.MAX_ZIP_BYTES, 2 * 1024 * 1024),
        ipPerHour: num(env.IP_PER_HOUR, 3),
        ipPerDay: num(env.IP_PER_DAY, 8),
        globalPerDay: num(env.GLOBAL_PER_DAY, 300),
        fullPerSignature: num(env.FULL_PER_SIGNATURE, 3),
        testerPerHour: num(env.TESTER_PER_HOUR, 30),
        testerPerDay: num(env.TESTER_PER_DAY, 200),
    };
}

// Control and invisible characters (zero width, direction overrides, line separators), built from their numbers so
// this file stays plain ASCII.
const INVISIBLE = new RegExp(
    '[' +
        [[0x00, 0x1f], [0x7f, 0x9f], [0x200b, 0x200f], [0x2028, 0x202e], [0x2066, 0x2069], [0xfeff, 0xfeff]]
            .map(([a, b]) => `\\u${a.toString(16).padStart(4, '0')}-\\u${b.toString(16).padStart(4, '0')}`)
            .join('') +
        ']+',
    'g',
);
const ZWSP = String.fromCharCode(0x200b);

// One line of client text, safe to show: no control characters, no backticks (the text sits in a code block and
// must not close it), and no '@' that could read as a mention.
export function cleanLine(value, max) {
    if (typeof value !== 'string') return '';
    return value
        .replace(INVISIBLE, ' ')
        .replace(/`/g, "'")
        .replace(/@/g, '@' + ZWSP)
        .replace(/\s+/g, ' ')
        .trim()
        .slice(0, max);
}

// The same for the user's own words, which keep their line breaks (at most 30 lines).
export function cleanText(value, max) {
    if (typeof value !== 'string') return '';
    return value
        .replace(/\r\n?/g, '\n')
        .split('\n')
        .map((l) => cleanLine(l, max))
        .filter((l, i, all) => l || (i > 0 && all[i - 1]))
        .slice(0, 30)
        .join('\n')
        .trim()
        .slice(0, max);
}

function cleanInt(value, max) {
    const n = Number(value);
    return Number.isFinite(n) && n >= 0 && n <= max ? Math.round(n) : 0;
}

// The report's fields, each cut to its size; null when the report is not one this relay takes.
export function parseMeta(raw) {
    if (typeof raw !== 'string' || raw.length > 16_384) return null;
    let m;
    try {
        m = JSON.parse(raw);
    } catch {
        return null;
    }
    if (!m || typeof m !== 'object' || Array.isArray(m)) return null;
    if (m.kind !== 'crash' && m.kind !== 'feedback') return null;
    const version = cleanLine(m.version, 32);
    if (!/^[\w.+-]{1,32}$/.test(version)) return null;
    const meta = {
        kind: m.kind,
        version,
        gpu: cleanLine(m.gpu, 80),
        cpu: cleanLine(m.cpu, 80),
        vramGb: cleanInt(m.vram_gb, 1024),
        ramGb: cleanInt(m.ram_gb, 8192),
        os: cleanLine(m.os, 40),
        profile: cleanLine(m.profile, 40),
        lang: cleanLine(m.lang, 24),
        signature: typeof m.signature === 'string' && /^[0-9a-f]{16}$/.test(m.signature) ? m.signature : '',
        summary: cleanLine(m.summary, 300),
        message: cleanText(m.message, 1500),
    };
    if (meta.kind === 'feedback' && meta.message.length < 10) return null;
    // Older launchers sent their own version, even when reporting an older run.
    if (meta.kind === 'crash' && typeof m.launcher_version === 'string' && /^[\w.+-]{1,32}$/.test(m.launcher_version)) {
        meta.launcherVersion = m.launcher_version;
        if (typeof m.engine_sha256 === 'string' && /^[a-f0-9]{64}$/i.test(m.engine_sha256)) {
            meta.engine = m.engine_sha256.toLowerCase();
        }
        if (['play', 'benchmark', 'tune', 'script'].includes(m.run_mode)) meta.mode = m.run_mode;
        if (typeof m.started_utc === 'string' && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(m.started_utc)
            && Number.isFinite(Date.parse(m.started_utc))) meta.started = m.started_utc;
    }
    return meta;
}

// Whether `bytes` is a small flat zip of text logs: read from its central directory, nothing is unpacked.
// Returns null when it is, or the reason it is not.
export function checkZip(bytes, maxBytes) {
    if (bytes.length > maxBytes) return 'too_large';
    if (bytes.length < 22) return 'not_a_zip';
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    if (view.getUint32(0, true) !== 0x04034b50) return 'not_a_zip';
    let end = -1;
    for (let i = bytes.length - 22; i >= Math.max(0, bytes.length - 22 - 65_535); i--) {
        if (view.getUint32(i, true) === 0x06054b50) {
            end = i;
            break;
        }
    }
    if (end < 0) return 'not_a_zip';
    const count = view.getUint16(end + 10, true);
    const dirSize = view.getUint32(end + 12, true);
    let at = view.getUint32(end + 16, true);
    if (count < 1 || count > MAX_ZIP_ENTRIES) return 'bad_entries';
    if (at + dirSize > end) return 'not_a_zip';
    let unpacked = 0;
    for (let n = 0; n < count; n++) {
        if (at + 46 > end || view.getUint32(at, true) !== 0x02014b50) return 'not_a_zip';
        unpacked += view.getUint32(at + 24, true);
        const nameLen = view.getUint16(at + 28, true);
        const extraLen = view.getUint16(at + 30, true);
        const commentLen = view.getUint16(at + 32, true);
        if (at + 46 + nameLen > end) return 'not_a_zip';
        const name = new TextDecoder().decode(bytes.subarray(at + 46, at + 46 + nameLen));
        if (!ZIP_ENTRY_NAME.test(name)) return 'bad_entries';
        at += 46 + nameLen + extraLen + commentLen;
    }
    if (unpacked > MAX_UNPACKED_BYTES) return 'too_large';
    return null;
}

// ---- limits ----
// Counters over a store of { get(key) -> number, bump(key, expires) }. Every key names its hour or day, so a
// counter is never reused and an expired one only waits to be swept.

// One request from an address: false once the address is over its hour or its day.
export function admitAddress(store, ipHash, now, lim) {
    const hourKey = `ip:h:${ipHash}:${Math.floor(now / HOUR_MS)}`;
    const dayKey = `ip:d:${ipHash}:${Math.floor(now / DAY_MS)}`;
    if (store.get(hourKey) >= lim.ipPerHour || store.get(dayKey) >= lim.ipPerDay) return false;
    store.bump(hourKey, now + HOUR_MS);
    store.bump(dayKey, now + DAY_MS);
    return true;
}

// One request from a tester (by name, from any address): false once the tester is over their hour or day.
export function admitTester(store, name, now, lim) {
    const hourKey = `t:h:${name}:${Math.floor(now / HOUR_MS)}`;
    const dayKey = `t:d:${name}:${Math.floor(now / DAY_MS)}`;
    if (store.get(hourKey) >= lim.testerPerHour || store.get(dayKey) >= lim.testerPerDay) return false;
    store.bump(hourKey, now + HOUR_MS);
    store.bump(dayKey, now + DAY_MS);
    return true;
}

// One valid report: what to do with it. 'full' posts it with its logs, 'count' posts one line (a crash many
// players hit), 'quiet' posts nothing (counted only), 'closed' when the channel had its fill for today.
// A tester's report is always posted in full and is outside the channel's daily cap (their own limits hold).
export function admitReport(store, signature, now, lim, tester = false) {
    const day = Math.floor(now / DAY_MS);
    const globalKey = `g:${day}`;
    let seen = 1;
    let action = 'full';
    if (signature) {
        const sigKey = `sig:${signature}:${day}`;
        store.bump(sigKey, now + DAY_MS);
        seen = store.get(sigKey);
        if (seen > lim.fullPerSignature && !tester) action = MILESTONES.has(seen) ? 'count' : 'quiet';
    }
    if (tester) return { action, seen };
    if (action === 'quiet') return { action, seen };
    if (store.get(globalKey) >= lim.globalPerDay) return { action: 'closed', seen };
    store.bump(globalKey, now + DAY_MS);
    return { action, seen };
}

// ---- tester keys ----
// Kept in the Durable Object's table (name, Fluxer ID, key, key hash), managed on the admin page (/admin).

// A name: letters, digits, dot, dash, underscore, and a Fluxer tag after '#' if wanted (Karakus#3549).
export const TESTER_NAME = /^[A-Za-z0-9_.-]{1,32}(#\d{1,6})?$/;
export const FLUXER_ID = /^(\d{5,25})?$/;
export const TESTER_KEY = /^jxt_[A-Za-z0-9_-]{16,100}$/;

export const newTesterKey = () => `jxt_${randomToken()}`;

// One tester-key request: the tester's limits for a known key; an unknown key counts against the address (so
// guessing keys costs the same as sending reports). A key from a Fluxer login whose role is due for a look is not
// counted yet: { check } names the user, and the Worker asks again with the role it read (ask.role).
export function admitKey(store, testers, logins, ask, now) {
    const { keyHash, ipHash, limits: lim } = ask;
    const name = testers.byHash(keyHash);
    if (name) return { ok: admitTester(store, name, now, lim), known: true, name };
    const found = findLogin(logins, keyHash, ask.role, now);
    if (found?.check) return { check: found.fluxerId };
    // (All PCs of one user share their limits. No admin-made name has a colon.)
    if (found?.trusted) return { ok: admitTester(store, `fx:${found.fluxerId}`, now, lim), known: true, name: found.name };
    // A login Fluxer could not confirm for days: taken as anybody's report.
    return { ok: admitAddress(store, ipHash, now, lim), known: Boolean(found) };
}

// Failed admin logins: 10 an hour per address, then the address waits; 50 an hour from everywhere together,
// then every login waits for the hour (against guessing from many addresses).
const ADMIN_FAILS_PER_HOUR = 10;
const ADMIN_FAILS_PER_HOUR_ALL = 50;

// An admin request, once the Worker checked the password (authed). Answers { status, body }.
export function adminAction(store, testers, ask, now) {
    const failKey = `adm:${ask.ipHash}:${Math.floor(now / HOUR_MS)}`;
    const allKey = `adm:all:${Math.floor(now / HOUR_MS)}`;
    if (store.get(failKey) >= ADMIN_FAILS_PER_HOUR || store.get(allKey) >= ADMIN_FAILS_PER_HOUR_ALL) {
        return { status: 429, body: { ok: false, error: 'too_many_attempts' } };
    }
    if (!ask.authed) {
        store.bump(failKey, now + HOUR_MS);
        store.bump(allKey, now + HOUR_MS);
        return { status: 401, body: { ok: false, error: 'wrong_password' } };
    }
    const done = () => ({ status: 200, body: { ok: true, testers: testers.list() } });
    const bad = (error) => ({ status: 400, body: { ok: false, error } });
    const a = ask.action || {};
    const name = String(a.name || '');
    const fluxerId = String(a.fluxerId ?? '').trim();
    switch (a.op) {
        case 'list':
            return done();
        case 'add':
            if (!TESTER_NAME.test(name)) return bad('bad_name');
            if (!FLUXER_ID.test(fluxerId)) return bad('bad_fluxer_id');
            if (testers.taken(name)) return bad('name_taken');
            if (testers.byHash(ask.keyHash)) return bad('key_taken');
            testers.add(name, fluxerId, ask.key, ask.keyHash, now);
            return done();
        case 'update':
            if (!testers.get(name)) return bad('unknown_name');
            if (!FLUXER_ID.test(fluxerId)) return bad('bad_fluxer_id');
            testers.update(name, fluxerId);
            return done();
        case 'rename': {
            const newName = String(a.newName || '');
            if (!testers.get(name)) return bad('unknown_name');
            if (!TESTER_NAME.test(newName)) return bad('bad_name');
            // (Taken by another tester in any letter case; changing the case of one's own name is fine.)
            if (testers.taken(newName, name)) return bad('name_taken');
            testers.rename(name, newName);
            return done();
        }
        case 'newKey':
            if (!testers.get(name)) return bad('unknown_name');
            testers.setKey(name, ask.key, ask.keyHash);
            return done();
        case 'remove':
            if (!testers.get(name)) return bad('unknown_name');
            testers.remove(name);
            return done();
        default:
            return bad('bad_op');
    }
}

// Everything the Durable Object is asked, over a counter store and the tables of testers and Fluxer logins.
export function handleAsk(store, testers, logins, ask, now) {
    switch (ask.op) {
        case 'address':
            return { status: 200, body: { ok: admitAddress(store, ask.ipHash, now, ask.limits) } };
        case 'key':
            return { status: 200, body: admitKey(store, testers, logins, ask, now) };
        case 'report':
            return { status: 200, body: admitReport(store, ask.signature, now, ask.limits, Boolean(ask.tester)) };
        case 'admin':
            return adminAction(store, testers, ask, now);
        case 'login.try':
        case 'login.add':
        case 'login.end':
            return { status: 200, body: handleLogin(store, logins, ask, now) };
        default:
            return { status: 400, body: { ok: false, error: 'bad_op' } };
    }
}

// The counters' and testers' home: one Durable Object (SQLite-backed, so it runs on the free plan), which handles
// one request at a time, so a check and its count cannot race.
export class Limiter {
    constructor(state) {
        const sql = state.storage.sql;
        this.sql = sql;
        sql.exec('CREATE TABLE IF NOT EXISTS hits (k TEXT PRIMARY KEY, n INTEGER NOT NULL, exp INTEGER NOT NULL)');
        sql.exec(
            'CREATE TABLE IF NOT EXISTS testers (name TEXT PRIMARY KEY, fluxer_id TEXT NOT NULL, key TEXT NOT NULL, ' +
                'key_hash TEXT NOT NULL UNIQUE, created INTEGER NOT NULL)',
        );
        this.logins = openLogins(sql);
        this.swept = 0;
        const one = (q, ...args) => sql.exec(q, ...args).toArray()[0];
        this.store = {
            get: (k) => Number(one('SELECT n FROM hits WHERE k = ?', k)?.n || 0),
            bump: (k, exp) => sql.exec('INSERT INTO hits (k, n, exp) VALUES (?, 1, ?) ON CONFLICT(k) DO UPDATE SET n = n + 1', k, exp),
        };
        this.testers = {
            byHash: (h) => (h ? one('SELECT name FROM testers WHERE key_hash = ?', h)?.name || '' : ''),
            get: (name) => one('SELECT name FROM testers WHERE name = ?', name)?.name || '',
            taken: (name, except = '') =>
                Boolean(one('SELECT name FROM testers WHERE name = ? COLLATE NOCASE AND name != ?', name, except)),
            rename: (name, newName) => sql.exec('UPDATE testers SET name = ? WHERE name = ?', newName, name),
            list: () =>
                sql
                    .exec('SELECT name, fluxer_id, key, created FROM testers ORDER BY created, name')
                    .toArray()
                    .map((r) => ({ name: r.name, fluxerId: r.fluxer_id, key: r.key, created: Number(r.created) })),
            add: (name, fluxerId, key, hash, now) =>
                sql.exec('INSERT INTO testers (name, fluxer_id, key, key_hash, created) VALUES (?, ?, ?, ?, ?)', name, fluxerId, key, hash, now),
            update: (name, fluxerId) => sql.exec('UPDATE testers SET fluxer_id = ? WHERE name = ?', fluxerId, name),
            setKey: (name, key, hash) => sql.exec('UPDATE testers SET key = ?, key_hash = ? WHERE name = ?', key, hash, name),
            remove: (name) => sql.exec('DELETE FROM testers WHERE name = ?', name),
        };
    }

    async fetch(request) {
        const ask = await request.json();
        const now = Date.now();
        if (now - this.swept > HOUR_MS) {
            this.sql.exec('DELETE FROM hits WHERE exp < ?', now);
            this.logins.sweep(now);
            this.swept = now;
        }
        const r = handleAsk(this.store, this.testers, this.logins, ask, now);
        return Response.json(r.body, { status: r.status });
    }
}

async function askLimiter(env, body) {
    const stub = env.LIMITER.get(env.LIMITER.idFromName('global'));
    const res = await stub.fetch('https://limiter/', { method: 'POST', body: JSON.stringify(body) });
    if (!res.ok && body.op !== 'admin') throw new Error(`limiter ${res.status}`);
    return body.op === 'admin' ? { status: res.status, body: await res.json() } : res.json();
}

// ---- the channel ----

export function renderMessage(meta, id, admit, hasLogs, tester = '') {
    const legacy = meta.kind === 'crash' && !meta.launcherVersion;
    if (admit.action === 'count') {
        const build = legacy ? `launcher ${meta.version} (run version unknown)` : `run ${meta.version}`;
        return `**Crash \`${meta.signature}\`** reported **${admit.seen}x** today. Latest: ${build}, ${meta.gpu || 'unknown card'}.`;
    }
    const title = (meta.kind === 'crash' ? 'Crash report' : 'Feedback') + (tester ? ` from tester ${cleanLine(tester, 39)}` : '');
    const sig = meta.signature ? ` \`${meta.signature}\`${admit.seen > 1 ? ` (#${admit.seen} today)` : ''}` : '';
    const profile = meta.profile ? `  (profile ${meta.profile})` : '';
    const facts = [];
    if (meta.kind === 'feedback') facts.push(`jaxe:    ${meta.version}${profile}`);
    else if (legacy) facts.push(`Launcher: ${meta.version} (run version unknown)${profile}`);
    else {
        facts.push(`Run:      ${meta.version}${profile}`);
        if (meta.mode || meta.started) facts.push(`Session:  ${[meta.mode, meta.started].filter(Boolean).join('  ')}`);
        if (meta.engine) facts.push(`Engine:   ${meta.engine.slice(0, 12)} (SHA-256 prefix)`);
        if (meta.launcherVersion !== meta.version) facts.push(`Launcher: ${meta.launcherVersion}`);
    }
    facts.push(
        `GPU:     ${meta.gpu || '?'}${meta.vramGb ? `, ${meta.vramGb} GB` : ''}`,
        `CPU:     ${meta.cpu || '?'}${meta.ramGb ? `, ${meta.ramGb} GB RAM` : ''}`,
        `Windows: ${meta.os || '?'}${meta.lang ? `  (${meta.lang})` : ''}`,
    );
    if (meta.summary) facts.push(`Crash:   ${meta.summary}`);
    let text = `**${title}**${sig} - ref \`${id}\`\n\`\`\`\n${facts.join('\n')}\n\`\`\``;
    if (meta.message) text += `\n\`\`\`\n${meta.message}\n\`\`\``;
    if (meta.kind === 'crash' && !hasLogs) text += '\n(no logs attached)';
    return text.slice(0, 3900);
}

async function postToChannel(env, content, file, fileName) {
    const payload = { content, username: 'jaxe reports', allowed_mentions: { parse: [] } };
    const send = (withFile) => {
        const form = new FormData();
        if (withFile) {
            form.append('payload_json', JSON.stringify({ ...payload, attachments: [{ id: 0, filename: fileName }] }));
            form.append('files[0]', new Blob([file], { type: 'application/zip' }), fileName);
        } else {
            form.append('payload_json', JSON.stringify(payload));
        }
        return fetch(env.FLUXER_WEBHOOK_URL, { method: 'POST', body: form });
    };
    let res = await send(Boolean(file));
    if (!res.ok && file && res.status >= 400 && res.status < 500 && res.status !== 429) {
        // The channel refused the upload (too large for it, attachments off): the report still goes, without it.
        payload.content = `${content}\n(logs not attached: the channel refused the file, HTTP ${res.status})`.slice(0, 3990);
        res = await send(false);
    }
    return res.ok;
}

// ---- the admin page ----
// GET /admin serves the page (src/admin.js holds it); the page calls POST /admin/api with the password as a Bearer
// token on every request (no cookie, so no other site can make a logged-in request). The password is the
// ADMIN_PASSWORD secret (10 characters or more; with none the page is off). Wrong passwords are limited (adminAction).

const PAGE_HEADERS = {
    'cache-control': 'no-store',
    'x-content-type-options': 'nosniff',
    'referrer-policy': 'no-referrer',
    'x-frame-options': 'DENY',
    'content-security-policy':
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; " +
        "base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
};

async function admin(request, env, url) {
    const page = (body, type) => new Response(body, { headers: { ...PAGE_HEADERS, 'content-type': `${type}; charset=utf-8` } });
    if (request.method === 'GET' && url.pathname === '/admin') return page(ADMIN_HTML, 'text/html');
    if (request.method === 'GET' && url.pathname === '/admin/app.js') return page(ADMIN_JS, 'text/javascript');
    if (request.method === 'GET' && url.pathname === '/admin/app.css') return page(ADMIN_CSS, 'text/css');
    if (url.pathname !== '/admin/api') return fail(404, 'not_found');
    if (request.method !== 'POST') return fail(405, 'method');
    // Only the page itself (same origin) may call: a browser always sends Origin with a POST.
    if (request.headers.get('origin') !== url.origin) return fail(403, 'forbidden');
    const password = String(env.ADMIN_PASSWORD || '');
    if (password.length < 10) return fail(503, 'admin_not_configured');

    let action;
    try {
        action = await request.json();
    } catch {
        return fail(400, 'bad_json');
    }
    if (!action || typeof action !== 'object') return fail(400, 'bad_json');
    const given = (request.headers.get('authorization') || '').replace(/^Bearer\s+/i, '');
    const authed = given.length > 0 && (await sha256Hex(given)) === (await sha256Hex(password));
    const ip = request.headers.get('cf-connecting-ip') || 'unknown';
    const ipHash = (await sha256Hex(`${env.IP_SALT || ''}:admin:${ip}`)).slice(0, 24);
    const ask = { op: 'admin', ipHash, authed, action: { op: action.op, name: action.name, newName: action.newName, fluxerId: action.fluxerId } };
    if (authed && (action.op === 'add' || action.op === 'newKey')) {
        // (An admin may set a key of their own choosing when adding: to move keys given out before.)
        ask.key = action.op === 'add' && TESTER_KEY.test(String(action.key || '')) ? String(action.key) : newTesterKey();
        ask.keyHash = await sha256Hex(ask.key);
    }
    try {
        const r = await askLimiter(env, ask);
        return new Response(JSON.stringify(r.body), { status: r.status, headers: { ...PAGE_HEADERS, 'content-type': 'application/json' } });
    } catch {
        return fail(503, 'unavailable');
    }
}

export default {
    async fetch(request, env) {
        const url = new URL(request.url);
        if (url.pathname === '/admin' || url.pathname.startsWith('/admin/')) return admin(request, env, url);
        if (url.pathname === '/v1/login' || url.pathname === '/v1/logout') return login(request, env, url, askLimiter);
        if (url.pathname !== '/v1/report') {
            return url.pathname === '/' ? new Response('jaxe report relay\n') : fail(404, 'not_found');
        }
        if (request.method !== 'POST') return fail(405, 'method');
        if (!fromLauncher(request)) return fail(403, 'forbidden');
        if (!env.FLUXER_WEBHOOK_URL) return fail(503, 'not_configured');
        if (!(request.headers.get('content-type') || '').toLowerCase().startsWith('multipart/form-data')) return fail(415, 'content_type');

        const lim = limits(env);
        const length = Number(request.headers.get('content-length'));
        if (!Number.isFinite(length) || length <= 0) return fail(411, 'length_required');
        if (length > lim.maxZipBytes + 65_536) return fail(413, 'too_large');

        const ip = request.headers.get('cf-connecting-ip') || 'unknown';
        const day = Math.floor(Date.now() / DAY_MS);
        const ipHash = (await sha256Hex(`${env.IP_SALT || ''}:${day}:${ip}`)).slice(0, 24);
        const key = (request.headers.get('x-jaxe-tester') || '').trim().slice(0, 128);
        let admitted;
        try {
            if (key) {
                const ask = { op: 'key', keyHash: await sha256Hex(key), ipHash, limits: lim };
                admitted = await askLimiter(env, ask);
                if (admitted.check) admitted = await askLimiter(env, { ...ask, role: await readRole(loginConfig(env), admitted.check) });
            } else {
                admitted = await askLimiter(env, { op: 'address', ipHash, limits: lim });
            }
        } catch {
            return fail(503, 'unavailable');
        }
        if (!admitted.ok) return fail(429, 'rate_limited');
        // (An unknown key was counted against the address, so guessing keys costs the same as sending reports.)
        if (key && !admitted.known) return fail(403, 'bad_tester_key');
        const tester = admitted.name || '';

        let form;
        try {
            form = await request.formData();
        } catch {
            return fail(400, 'bad_form');
        }
        const meta = parseMeta(form.get('meta'));
        if (!meta) return fail(400, 'bad_meta');

        let logs = null;
        const part = form.get('logs');
        if (part && typeof part !== 'string') {
            logs = new Uint8Array(await part.arrayBuffer());
            const reason = checkZip(logs, lim.maxZipBytes);
            if (reason) return fail(reason === 'too_large' ? 413 : 400, `logs_${reason}`);
        }
        if (meta.kind === 'crash') {
            if (!meta.summary && !logs) return fail(400, 'empty_report');
            if (!meta.signature) {
                const key = JSON.stringify([meta.version, meta.engine, meta.gpu, meta.summary]);
                meta.signature = (await sha256Hex(key)).slice(0, 16);
            }
        } else {
            meta.signature = '';
        }

        let admit;
        try {
            admit = await askLimiter(env, { op: 'report', signature: meta.signature, limits: lim, tester: Boolean(tester) });
        } catch {
            return fail(503, 'unavailable');
        }
        const id = crypto.randomUUID().slice(0, 8);
        if (admit.action === 'closed') return fail(429, 'daily_limit');
        if (admit.action === 'quiet') return json(200, { ok: true, id, duplicate: true });

        const withLogs = admit.action === 'full' ? logs : null;
        const content = renderMessage(meta, id, admit, Boolean(withLogs), tester);
        let sent = false;
        try {
            sent = await postToChannel(env, content, withLogs, `jaxe-${meta.kind}-${id}.zip`);
        } catch {
            sent = false;
        }
        if (!sent) return fail(502, 'upstream');
        return json(200, { ok: true, id, duplicate: admit.action === 'count' });
    },
};
