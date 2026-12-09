// node --test test/   (Node 20 or newer; no packages)
// The Worker with its Durable Object and the Fluxer webhook replaced by stand-ins in this process.

import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import worker, { admitAddress, admitReport, admitTester, checkZip, parseMeta, parseTesters } from '../src/worker.js';

const lim = { maxZipBytes: 2097152, ipPerHour: 3, ipPerDay: 8, globalPerDay: 300, fullPerSignature: 3, testerPerHour: 30, testerPerDay: 200 };
const sha = (s) => createHash('sha256').update(s).digest('hex');
const TESTER_KEY = 'jxt_testkey_for_alice';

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

function makeEnv(extra = {}) {
    const map = new Map();
    const store = { get: (k) => map.get(k) || 0, bump: (k) => map.set(k, (map.get(k) || 0) + 1) };
    return {
        FLUXER_WEBHOOK_URL: 'https://fluxer.test/hook',
        IP_SALT: 's',
        TESTER_KEYS: `alice:${sha(TESTER_KEY)},bob:${sha('jxt_other')}`,
        ...extra,
        map,
        LIMITER: {
            idFromName: (n) => n,
            get: () => ({
                fetch: async (_u, init) => {
                    const ask = JSON.parse(init.body);
                    const now = Date.now();
                    const r =
                        ask.op === 'address'
                            ? { ok: admitAddress(store, ask.ipHash, now, ask.limits) }
                            : ask.op === 'tester'
                              ? { ok: admitTester(store, ask.name, now, ask.limits) }
                              : admitReport(store, ask.signature, now, ask.limits, Boolean(ask.tester));
                    return Response.json(r);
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
    summary: 'jaxe: unhandled exception at GTA6.exe+0x1a (x) @everyone `x` ```',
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

test('parseTesters takes only well-formed pairs', () => {
    const m = parseTesters(`alice:${sha('a')}, bad entry,eve:1234,bob:${sha('b')}`);
    assert.deepEqual([...m.values()], ['alice', 'bob']);
    assert.equal(parseTesters(undefined).size, 0);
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
