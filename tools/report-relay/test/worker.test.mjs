// node --test   (Node 22.13 or newer; no packages)
// The Worker with its Durable Object and the Fluxer webhook replaced by stand-ins in this process.

import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import worker, { checkZip, handleAsk, newTesterKey, parseMeta, TESTER_KEY as KEY_FORMAT } from '../src/worker.js';

const lim = { maxZipBytes: 2097152, ipPerHour: 3, ipPerDay: 8, globalPerDay: 300, fullPerSignature: 3, testerPerHour: 30, testerPerDay: 200 };
const sha = (s) => createHash('sha256').update(s).digest('hex');
const TESTER_KEY = 'jxt_testkey_for_alice';
const ADMIN_PW = 'correct horse battery';

// A flat zip of named text files (stored, not compressed): what the launcher sends.
function makeZip(files) {
    const enc = new TextEncoder();
    const locals = [];
    const centrals = [];
    let offset = 0;
    for (const [name, text] of files) {
        const n = enc.encode(name);
        const data = enc.encode(text);
        const local = new Uint8Array(30 + n.length + data.length);
        const lv = new DataView(local.buffer);
        lv.setUint32(0, 0x04034b50, true);
        lv.setUint32(18, data.length, true);
        lv.setUint32(22, data.length, true);
        lv.setUint16(26, n.length, true);
        local.set(n, 30);
        local.set(data, 30 + n.length);
        const central = new Uint8Array(46 + n.length);
        const cv = new DataView(central.buffer);
        cv.setUint32(0, 0x02014b50, true);
        cv.setUint32(20, data.length, true);
        cv.setUint32(24, data.length, true);
        cv.setUint16(28, n.length, true);
        cv.setUint32(42, offset, true);
        central.set(n, 46);
        locals.push(local);
        centrals.push(central);
        offset += local.length;
    }
    const dirSize = centrals.reduce((a, c) => a + c.length, 0);
    const end = new Uint8Array(22);
    const ev = new DataView(end.buffer);
    ev.setUint32(0, 0x06054b50, true);
    ev.setUint16(8, files.length, true);
    ev.setUint16(10, files.length, true);
    ev.setUint32(12, dirSize, true);
    ev.setUint32(16, offset, true);
    const out = new Uint8Array(offset + dirSize + 22);
    let at = 0;
    for (const part of [...locals, ...centrals, end]) {
        out.set(part, at);
        at += part.length;
    }
    return out;
}
const zip = makeZip([
    ['run-20261209-101010.log', 'log text\n'.repeat(50)],
    ['run-20261209-101010.log.err', 'jaxe: unhandled exception\n'],
    ['settings.ini', 'k=v\n'],
]);

function makeTesters() {
    const rows = new Map();
    return {
        rows,
        byHash: (h) => [...rows.values()].find((r) => r.hash === h)?.name || '',
        get: (name) => (rows.has(name) ? name : ''),
        taken: (name, except = '') => [...rows.keys()].some((n) => n !== except && n.toLowerCase() === name.toLowerCase()),
        rename: (name, newName) => {
            const row = rows.get(name);
            rows.delete(name);
            rows.set(newName, Object.assign(row, { name: newName }));
        },
        list: () => [...rows.values()].map(({ name, fluxerId, key, created }) => ({ name, fluxerId, key, created })),
        add: (name, fluxerId, key, hash, now) => rows.set(name, { name, fluxerId, key, hash, created: now }),
        update: (name, fluxerId) => (rows.get(name).fluxerId = fluxerId),
        setKey: (name, key, hash) => Object.assign(rows.get(name), { key, hash }),
        remove: (name) => rows.delete(name),
    };
}

function makeEnv(extra = {}) {
    const map = new Map();
    const store = { get: (k) => map.get(k) || 0, bump: (k) => map.set(k, (map.get(k) || 0) + 1) };
    const testers = makeTesters();
    testers.add('alice', '', TESTER_KEY, sha(TESTER_KEY), 1);
    testers.add('bob', '', 'jxt_other_key_123456', sha('jxt_other_key_123456'), 2);
    return {
        FLUXER_WEBHOOK_URL: 'https://fluxer.test/hook',
        IP_SALT: 's',
        ADMIN_PASSWORD: ADMIN_PW,
        ...extra,
        map,
        testers,
        LIMITER: {
            idFromName: (n) => n,
            get: () => ({
                fetch: async (_u, init) => {
                    const r = handleAsk(store, testers, { byHash: () => undefined }, JSON.parse(init.body), Date.now());
                    return Response.json(r.body, { status: r.status });
                },
            }),
        },
    };
}
let posts;
let upstream;
beforeEach(() => {
    posts = [];
    upstream = () => new Response(null, { status: 204 });
    globalThis.fetch = async (url, init) => {
        const p = { url, payload: JSON.parse(init.body.get('payload_json')), file: init.body.get('files[0]') };
        posts.push(p);
        return upstream(p);
    };
});

const crash = (o = {}) => ({
    kind: 'crash',
    version: '2026.12.09.3',
    gpu: 'AMD Radeon RX 9070 XT',
    cpu: 'Ryzen',
    vram_gb: 16,
    ram_gb: 32,
    os: '10.0.26300.0',
    profile: 'Auto',
    lang: 'English',
    signature: 'eeca8e6de6ad8ed7',
    summary: 'jaxe: unhandled exception at app.exe+0x1a (x) @everyone `x` ```',
    message: '',
    ...o,
});

async function send(env, { meta, file, ip = '1.2.3.4', headers = {}, method = 'POST', path = '/v1/report' } = {}) {
    const form = new FormData();
    if (meta !== undefined) form.append('meta', typeof meta === 'string' ? meta : JSON.stringify(meta));
    if (file) form.append('logs', new Blob([file]), 'logs.zip');
    const body = method === 'POST' ? new Response(form) : null;
    const init = {
        method,
        headers: {
            'user-agent': 'jaxe-launcher/2026.12.09.3',
            'cf-connecting-ip': ip,
            ...(body ? { 'content-type': body.headers.get('content-type') } : {}),
            ...headers,
        },
    };
    if (body) {
        const bytes = new Uint8Array(await body.arrayBuffer());
        init.body = bytes;
        init.headers['content-length'] = String(bytes.length);
    }
    const res = await worker.fetch(new Request('https://relay.test' + path, init), env);
    return { status: res.status, body: await res.json().catch(() => null) };
}

test('a crash report with logs is posted once, safely', async () => {
    const r = await send(makeEnv(), { meta: crash(), file: zip });
    assert.equal(r.status, 200);
    assert.equal(r.body.ok, true);
    assert.equal(posts.length, 1);
    const { payload, file } = posts[0];
    assert.match(file.name, /^jaxe-crash-[0-9a-f]{8}\.zip$/);
    assert.equal(file.size, zip.length);
    assert.equal(payload.attachments[0].filename, file.name);
    assert.deepEqual(payload.allowed_mentions.parse, []);
    assert.doesNotMatch(payload.content, /@everyone/);
    assert.equal(payload.content.match(/```/g).length, 2);
    assert.match(payload.content, /Launcher: 2026\.12\.09\.3 \(run version unknown\)/);
});

test('a later launcher reports the run release, mode, UTC start and engine separately', async () => {
    const meta = crash({
        version: '2026.12.22.1', launcher_version: '2026.12.22.2', engine_sha256: 'AB'.repeat(32),
        run_mode: 'tune', started_utc: '2026-12-22T11:08:32Z', profile: 'RX 9000',
    });
    const env = makeEnv();
    for (let i = 0; i < 5; i++) {
        assert.equal((await send(env, { meta, ip: `7.7.7.${i}` })).status, 200);
    }
    const { content } = posts[0].payload;
    assert.match(content, /Run: +2026\.12\.22\.1 +\(profile RX 9000\)/);
    assert.match(content, /Launcher: 2026\.12\.22\.2/);
    assert.match(content, /Engine: +abababababab/);
    assert.match(content, /tune.*2026-12-22T11:08:32Z/);
    assert.match(posts[3].payload.content, /run 2026\.12\.22\.1/);
    assert.doesNotMatch(posts[3].payload.content, /22\.2/);
});

test('fallback groups distinguish builds and ignore malformed optional fields', async () => {
    const env = makeEnv();
    const meta = crash({ signature: '', launcher_version: '1.2', engine_sha256: 'ab'.repeat(32),
        run_mode: 'fake mode', started_utc: 'bogus time', summary: 'Exit 3' });
    for (const digest of [meta.engine_sha256, 'cd'.repeat(32), 'invalid digest']) {
        assert.equal((await send(env, { meta: { ...meta, engine_sha256: digest } })).status, 200);
    }
    const signatures = posts.map(p => p.payload.content.match(/[a-f0-9]{16}/)[0]);
    assert.equal(new Set(signatures).size, 3);
    assert.doesNotMatch(posts[2].payload.content, /fake mode|bogus time|invalid digest/);
});

test('repeats of one crash: 3 in full, then counted', async () => {
    const env = makeEnv();
    const seen = [];
    for (let i = 1; i <= 6; i++) {
        const r = await send(env, { meta: crash(), file: zip, ip: `9.9.9.${i}` });
        seen.push(`${r.status}/${r.body.duplicate}/${posts.length}`);
    }
    assert.equal(seen.join(' '), '200/false/1 200/false/2 200/false/3 200/true/3 200/true/4 200/true/4');
    assert.match(posts[3].payload.content, /reported \*\*5x\*\*/);
    assert.equal(posts[3].file, null);
});

test('an address is limited to 3 an hour', async () => {
    const env = makeEnv();
    const st = [];
    for (let i = 0; i < 4; i++) st.push((await send(env, { meta: crash({ signature: `000000000000000${i}` }) })).status);
    assert.deepEqual(st, [200, 200, 200, 429]);
});

test('a tester key lifts the address limit, posts every repeat and names the tester', async () => {
    const env = makeEnv();
    const headers = { 'x-jaxe-tester': TESTER_KEY };
    for (let i = 0; i < 8; i++) {
        const r = await send(env, { meta: crash(), file: zip, headers });
        assert.equal(r.status, 200, `report ${i + 1}`);
        assert.equal(r.body.duplicate, false);
    }
    assert.equal(posts.length, 8);
    assert.ok(posts.every((p) => p.file));
    assert.match(posts[0].payload.content, /^\*\*Crash report from tester alice\*\*/);
    // The same address without the key is still limited as before.
    for (let i = 0; i < 3; i++) await send(env, { meta: crash({ signature: `111111111111111${i}` }) });
    assert.equal((await send(env, { meta: crash() })).status, 429);
});

test('a tester has limits of their own', async () => {
    const env = makeEnv({ TESTER_PER_HOUR: '2' });
    const headers = { 'x-jaxe-tester': TESTER_KEY };
    const st = [];
    for (let i = 0; i < 3; i++) st.push((await send(env, { meta: crash(), headers })).status);
    assert.deepEqual(st, [200, 200, 429]);
});

test('testers are outside the daily cap', async () => {
    const env = makeEnv({ GLOBAL_PER_DAY: '1' });
    assert.equal((await send(env, { meta: crash({ signature: 'aaaaaaaaaaaaaaa1' }), ip: '7.7.7.1' })).status, 200);
    assert.equal((await send(env, { meta: crash({ signature: 'aaaaaaaaaaaaaaa2' }), ip: '7.7.7.2' })).body.error, 'daily_limit');
    assert.equal((await send(env, { meta: crash({ signature: 'aaaaaaaaaaaaaaa3' }), headers: { 'x-jaxe-tester': TESTER_KEY } })).status, 200);
});

test('a wrong tester key is refused and still counts against the address', async () => {
    const env = makeEnv();
    const headers = { 'x-jaxe-tester': 'jxt_guess' };
    const st = [];
    for (let i = 0; i < 4; i++) st.push((await send(env, { meta: crash(), headers })).body.error);
    assert.deepEqual(st, ['bad_tester_key', 'bad_tester_key', 'bad_tester_key', 'rate_limited']);
    assert.equal(posts.length, 0);
});

test('bad uploads are refused and nothing is posted', async () => {
    const env = makeEnv();
    const evil = makeZip([['payload.exe', 'MZ']]);
    assert.equal((await send(env, { meta: crash(), file: evil })).body.error, 'logs_bad_entries');
    const nested = makeZip([['sub/run.log', 'x']]);
    assert.equal((await send(env, { meta: crash(), file: nested })).body.error, 'logs_bad_entries');
    assert.equal((await send(env, { meta: crash(), file: new Uint8Array(500), ip: '5.5.5.5' })).body.error, 'logs_not_a_zip');
    assert.equal(checkZip(zip, 100), 'too_large');
    assert.equal(checkZip(zip, lim.maxZipBytes), null);
    const huge = makeZip([['run.log', 'x'.repeat(3 * 1024 * 1024)]]);
    const big = await send(env, { meta: crash(), file: huge, ip: '6.6.6.6' });
    assert.equal(big.status, 413);
    assert.equal(posts.length, 0);
});

test('meta is checked and cleaned', async () => {
    assert.equal(parseMeta('{bad'), null);
    assert.equal(parseMeta(JSON.stringify({ kind: 'other', version: '1' })), null);
    assert.equal(parseMeta(JSON.stringify({ kind: 'feedback', version: '1', message: 'hi' })), null);
    const env = makeEnv();
    const r = await send(env, {
        meta: { kind: 'feedback', version: '1.0', message: 'Great build!\n\n\n@here [x](http://evil) ```\nline2', gpu: 'x'.repeat(500) },
    });
    assert.equal(r.status, 200);
    const c = posts[0].payload.content;
    assert.doesNotMatch(c, /@here/);
    assert.equal(c.match(/```/g).length, 4);
    assert.ok(c.length < 900);
});

test('only the launcher may call', async () => {
    const env = makeEnv();
    assert.equal((await send(env, { meta: crash(), headers: { origin: 'https://x' } })).status, 403);
    assert.equal((await send(env, { meta: crash(), headers: { 'user-agent': 'curl/8' } })).status, 403);
    assert.equal((await send(env, { method: 'GET' })).status, 405);
    assert.equal((await send(env, { meta: crash(), path: '/x' })).status, 404);
    assert.equal((await send(makeEnv({ FLUXER_WEBHOOK_URL: '' }), { meta: crash() })).status, 503);
});

test('the channel refusing the file still gets the text; a channel that is down is tried once', async () => {
    const env = makeEnv();
    upstream = (p) => new Response(null, { status: p.file ? 413 : 204 });
    const r = await send(env, { meta: crash(), file: zip });
    assert.equal(r.status, 200);
    assert.equal(posts.length, 2);
    assert.equal(posts[1].file, null);
    assert.match(posts[1].payload.content, /logs not attached/);
    upstream = () => new Response(null, { status: 500 });
    posts.length = 0;
    const down = await send(env, { meta: crash({ signature: 'bbbbbbbbbbbbbbbb' }), file: zip, ip: '8.8.8.8' });
    assert.equal(down.body.error, 'upstream');
    assert.equal(posts.length, 1);
});

test('no address is stored as it is', async () => {
    const env = makeEnv();
    await send(env, { meta: crash(), ip: '7.7.7.7' });
    assert.ok(![...env.map.keys()].some((k) => k.includes('7.7.7.7')));
});

// ---- the admin page ----

async function api(env, body, { password = ADMIN_PW, origin = 'https://relay.test', ip = '3.3.3.3' } = {}) {
    const headers = { 'content-type': 'application/json', 'cf-connecting-ip': ip };
    if (origin) headers.origin = origin;
    if (password !== null) headers.authorization = `Bearer ${password}`;
    const res = await worker.fetch(new Request('https://relay.test/admin/api', { method: 'POST', headers, body: JSON.stringify(body) }), env);
    return { status: res.status, body: await res.json().catch(() => null), headers: res.headers };
}

test('the admin page is served with a strict policy', async () => {
    for (const path of ['/admin', '/admin/app.js', '/admin/app.css']) {
        const res = await worker.fetch(new Request('https://relay.test' + path), makeEnv());
        assert.equal(res.status, 200, path);
        assert.match(res.headers.get('content-security-policy'), /default-src 'none'; script-src 'self'/);
        assert.equal(res.headers.get('x-frame-options'), 'DENY');
    }
    const html = await (await worker.fetch(new Request('https://relay.test/admin'), makeEnv())).text();
    assert.doesNotMatch(html, /<script>|\son[a-z]+=/i);
});

test('admin: list, add, update, new key, remove', async () => {
    const env = makeEnv();
    let r = await api(env, { op: 'list' });
    assert.equal(r.status, 200);
    assert.deepEqual(r.body.testers.map((t) => t.name), ['alice', 'bob']);
    assert.equal(r.headers.get('cache-control'), 'no-store');

    r = await api(env, { op: 'add', name: 'corneluu', fluxerId: '1234567890123' });
    assert.equal(r.status, 200);
    const added = r.body.testers.find((t) => t.name === 'corneluu');
    assert.match(added.key, KEY_FORMAT);
    assert.equal(added.fluxerId, '1234567890123');
    // The new key works for reports at once.
    assert.equal((await send(env, { meta: crash(), headers: { 'x-jaxe-tester': added.key } })).status, 200);
    assert.match(posts.at(-1).payload.content, /from tester corneluu/);

    r = await api(env, { op: 'update', name: 'corneluu', fluxerId: '99999' });
    assert.equal(r.body.testers.find((t) => t.name === 'corneluu').fluxerId, '99999');

    r = await api(env, { op: 'newKey', name: 'corneluu' });
    const renewed = r.body.testers.find((t) => t.name === 'corneluu').key;
    assert.notEqual(renewed, added.key);
    assert.equal((await send(env, { meta: crash(), headers: { 'x-jaxe-tester': added.key }, ip: '4.4.4.4' })).body.error, 'bad_tester_key');
    assert.equal((await send(env, { meta: crash(), headers: { 'x-jaxe-tester': renewed } })).status, 200);

    r = await api(env, { op: 'remove', name: 'corneluu' });
    assert.ok(!r.body.testers.some((t) => t.name === 'corneluu'));
    assert.equal((await send(env, { meta: crash(), headers: { 'x-jaxe-tester': renewed }, ip: '4.4.4.5' })).body.error, 'bad_tester_key');
});

test('admin: an existing key can be moved in when adding', async () => {
    const env = makeEnv();
    const key = 'jxt_6v83sYysWS5kWj0KxMOEXlJL7xcF-3QN';
    const r = await api(env, { op: 'add', name: 'saka', key });
    assert.equal(r.body.testers.find((t) => t.name === 'saka').key, key);
    assert.equal((await api(env, { op: 'add', name: 'other', key })).body.error, 'key_taken');
    // A malformed key is not taken over: a fresh one is made.
    const r2 = await api(env, { op: 'add', name: 'x1', key: 'not a key' });
    assert.match(r2.body.testers.find((t) => t.name === 'x1').key, KEY_FORMAT);
});

test('admin: input is checked', async () => {
    const env = makeEnv();
    assert.equal((await api(env, { op: 'add', name: 'two words' })).body.error, 'bad_name');
    assert.equal((await api(env, { op: 'add', name: '<b>x</b>' })).body.error, 'bad_name');
    assert.equal((await api(env, { op: 'add', name: 'x', fluxerId: '12ab' })).body.error, 'bad_fluxer_id');
    assert.equal((await api(env, { op: 'add', name: 'alice' })).body.error, 'name_taken');
    assert.equal((await api(env, { op: 'remove', name: 'nobody' })).body.error, 'unknown_name');
    assert.equal((await api(env, { op: 'drop' })).body.error, 'bad_op');
});

test('admin: wrong passwords are refused and limited; other sites cannot call', async () => {
    const env = makeEnv();
    const codes = [];
    for (let i = 0; i < 11; i++) codes.push((await api(env, { op: 'list' }, { password: 'guess' + i })).status);
    assert.deepEqual(codes, [401, 401, 401, 401, 401, 401, 401, 401, 401, 401, 429]);
    // Locked out for the hour even with the right password; another address is not.
    assert.equal((await api(env, { op: 'list' })).status, 429);
    assert.equal((await api(env, { op: 'list' }, { ip: '3.3.3.4' })).status, 200);
    assert.equal((await api(env, { op: 'list' }, { password: null, ip: '3.3.3.6' })).status, 401);
    assert.equal((await api(env, { op: 'list' }, { origin: 'https://evil.test', ip: '3.3.3.5' })).status, 403);
    assert.equal((await api(env, { op: 'list' }, { origin: null, ip: '3.3.3.5' })).status, 403);
    assert.equal((await api(makeEnv({ ADMIN_PASSWORD: 'short' }), { op: 'list' })).body.error, 'admin_not_configured');
    assert.equal((await api(makeEnv({ ADMIN_PASSWORD: undefined }), { op: 'list' })).body.error, 'admin_not_configured');
});

test('new keys are random and well-formed', () => {
    const keys = new Set(Array.from({ length: 200 }, newTesterKey));
    assert.equal(keys.size, 200);
    for (const k of keys) assert.match(k, KEY_FORMAT);
});

test('admin: wrong passwords from many addresses lock every login for the hour', async () => {
    const env = makeEnv();
    for (let i = 0; i < 50; i++) await api(env, { op: 'list' }, { password: 'guess', ip: `10.0.${Math.floor(i / 9)}.${i}` });
    assert.equal((await api(env, { op: 'list' }, { ip: '10.9.9.9' })).body.error, 'too_many_attempts');
});

test('admin: a tester can be renamed, to a Fluxer tag too, and keeps their key', async () => {
    const env = makeEnv();
    let r = await api(env, { op: 'rename', name: 'alice', newName: 'Alice#3549' });
    assert.equal(r.status, 200);
    assert.ok(r.body.testers.some((t) => t.name === 'Alice#3549' && t.key === TESTER_KEY));
    assert.ok(!r.body.testers.some((t) => t.name === 'alice'));
    // The same key now posts under the new name.
    assert.equal((await send(env, { meta: crash(), headers: { 'x-jaxe-tester': TESTER_KEY } })).status, 200);
    assert.match(posts.at(-1).payload.content, /from tester Alice#3549/);
    // Changing the case of one's own name is fine; another tester's name in any case is taken.
    assert.equal((await api(env, { op: 'rename', name: 'Alice#3549', newName: 'alice#3549' })).status, 200);
    assert.equal((await api(env, { op: 'rename', name: 'alice#3549', newName: 'BOB' })).body.error, 'name_taken');
    assert.equal((await api(env, { op: 'add', name: 'Bob' })).body.error, 'name_taken');
    assert.equal((await api(env, { op: 'rename', name: 'alice#3549', newName: 'two words' })).body.error, 'bad_name');
    assert.equal((await api(env, { op: 'rename', name: 'alice#3549', newName: 'x#abc' })).body.error, 'bad_name');
    assert.equal((await api(env, { op: 'rename', name: 'nobody', newName: 'x' })).body.error, 'unknown_name');
    assert.equal((await api(env, { op: 'add', name: 'Karakus#3549' })).status, 200);
});
