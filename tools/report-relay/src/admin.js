// The admin page for tester keys (GET /admin): plain HTML, one script and one style sheet, served by the Worker
// under a strict Content-Security-Policy. Everything a tester entry holds is put on the page as text, never as HTML.

export const ADMIN_HTML = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>jaxe tester keys</title>
<link rel="icon" href="data:,">
<link rel="stylesheet" href="/admin/app.css">
<script src="/admin/app.js" defer></script>
</head>
<body>
<main>
  <h1>jaxe tester keys</h1>
  <p class="muted">Testers, admins and moderators with a key may send more crash reports and feedback from the
  launcher (Tools &gt; Tester Key), each posted in full with their name. Newer launchers take no key: testers log in
  with Fluxer there.</p>

  <section id="login" hidden>
    <form id="loginForm" autocomplete="on">
      <label for="pw">Admin password</label>
      <div class="row">
        <input id="pw" type="password" autocomplete="current-password" required>
        <button type="submit">Log in</button>
      </div>
    </form>
  </section>

  <section id="main" hidden>
    <div class="bar">
      <span id="count" class="muted"></span>
      <span class="spacer"></span>
      <button id="csv" class="ghost" type="button">Export CSV</button>
      <button id="jsonExport" class="ghost" type="button">Export JSON</button>
      <button id="logout" class="ghost" type="button">Log out</button>
    </div>

    <form id="addForm" class="card">
      <h2>Add a tester</h2>
      <div class="grid">
        <label>Name <input id="addName" required maxlength="39" pattern="[A-Za-z0-9_.\\-]{1,32}(#[0-9]{1,6})?" placeholder="Karakus#3549"></label>
        <label>Fluxer ID <input id="addFluxer" inputmode="numeric" maxlength="25" pattern="\\d{5,25}" placeholder="optional"></label>
      </div>
      <button type="submit">Add and make a key</button>
      <p class="muted small">Names: letters, digits, dot, dash, underscore, no spaces, and a Fluxer tag after # if you like (Karakus#3549);
      you can rename later. The Fluxer ID is the person's
      numeric Fluxer user ID, for your own records (optional).</p>
    </form>

    <div id="list"></div>
  </section>

  <p id="status" role="status"></p>
</main>
</body>
</html>
`;

export const ADMIN_CSS = `
:root { color-scheme: dark; --bg: #16131d; --card: #221d2c; --line: #3a3247; --text: #ece9f2; --muted: #a39cb0;
  --accent: #ffa94d; --danger: #ff6b6b; --ok: #69db7c; }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--text); font: 15px/1.45 system-ui, "Segoe UI", sans-serif; }
main { max-width: 860px; margin: 0 auto; padding: 24px 16px 48px; }
h1 { margin: 0 0 4px; font-size: 24px; }
h2 { margin: 0 0 12px; font-size: 17px; }
.muted { color: var(--muted); }
.small { font-size: 13px; margin: 10px 0 0; }
label { display: block; color: var(--muted); font-size: 13px; }
input { width: 100%; margin-top: 4px; padding: 9px 10px; border-radius: 8px; border: 1px solid var(--line);
  background: #120f18; color: var(--text); font: inherit; }
input:focus { outline: 2px solid var(--accent); outline-offset: 0; }
button { padding: 9px 14px; border-radius: 8px; border: 0; background: var(--accent); color: #1b1324;
  font: inherit; font-weight: 600; cursor: pointer; white-space: nowrap; }
button.ghost { background: transparent; color: var(--text); border: 1px solid var(--line); font-weight: 500; }
button.danger { background: transparent; color: var(--danger); border: 1px solid var(--line); font-weight: 500; }
button:disabled { opacity: .5; cursor: default; }
.row { display: flex; gap: 8px; margin-top: 4px; }
.row input { margin-top: 0; }
.bar { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin: 20px 0 16px; }
.spacer { flex: 1; }
.card { background: var(--card); border: 1px solid var(--line); border-radius: 12px; padding: 16px; margin-bottom: 14px; }
.grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin-bottom: 12px; }
.tester header { display: flex; align-items: baseline; gap: 10px; margin-bottom: 10px; }
.tester header strong { font-size: 17px; }
.key { font-family: ui-monospace, Consolas, monospace; font-size: 14px; word-break: break-all; padding: 8px 10px;
  border-radius: 8px; background: #120f18; border: 1px solid var(--line); margin: 6px 0 10px; }
.actions { display: flex; flex-wrap: wrap; gap: 8px; }
.fluxer { display: flex; gap: 8px; align-items: end; margin-bottom: 10px; }
.fluxer label { flex: 1; }
#status { min-height: 1.5em; margin-top: 16px; }
#status.error { color: var(--danger); }
#status.ok { color: var(--ok); }
@media (max-width: 560px) { .grid { grid-template-columns: 1fr; } .fluxer { flex-direction: column; align-items: stretch; } }
`;

export const ADMIN_JS = `'use strict';
const $ = (id) => document.getElementById(id);
const ERRORS = {
  wrong_password: 'Wrong password.',
  too_many_attempts: 'Too many wrong passwords from this connection: try again in an hour.',
  admin_not_configured: 'The admin page is off: the relay has no ADMIN_PASSWORD (10 characters or more).',
  bad_name: 'Names are 1 to 32 letters, digits, dots, dashes or underscores (no spaces), with a Fluxer tag after # if you like (Karakus#3549).',
  bad_fluxer_id: 'A Fluxer ID is a number of 5 to 25 digits (or leave it empty).',
  name_taken: 'That name has a key already.',
  unknown_name: 'That tester is gone (reload the page).',
};
let password = sessionStorage.getItem('jaxeAdmin') || '';
let testers = [];
const shown = new Set();

function status(text, kind) {
  const el = $('status');
  el.textContent = text || '';
  el.className = kind || '';
}

async function call(op, extra) {
  const res = await fetch('/admin/api', {
    method: 'POST',
    headers: { 'content-type': 'application/json', authorization: 'Bearer ' + password },
    body: JSON.stringify(Object.assign({ op: op }, extra || {})),
  });
  let body = null;
  try { body = await res.json(); } catch (e) { body = null; }
  if (!body || !body.ok) {
    const code = (body && body.error) || 'http ' + res.status;
    if (code === 'wrong_password') { logout(); }
    throw new Error(ERRORS[code] || 'Failed: ' + code);
  }
  testers = body.testers;
  render();
  return body;
}

function el(tag, props, children) {
  const e = document.createElement(tag);
  Object.assign(e, props || {});
  (children || []).forEach((c) => e.append(c));
  return e;
}

function button(text, cls, onClick) {
  const b = el('button', { type: 'button', textContent: text, className: cls || '' });
  b.addEventListener('click', async () => {
    b.disabled = true;
    try { await onClick(); } catch (err) { status(err.message, 'error'); } finally { b.disabled = false; }
  });
  return b;
}

function mask(key) { return key.slice(0, 6) + '\\u2022'.repeat(18) + key.slice(-4); }

function message(t) {
  return 'Your jaxe tester key: ' + t.key + '\\n\\nOpen the jaxe launcher > Tools > Tester Key, paste it and press Save. ' +
    'Keep it to yourself: it is yours alone.';
}

async function copy(text, what) {
  await navigator.clipboard.writeText(text);
  status(what + ' copied.', 'ok');
}

function render() {
  $('count').textContent = testers.length === 1 ? '1 tester' : testers.length + ' testers';
  const list = $('list');
  list.replaceChildren();
  if (!testers.length) list.append(el('p', { className: 'muted', textContent: 'No testers yet.' }));
  testers.forEach((t) => {
    const fluxer = el('input', { value: t.fluxerId, inputMode: 'numeric', maxLength: 25, placeholder: 'not set' });
    const keyBox = el('div', { className: 'key', textContent: shown.has(t.name) ? t.key : mask(t.key) });
    const card = el('section', { className: 'card tester' }, [
      el('header', {}, [
        el('strong', { textContent: t.name }),
        el('span', { className: 'muted small', textContent: 'since ' + new Date(t.created).toLocaleDateString() }),
      ]),
      el('div', { className: 'fluxer' }, [
        el('label', {}, ['Fluxer ID', fluxer]),
        button('Save ID', 'ghost', async () => {
          await call('update', { name: t.name, fluxerId: fluxer.value.trim() });
          status('Fluxer ID of ' + t.name + ' saved.', 'ok');
        }),
      ]),
      el('label', { textContent: 'Key' }),
      keyBox,
      el('div', { className: 'actions' }, [
        button(shown.has(t.name) ? 'Hide' : 'Show', 'ghost', async () => {
          if (shown.has(t.name)) shown.delete(t.name); else shown.add(t.name);
          render();
        }),
        button('Copy key', '', () => copy(t.key, 'Key of ' + t.name)),
        button('Copy message', 'ghost', () => copy(message(t), 'Message for ' + t.name)),
        button('Rename', 'ghost', async () => {
          const to = prompt('New name for ' + t.name + ' (a Fluxer tag after # is fine, e.g. Karakus#3549):', t.name);
          if (to === null || to.trim() === t.name) return;
          await call('rename', { name: t.name, newName: to.trim() });
          if (shown.delete(t.name)) shown.add(to.trim());
          status(t.name + ' is now ' + to.trim() + '. Their key stays the same.', 'ok');
        }),
        button('New key', 'ghost', async () => {
          if (!confirm('Make a new key for ' + t.name + '? The old one stops working at once.')) return;
          await call('newKey', { name: t.name });
          shown.add(t.name);
          status('New key for ' + t.name + ': send it to them.', 'ok');
        }),
        button('Remove', 'danger', async () => {
          if (!confirm('Remove ' + t.name + '? Their key stops working at once.')) return;
          await call('remove', { name: t.name });
          status(t.name + ' removed.', 'ok');
        }),
      ]),
    ]);
    list.append(card);
  });
}

function download(name, text, type) {
  const url = URL.createObjectURL(new Blob([text], { type: type }));
  const a = el('a', { href: url, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function csvField(v) { v = String(v); return /[",\\n]/.test(v) ? '"' + v.replace(/"/g, '""') + '"' : v; }

function logout() {
  password = '';
  sessionStorage.removeItem('jaxeAdmin');
  testers = [];
  $('main').hidden = true;
  $('login').hidden = false;
  $('pw').value = '';
}

async function start() {
  $('main').hidden = false;
  $('login').hidden = true;
  try { await call('list'); status('', ''); } catch (err) { status(err.message, 'error'); }
}

$('loginForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  password = $('pw').value;
  sessionStorage.setItem('jaxeAdmin', password);
  await start();
});
$('logout').addEventListener('click', () => { logout(); status('Logged out.', ''); });
$('addForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  const name = $('addName').value.trim();
  try {
    await call('add', { name: name, fluxerId: $('addFluxer').value.trim() });
    shown.add(name);
    $('addName').value = '';
    $('addFluxer').value = '';
    status('Key made for ' + name + ': copy the message and send it to them.', 'ok');
  } catch (err) { status(err.message, 'error'); }
});
$('csv').addEventListener('click', () => {
  const rows = [['name', 'fluxer_id', 'key', 'created']].concat(
    testers.map((t) => [t.name, t.fluxerId, t.key, new Date(t.created).toISOString()]));
  download('jaxe-testers.csv', rows.map((r) => r.map(csvField).join(',')).join('\\r\\n') + '\\r\\n', 'text/csv');
});
$('jsonExport').addEventListener('click', () => {
  download('jaxe-testers.json', JSON.stringify(testers, null, 2) + '\\n', 'application/json');
});

if (password) start(); else $('login').hidden = false;
`;
