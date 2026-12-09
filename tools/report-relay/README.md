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

## Tester keys

Testers, admins and moderators can get a personal key that lifts the per-address limits for their PC: 30 reports
an hour and 200 a day per key (`TESTER_PER_HOUR` / `TESTER_PER_DAY`), every report posted in full (also repeats of
a known crash), outside the channel's daily cap, and marked "from tester <name>" in the channel.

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
5 million rows read and 100,000 rows written. One report costs 1 Worker request, 2 Durable Object requests and
about 6 rows written, so the free plan holds over 15,000 reports a day; the relay caps the channel at 300.
Charges are only possible after upgrading to Workers Paid (5 USD a month) or adding a paid product, which needs a
payment method on the account.

`npm test` runs the Worker's tests (Node 20 or newer, no packages).

## If the webhook leaks or the channel is flooded

Delete the webhook in Fluxer, make a new one and run `npx wrangler secret put FLUXER_WEBHOOK_URL` again: no launcher
update is needed. Lower the `[vars]` limits and deploy again to throttle harder.

## What a client can still do

Anyone can read the launcher and send made-up reports that pass the schema. The limits keep that to a few messages
per address and 300 a day in total; treat what arrives as unverified, and do not run anything from an attached zip.
