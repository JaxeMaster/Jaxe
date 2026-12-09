// jaxe report relay: a Cloudflare Worker between the launcher and a Fluxer channel.
//
// The launcher is open source, so it can hold no secret: it posts crash reports and feedback here, and only this
// Worker knows the channel's webhook URL (the FLUXER_WEBHOOK_URL secret). Everything a client sends is untrusted:
// it is rate limited per address, checked against a fixed schema, cut to size and rendered inside code blocks
// before anything reaches the channel. Nothing is stored but short-lived counters (addresses only as salted hashes).
//
// POST /v1/report   multipart/form-data
//   meta   JSON: { kind: "crash" | "feedback", version, gpu, cpu, vram_gb, ram_gb, os, profile, lang,
//                  signature (16 hex, crash), summary (crash headline), message (the user's words) }
//   logs   optional .zip of text logs (flat; .log .err .txt .ini entries only)
//   header X-Jaxe-Tester (optional): a tester key (testers.mjs hands them out). A known key gets the tester
//          limits instead of the address's, every report in full and its tester's name on the message; an
//          unknown one is refused (bad_tester_key), so a tester notices a mistyped key.
// Answers JSON: { ok: true, id, duplicate } or { ok: false, error }.

const DAY_MS = 86_400_000;
const HOUR_MS = 3_600_000;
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

// The TESTER_KEYS secret, "name:sha256-of-key" pairs separated by commas: key hash -> tester name. Only the hashes
// are kept there, so the secret's value gives nobody a usable key.
export function parseTesters(raw) {
    const map = new Map();
    for (const entry of String(raw || '').split(',')) {
        const m = /^\s*([\w.-]{1,32}):([0-9a-f]{64})\s*$/.exec(entry);
        if (m) map.set(m[2], m[1]);
    }
    return map;
}

function json(status, body) {
    return new Response(JSON.stringify(body), {
        status,
        headers: { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' },
    });
}
const fail = (status, error) => json(status, { ok: false, error });

async function sha256Hex(text) {
    const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
    return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, '0')).join('');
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

// The counters' home: one Durable Object (SQLite-backed, so it runs on the free plan), which handles one request
// at a time, so a check and its count cannot race.
export class Limiter {
    constructor(state) {
        this.sql = state.storage.sql;
        this.sql.exec('CREATE TABLE IF NOT EXISTS hits (k TEXT PRIMARY KEY, n INTEGER NOT NULL, exp INTEGER NOT NULL)');
        this.swept = 0;
        this.store = {
            get: (k) => {
                const rows = this.sql.exec('SELECT n FROM hits WHERE k = ?', k).toArray();
                return rows.length ? Number(rows[0].n) : 0;
            },
            bump: (k, exp) => {
                this.sql.exec('INSERT INTO hits (k, n, exp) VALUES (?, 1, ?) ON CONFLICT(k) DO UPDATE SET n = n + 1', k, exp);
            },
        };
    }

    async fetch(request) {
        const ask = await request.json();
        const now = Date.now();
        if (now - this.swept > HOUR_MS) {
            this.sql.exec('DELETE FROM hits WHERE exp < ?', now);
            this.swept = now;
        }
        if (ask.op === 'address') return Response.json({ ok: admitAddress(this.store, ask.ipHash, now, ask.limits) });
        if (ask.op === 'tester') return Response.json({ ok: admitTester(this.store, ask.name, now, ask.limits) });
        if (ask.op === 'report') return Response.json(admitReport(this.store, ask.signature, now, ask.limits, Boolean(ask.tester)));
        return new Response('bad op', { status: 400 });
    }
}

async function askLimiter(env, body) {
    const stub = env.LIMITER.get(env.LIMITER.idFromName('global'));
    const res = await stub.fetch('https://limiter/', { method: 'POST', body: JSON.stringify(body) });
    if (!res.ok) throw new Error(`limiter ${res.status}`);
    return res.json();
}

// ---- the channel ----

export function renderMessage(meta, id, admit, hasLogs, tester = '') {
    if (admit.action === 'count') {
        return `**Crash \`${meta.signature}\`** reported **${admit.seen}x** today. Latest: jaxe ${meta.version}, ${meta.gpu || 'unknown card'}.`;
    }
    const title = (meta.kind === 'crash' ? 'Crash report' : 'Feedback') + (tester ? ` from tester ${cleanLine(tester, 32)}` : '');
    const sig = meta.signature ? ` \`${meta.signature}\`${admit.seen > 1 ? ` (#${admit.seen} today)` : ''}` : '';
    const facts = [
        `jaxe:    ${meta.version}${meta.profile ? `  (profile ${meta.profile})` : ''}`,
        `GPU:     ${meta.gpu || '?'}${meta.vramGb ? `, ${meta.vramGb} GB` : ''}`,
        `CPU:     ${meta.cpu || '?'}${meta.ramGb ? `, ${meta.ramGb} GB RAM` : ''}`,
        `Windows: ${meta.os || '?'}${meta.lang ? `  (${meta.lang})` : ''}`,
    ];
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

export default {
    async fetch(request, env) {
        const url = new URL(request.url);
        if (url.pathname !== '/v1/report') {
            return url.pathname === '/' ? new Response('jaxe report relay\n') : fail(404, 'not_found');
        }
        if (request.method !== 'POST') return fail(405, 'method');
        // The launcher is no browser: a request a web page made (it carries Origin) is not one of ours.
        if (request.headers.has('origin')) return fail(403, 'forbidden');
        if (!/^jaxe-launcher\/[\w.+-]{1,32}$/.test(request.headers.get('user-agent') || '')) return fail(403, 'forbidden');
        if (!env.FLUXER_WEBHOOK_URL) return fail(503, 'not_configured');
        if (!(request.headers.get('content-type') || '').toLowerCase().startsWith('multipart/form-data')) return fail(415, 'content_type');

        const lim = limits(env);
        const length = Number(request.headers.get('content-length'));
        if (!Number.isFinite(length) || length <= 0) return fail(411, 'length_required');
        if (length > lim.maxZipBytes + 65_536) return fail(413, 'too_large');

        const ip = request.headers.get('cf-connecting-ip') || 'unknown';
        const day = Math.floor(Date.now() / DAY_MS);
        const ipHash = (await sha256Hex(`${env.IP_SALT || ''}:${day}:${ip}`)).slice(0, 24);
        const key = (request.headers.get('x-jaxe-tester') || '').trim();
        const tester = key && key.length <= 128 ? parseTesters(env.TESTER_KEYS).get(await sha256Hex(key)) || '' : '';
        let admitted;
        try {
            admitted = tester
                ? await askLimiter(env, { op: 'tester', name: tester, limits: lim })
                : await askLimiter(env, { op: 'address', ipHash, limits: lim });
        } catch {
            return fail(503, 'unavailable');
        }
        if (!admitted.ok) return fail(429, 'rate_limited');
        // (Counted against the address first, so guessing keys costs the same as sending reports.)
        if (key && !tester) return fail(403, 'bad_tester_key');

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
            if (!meta.signature) meta.signature = (await sha256Hex(meta.summary || 'no summary')).slice(0, 16);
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
