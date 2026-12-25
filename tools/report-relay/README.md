# jaxe report relay

A Cloudflare Worker between the launcher and a Fluxer channel. The launcher (open source, so it can keep no secret)
posts crash reports and feedback to this Worker; only the Worker knows the channel's webhook URL.

It runs on Cloudflare's free plan: Workers (100,000 requests a day) and one SQLite-backed Durable Object for the
counters. No KV, R2 or paid feature is used.

## What it does with a report

- Takes only `POST /v1/report` from a `jaxe-launcher/<version>` client; requests made by a web page are refused.
- Rate limits per address (3 an hour, 8 a day) and caps the channel at 300 messages a day. Addresses are kept only
  as a salted hash, for a day.
- Checks the fields against a fixed schema, cuts each to size and shows them inside code blocks, with mentions
  disarmed.
- Takes a logs zip only when it is under 2 MB and holds nothing but flat `.log`, `.err`, `.txt` and `.ini` files.
  The zip is not unpacked or stored: it is passed on to the channel as an attachment.
- Counts repeats of one crash (by the launcher's signature): the first 3 a day are posted in full, later ones only
  as a one-line count at 5, 10, 25, 50, 100, ...

The numbers are the `[vars]` of `wrangler.toml`.

## Reading a crash report

**Run** shows the package release recorded at launch and the resolved profile. **Session** gives the mode
and UTC start time when available. **Engine** shows the first 12 hex digits of the executable's SHA-256.
Use the full hash in the paired settings file to check the binary, especially for alternate engines.
**Launcher** identifies a different uploader version. Older launchers send only their own version, so
the relay marks their run version unknown. Feedback still describes the current launcher.

Updated launchers send the run release (or `unknown`) in `version`. The optional `launcher_version`,
`engine_sha256`, `run_mode` and `started_utc` fields can be rolled out independently of the Worker.
The launcher groups matching failures by build and GPU removals by card as well. If a signature
is missing, the Worker groups the summary by the supplied version, engine hash and GPU.

## Deploy

Needs Node.js and a Cloudflare account (free).

1. In Fluxer: channel settings > Webhooks > create one, copy its URL. Use a channel only maintainers can read: the
   logs players send are redacted (user name, PC name, network addresses) but still theirs.
2. In this folder:

   ```
   npx wrangler login
   npx wrangler deploy
   npx wrangler secret put FLUXER_WEBHOOK_URL    (paste the webhook URL)
   npx wrangler secret put IP_SALT               (any long random text)
   npx wrangler secret put ADMIN_PASSWORD        (for the tester-key page, /admin)
   ```

   `deploy` prints the Worker's address, like `https://jaxe-report-relay.<account>.workers.dev`.
3. In `release/jaxe.ps1` set `$ReportUrl = 'https://jaxe-report-relay.<account>.workers.dev/v1/report'`. While it is
   empty the launcher shows no report setting or button and sends nothing.

To try it before a release, start the launcher with the environment variable `JAXE_REPORT_URL` set to that address
and use Tools > Send Feedback.

## Tester login

A launcher can let whoever has a tester role in the Fluxer community log in with that account, instead of asking for a
key. `release/jaxe.ps1` has no login: it takes a tester key (next section). Keys and logins work side by side.

The PCs of a member who logged in may send 30 reports an hour and 200 a day, all of them together (`TESTER_PER_HOUR` /
`TESTER_PER_DAY`). Every report is posted in full (also repeats of a known crash), outside the channel's daily cap, and
marked "from tester <Fluxer tag>". Until the steps here are done the login answers `login_off` and nothing else changes.

Fluxer's OAuth2 has no scope that shows a member's roles, so it takes two things: the login (scope `identify`) says who
it is, and the application's bot, a member of the community, reads that member's roles.

Set up once, by somebody with Manage Community there:

1. Fluxer: User Settings > Applications > create one. Add these redirect addresses exactly (a launcher uses the first
   free port):

   ```
   http://127.0.0.1:28461/callback
   http://127.0.0.1:38461/callback
   http://127.0.0.1:47861/callback
   ```

   Copy the application ID, the client secret and the bot token (secret and token are shown once).
2. Add the bot to the community. It needs no permissions, and it does not have to be running anywhere:
   `https://fluxer.com/oauth2/authorize?client_id=<application ID>&scope=bot&permissions=0`
3. In `wrangler.toml` fill in `FLUXER_CLIENT_ID` and `FLUXER_TESTER_ROLE_IDS` (the Tester role's ID; more than one,
   e.g. moderators, separated by commas). `FLUXER_GUILD_ID` is the community's ID.
4. In this folder:

   ```
   npx wrangler secret put FLUXER_CLIENT_SECRET
   npx wrangler secret put FLUXER_BOT_TOKEN
   npx wrangler deploy
   ```

The secrets belong in Cloudflare, not in GitHub: only the running Worker uses them and nothing is deployed from GitHub.

The role is looked up again at the first report an hour or more after the last look. Who lost it, or left, is
logged out on all PCs, so taking the role away is all it takes. While Fluxer or the bot cannot answer, the last answer holds
for 7 days; then those reports count as anybody's. `npx wrangler tail` shows why a look failed (401: bot token,
403: the bot is not in the community). The Worker keeps the member's Fluxer ID, tag and a hash of the login's key until 90 days
after the last look. It revokes the member's own Fluxer token right after reading who they are.

### The login's calls, for a launcher

These calls and the reports need the `User-Agent` `jaxe-launcher/<version>` and no `Origin`, so they come from the program
(in Tauri: Rust), not from a web view.

1. `GET /v1/login` answers `{ ok, authorize, client_id }`, or `{ ok: false, error: "login_off" }`.
2. Listen on 127.0.0.1 at the first free port of 28461, 38461, 47861. Make a random `state` and a PKCE `verifier` (43 to
   128 characters of `A-Z a-z 0-9 - _`).
3. Open in the user's own browser: `<authorize>?response_type=code&client_id=<client_id>&scope=identify&redirect_uri=
   http://127.0.0.1:<port>/callback&state=<state>&code_challenge=<base64url SHA-256 of verifier>&code_challenge_method=S256`
   (one line, values URL-encoded).
4. The browser comes back to `/callback` with `code` or `error`. Ignore requests without the right `state`: browsers
   also ask for an icon or connect without asking anything.
5. `POST /v1/login` with JSON `{ code, verifier, redirect_uri }` answers `{ ok, key, name }`, or an error: `not_tester`,
   `bad_login`, `too_many_logins`, `fluxer_failed`, `login_off`. Allow 40 seconds.
6. Keep `key` with the settings, out of logs and exports, and never show it. Send it with every report as
   `X-Jaxe-Tester`. `name` is the Fluxer tag to show. When a report answers `bad_tester_key`, the login has ended.
7. To log out, forget the key and `POST /v1/logout` with JSON `{ key }`.

## Tester keys

Testers, admins and moderators can get a personal key, whether the login is set up or not. It lifts the per-address
limits for their PC: 30 reports an hour and 200 a day per key, every report posted in full (also repeats of a known
crash), outside the channel's daily cap, and marked "from tester <name>" in the channel.

Keys are managed on the relay's admin page, `https://<the Worker's address>/admin`, from any browser (phone too).
It asks for the `ADMIN_PASSWORD` secret (10 characters or more; set it with `npx wrangler secret put
ADMIN_PASSWORD`; without it the page is off). There you can:

- add a tester (name, and their Fluxer user ID for your records): a key is made at once;
- copy a key, or a ready message for the tester with the key and where to enter it;
- rename someone, e.g. to their Fluxer tag (Karakus#3549): their key stays the same;
- make a new key for someone (the old one stops working at once) or remove them;
- export the list (name, Fluxer ID, key, date) as CSV or JSON.

The tester enters the key in the launcher under Tools > Tester Key. A key is per person, not per PC, so a tester can
use it on several PCs; a wrong key is refused, so a typo shows up at the first report.

The keys live in the Worker's Durable Object (Cloudflare stores it encrypted) and only the page shows them. The
page sends the password with each request (never a cookie), takes calls only from itself, and runs under a strict
Content-Security-Policy. Wrong passwords: after 10 in an hour from one address that address waits for the hour,
after 50 from everywhere every login does. To change the password, run `wrangler secret put ADMIN_PASSWORD` again.

## Cost

Everything here fits Cloudflare's free plan, and on the free plan going over a limit makes requests fail; nothing
is billed. Free limits per day: 100,000 Worker requests (10 ms CPU each), 100,000 Durable Object requests,
5 million rows read and 100,000 rows written. One report costs 1 Worker request, 2 Durable Object requests (3 when a
tester's role is looked up) and about 6 rows written, so the free plan holds over 15,000 reports a day; the relay caps
the channel at 300.
Charges are only possible after upgrading to Workers Paid (5 USD a month) or adding a paid product, which needs a
payment method on the account.

`npm test` runs the Worker's tests (Node 22.13 or newer, no packages).

## If the webhook leaks or the channel is flooded

Delete the webhook in Fluxer, make a new one and run `npx wrangler secret put FLUXER_WEBHOOK_URL` again: no launcher
update is needed. Lower the `[vars]` limits and deploy again to throttle harder.

## What a client can still do

Anyone can read the launcher and send made-up reports that pass the schema. The limits keep that to a few messages
per address and 300 a day in total; treat what arrives as unverified, and do not run anything from an attached zip.
