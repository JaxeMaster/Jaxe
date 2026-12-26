// Logging in with Fluxer: the Worker with its real Durable Object class (on node:sqlite) and a stand-in Fluxer that
// checks what Fluxer checks (client, single-use code, PKCE, redirect address, bot token).

import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import worker, { Limiter } from '../src/worker.js';

const API = 'https://fluxer.test/api/v1';
const HOOK = 'https://fluxer.test/hook';
const CLIENT = '1500000000000000001';
const GUILD = '1500000000000000002';
const ROLE = '1500000000000000003';
const USER = '1500000000000000004';
const REDIRECT = 'http://127.0.0.1:28461/callback';
const VERIFIER = 'v'.repeat(43);
const SAVED_KEY = 'jxt_savedbeforetheupdate01';
const HOUR = 3_600_000;

let fluxer;
let posts;
let now;
Date.now = () => now;

beforeEach(() => {
    now = 1_800_000_000_000;
    posts = [];
    fluxer = { codes: new Map(), roles: { [USER]: [ROLE, '1500000000000000009'] }, revoked: [], looks: 0, member: null, token: null };
    giveCode('code-1');
    globalThis.fetch = async (url, init = {}) => {
        if (url === HOOK) {
            posts.push(JSON.parse(init.body.get('payload_json')).content);
            return new Response(null, { status: 204 });
        }
        assert.ok(url.startsWith(API), url);
        const path = url.slice(API.length);
        const form = init.body;
        if (form && (form.get('client_id') !== CLIENT || form.get('client_secret') !== 'secret')) return Response.json({ error: 'invalid_client' }, { status: 400 });
        if (path === '/oauth2/token') {
            if (fluxer.token) return fluxer.token();
            const row = fluxer.codes.get(form.get('code'));
            fluxer.codes.delete(form.get('code'));
            const challenge = createHash('sha256').update(form.get('code_verifier')).digest('base64url');
            if (!row || row.challenge !== challenge || row.redirect !== form.get('redirect_uri')) return Response.json({ error: 'invalid_grant' }, { status: 400 });
            return Response.json({ access_token: `access-${row.user}`, refresh_token: 'refresh', token_type: 'Bearer' });
        }
        if (path === '/oauth2/userinfo') {
            return Response.json({ id: init.headers.authorization.replace('Bearer access-', ''), username: 'Karakus', discriminator: '3549' });
        }
        if (path === '/oauth2/token/revoke') {
            fluxer.revoked.push(form.get('token'));
            return new Response(null, { status: 200 });
        }
        const user = path.match(new RegExp(`^/guilds/${GUILD}/members/(\\d+)$`))?.[1];
        assert.ok(user, path);
        assert.equal(init.headers.authorization, 'Bot bot-token');
        fluxer.looks++;
        if (fluxer.member) return fluxer.member();
        if (!fluxer.roles[user]) return Response.json({ code: 'UNKNOWN_MEMBER' }, { status: 404 });
        return Response.json({ user: { id: user }, roles: fluxer.roles[user] });
    };
});

function giveCode(code, user = USER) {
    fluxer.codes.set(code, { user, redirect: REDIRECT, challenge: createHash('sha256').update(VERIFIER).digest('base64url') });
}

function makeEnv(extra = {}, before = () => {}) {
    const db = new DatabaseSync(':memory:');
    const exec = (q, ...args) => {
        const rows = db.prepare(q).all(...args);
        return { toArray: () => rows };
    };
    before({ exec });
    const limiter = new Limiter({ storage: { sql: { exec } } });
    return {
        FLUXER_WEBHOOK_URL: HOOK,
        IP_SALT: 's',
        FLUXER_API: API,
        FLUXER_CLIENT_ID: CLIENT,
        FLUXER_CLIENT_SECRET: 'secret',
        FLUXER_BOT_TOKEN: 'bot-token',
        FLUXER_GUILD_ID: GUILD,
        FLUXER_TESTER_ROLE_IDS: `1500000000000000008, ${ROLE}`,
        ...extra,
        db,
        LIMITER: { idFromName: (n) => n, get: () => ({ fetch: (u, init) => limiter.fetch(new Request(u, init)) }) },
    };
}

async function call(env, path, body, { ip = '1.2.3.4', headers = {} } = {}) {
    const text = body && JSON.stringify(body);
    const res = await worker.fetch(
        new Request('https://relay.test' + path, {
            method: body ? 'POST' : 'GET',
            headers: { 'user-agent': 'jaxe-launcher/2026.12.24.1', 'cf-connecting-ip': ip, ...(body && { 'content-length': String(text.length) }), ...headers },
            ...(body && { body: text }),
        }),
        env,
    );
    return { status: res.status, ...(await res.json()) };
}
const logIn = (env, code = 'code-1', o = {}) => call(env, '/v1/login', { code, verifier: VERIFIER, redirect_uri: REDIRECT, ...o.body }, o);

async function report(env, key, ip = '1.2.3.4') {
    const form = new FormData();
    form.append('meta', JSON.stringify({ kind: 'feedback', version: '1.0', message: 'a long enough message' }));
    const res = new Response(form);
    const body = new Uint8Array(await res.arrayBuffer());
    const headers = { 'user-agent': 'jaxe-launcher/1.0', 'cf-connecting-ip': ip, 'content-type': res.headers.get('content-type'), 'content-length': String(body.length) };
    if (key) headers['x-jaxe-tester'] = key;
    const r = await worker.fetch(new Request('https://relay.test/v1/report', { method: 'POST', headers, body }), env);
    return (await r.json()).error || 'ok';
}

test('the launcher learns where to send the browser, and no secret', async () => {
    const r = await call(makeEnv(), '/v1/login');
    assert.deepEqual(r, { status: 200, ok: true, authorize: `${API}/oauth2/authorize`, client_id: CLIENT });
});

test('the login is off while a setting is missing or malformed', async () => {
    for (const k of ['FLUXER_CLIENT_ID', 'FLUXER_CLIENT_SECRET', 'FLUXER_BOT_TOKEN', 'FLUXER_GUILD_ID', 'FLUXER_TESTER_ROLE_IDS']) {
        const env = makeEnv({ [k]: '' });
        assert.equal((await call(env, '/v1/login')).error, 'login_off', k);
        assert.equal((await logIn(env)).error, 'login_off', k);
        assert.equal(await report(env), 'ok');
    }
    assert.equal((await call(makeEnv({ FLUXER_TESTER_ROLE_IDS: 'Tester' }), '/v1/login')).error, 'login_off');
});

test('keys from the admin page work with the login off and on, also on a relay from before the login', async () => {
    for (const off of [{ FLUXER_CLIENT_ID: '', FLUXER_CLIENT_SECRET: '', FLUXER_BOT_TOKEN: '', FLUXER_TESTER_ROLE_IDS: '' }, {}]) {
        const env = makeEnv({ ADMIN_PASSWORD: 'correct horse', ...off }, ({ exec }) => {
            // The live relay's table with a key given out before the update.
            exec('CREATE TABLE testers (name TEXT PRIMARY KEY, fluxer_id TEXT NOT NULL, key TEXT NOT NULL, key_hash TEXT NOT NULL UNIQUE, created INTEGER NOT NULL)');
            exec('INSERT INTO testers VALUES (?, ?, ?, ?, ?)', 'Saved', '', SAVED_KEY, createHash('sha256').update(SAVED_KEY).digest('hex'), 1);
        });
        const headers = { origin: 'https://relay.test', authorization: 'Bearer correct horse' };
        const added = await call(env, '/admin/api', { op: 'add', name: 'Fresh' }, { headers });
        const fresh = added.testers.find((t) => t.name === 'Fresh').key;
        for (const [key, name] of [[SAVED_KEY, 'Saved'], [fresh, 'Fresh']]) {
            // More than an address may send, each marked with the tester's name.
            for (let i = 0; i < 5; i++) assert.equal(await report(env, key), 'ok');
            assert.match(posts.at(-1), new RegExp(`^\\*\\*Feedback from tester ${name}\\*\\*`));
        }
        assert.equal(await report(env, `${fresh}x`), 'bad_tester_key');
        assert.equal(fluxer.looks, 0);
    }
});

test('a tester gets a key that lifts the limits and names them; Fluxer tokens are revoked', async () => {
    const env = makeEnv();
    const r = await logIn(env);
    assert.equal(r.status, 200);
    assert.equal(r.name, 'Karakus#3549');
    // The form the launcher and its log redaction know.
    assert.match(r.key, /^jxt_[A-Za-z0-9_-]{16,100}$/);
    assert.deepEqual(fluxer.revoked, [`access-${USER}`]);
    assert.ok(!JSON.stringify(env.db.prepare('SELECT * FROM logins').all()).includes(r.key));
    for (let i = 0; i < 5; i++) assert.equal(await report(env, r.key), 'ok');
    assert.match(posts[4], /^\*\*Feedback from tester Karakus#3549\*\*/);
    // The same address without the key keeps the ordinary limit.
    const plain = [];
    for (let i = 0; i < 4; i++) plain.push(await report(env));
    assert.deepEqual(plain, ['ok', 'ok', 'ok', 'rate_limited']);
});

test('no role, not a member: no key', async () => {
    const env = makeEnv();
    fluxer.roles[USER] = ['1500000000000000009'];
    assert.equal((await logIn(env)).error, 'not_tester');
    delete fluxer.roles[USER];
    giveCode('code-2');
    assert.equal((await logIn(env, 'code-2')).error, 'not_tester');
    assert.equal(env.db.prepare('SELECT count(*) AS n FROM logins').get().n, 0);
});

test('a code works once, with its verifier and address only', async () => {
    const env = makeEnv();
    assert.equal((await logIn(env, 'made-up')).error, 'bad_login');
    assert.equal((await logIn(env, 'code-1', { body: { verifier: 'w'.repeat(43) } })).error, 'bad_login');
    giveCode('code-2');
    assert.equal((await logIn(env, 'code-2', { body: { redirect_uri: 'https://evil.test/callback' } })).error, 'bad_login');
    assert.equal((await logIn(env, 'code-2')).ok, true);
    assert.equal((await logIn(env, 'code-2')).error, 'bad_login');
});

test('trouble at Fluxer or with the bot is not taken for a missing role', async () => {
    const env = makeEnv();
    const answers = [
        () => Response.json({ code: 'UNAUTHORIZED' }, { status: 401 }),
        () => Response.json({ code: 'MISSING_ACCESS' }, { status: 403 }),
        () => Response.json({ code: 'UNKNOWN_GUILD' }, { status: 404 }),
        () => new Response('<html>', { status: 200 }),
        () => { throw new TypeError('network'); },
    ];
    for (const [i, answer] of answers.entries()) {
        giveCode(`c${i}`);
        fluxer.member = answer;
        assert.equal((await logIn(env, `c${i}`)).error, 'fluxer_failed');
    }
    fluxer.token = () => Response.json({ error: 'invalid_client' }, { status: 400 });
    assert.equal((await logIn(env)).error, 'fluxer_failed');
});

test('the role is looked up again after an hour; who lost it loses every key', async () => {
    const env = makeEnv();
    const a = (await logIn(env)).key;
    giveCode('code-2');
    const b = (await logIn(env, 'code-2')).key;
    fluxer.looks = 0;
    assert.equal(await report(env, a), 'ok');
    assert.equal(fluxer.looks, 0);
    now += HOUR;
    assert.equal(await report(env, a), 'ok');
    assert.equal(await report(env, b), 'ok');
    assert.equal(fluxer.looks, 1);
    fluxer.roles[USER] = [];
    assert.equal(await report(env, a), 'ok');
    now += HOUR;
    assert.equal(await report(env, a), 'bad_tester_key');
    assert.equal(await report(env, b), 'bad_tester_key');
    assert.equal(fluxer.looks, 2);
});

test('while Fluxer is down testers stay testers for a week, then send as everyone does', async () => {
    const env = makeEnv();
    const { key } = await logIn(env);
    fluxer.looks = 0;
    fluxer.member = () => new Response('', { status: 503 });
    now += HOUR;
    for (let i = 0; i < 5; i++) assert.equal(await report(env, key), 'ok');
    assert.equal(fluxer.looks, 1); // not at every report
    now += 7 * 24 * HOUR;
    posts = [];
    const st = [];
    for (let i = 0; i < 4; i++) st.push(await report(env, key));
    assert.deepEqual(st, ['ok', 'ok', 'ok', 'rate_limited']);
    assert.match(posts[0], /^\*\*Feedback\*\*/);
    fluxer.member = null;
    now += HOUR;
    assert.equal(await report(env, key), 'ok');
    assert.match(posts.at(-1), /from tester/);
});

test('the PCs of one tester share the limits; the oldest login goes after ten', async () => {
    const env = makeEnv({ TESTER_PER_HOUR: '2' });
    const keys = [];
    for (let i = 0; i < 11; i++) {
        giveCode(`c${i}`);
        now += 1;
        keys.push((await logIn(env, `c${i}`)).key);
    }
    assert.equal(await report(env, keys[0], '9.9.9.9'), 'bad_tester_key');
    assert.deepEqual([await report(env, keys[1]), await report(env, keys[2]), await report(env, keys[3])], ['ok', 'ok', 'rate_limited']);
});

test('logging out ends that key only', async () => {
    const env = makeEnv();
    const a = (await logIn(env)).key;
    giveCode('code-2');
    const b = (await logIn(env, 'code-2')).key;
    assert.equal((await call(env, '/v1/logout', { key: a })).ok, true);
    assert.equal(await report(env, a), 'bad_tester_key');
    assert.equal(await report(env, b), 'ok');
});

test('logins are limited per address, and closed to web pages and large bodies', async () => {
    const env = makeEnv();
    assert.equal((await call(env, '/v1/login', null, { headers: { origin: 'https://evil.test' } })).error, 'forbidden');
    assert.equal((await logIn(env, 'code-1', { headers: { 'user-agent': 'Mozilla/5.0' } })).error, 'forbidden');
    assert.equal((await logIn(env, 'x'.repeat(4000))).error, 'too_large');
    for (let i = 0; i < 20; i++) assert.equal((await logIn(env, 'nope')).error, 'bad_login');
    assert.equal((await logIn(env)).error, 'too_many_logins');
    assert.equal((await logIn(env, 'code-1', { ip: '5.6.7.8' })).ok, true);
});
