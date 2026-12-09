// Tester keys for the report relay: testers (and admins, moderators) the developers trust get a key that lets
// their PC send more reports (TESTER_PER_HOUR / TESTER_PER_DAY in wrangler.toml), every one in full.
//
//   node testers.mjs add <name>      makes a key for <name> and prints it once: give it to that tester, who
//                                    enters it in the launcher (Tools > Tester Key)
//   node testers.mjs remove <name>   the key of <name> stops working
//   node testers.mjs list            the names that have a key
//   (add/remove need testers.local.json; --fresh after the name starts a new list without it)
//
// The Worker only ever sees "name:sha256(key)" pairs (its TESTER_KEYS secret); this script keeps the same pairs
// in testers.local.json (git-ignored) to rebuild that secret, and never stores a key itself. A lost key cannot be
// shown again: remove the name and add it again.
// Needs CLOUDFLARE_API_TOKEN (the same token as `wrangler deploy`): from the environment, or from a .env file in
// this folder or the repository's root.

import { createHash, randomBytes } from 'node:crypto';
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const store = join(here, 'testers.local.json');

// The token from a .env file (this folder's, else the repository's), when the environment has none.
if (!process.env.CLOUDFLARE_API_TOKEN) {
    for (const file of [join(here, '.env'), join(here, '..', '..', '.env')]) {
        if (!existsSync(file)) continue;
        const m = /^\s*CLOUDFLARE_API_TOKEN\s*=\s*['"]?([^'"\r\n]+)['"]?\s*$/m.exec(readFileSync(file, 'utf8'));
        if (m) {
            process.env.CLOUDFLARE_API_TOKEN = m[1];
            break;
        }
    }
}
const load = () => (existsSync(store) ? JSON.parse(readFileSync(store, 'utf8')) : {});
const save = (testers) => writeFileSync(store, `${JSON.stringify(testers, null, 2)}\n`);

function upload(testers) {
    const value = Object.entries(testers)
        .map(([name, hash]) => `${name}:${hash}`)
        .join(',');
    // (An empty list is uploaded as one placeholder entry no key can match: wrangler takes no empty secret.)
    const r = spawnSync('npx', ['--yes', 'wrangler@latest', 'secret', 'put', 'TESTER_KEYS'], {
        cwd: here,
        input: value || 'none:' + '0'.repeat(64),
        stdio: ['pipe', 'inherit', 'inherit'],
        shell: process.platform === 'win32',
    });
    if (r.status !== 0) {
        console.error('Uploading TESTER_KEYS failed; testers.local.json is updated, run the same command again.');
        process.exit(1);
    }
}

const [command, name, flag] = process.argv.slice(2);
// Without the list, an upload would hold only the new name and every other key would stop working.
if ((command === 'add' || command === 'remove') && !existsSync(store) && flag !== '--fresh') {
    console.error(
        'testers.local.json is not here: keys are managed on the PC that has it (copy it into this folder).\n' +
            'To start a new list instead, add --fresh: every key given out before stops working.',
    );
    process.exit(1);
}
const testers = load();
if (command === 'list') {
    const names = Object.keys(testers);
    console.log(names.length ? names.join('\n') : '(no testers)');
} else if (command === 'add' || command === 'remove') {
    if (!/^[\w.-]{1,32}$/.test(name || '')) {
        console.error('A name is 1 to 32 letters, digits, dots, dashes or underscores.');
        process.exit(1);
    }
    let key = '';
    if (command === 'add') {
        if (testers[name]) {
            console.error(`${name} has a key already: remove it first to make a new one.`);
            process.exit(1);
        }
        key = 'jxt_' + randomBytes(24).toString('base64url');
        testers[name] = createHash('sha256').update(key).digest('hex');
    } else {
        if (!testers[name]) {
            console.error(`${name} has no key.`);
            process.exit(1);
        }
        delete testers[name];
    }
    save(testers);
    upload(testers);
    if (key) console.log(`\nTester key for ${name} (shown only now):\n\n  ${key}\n`);
    else console.log(`${name} removed.`);
} else {
    console.log('node testers.mjs add <name> | remove <name> | list');
    process.exit(command ? 1 : 0);
}
