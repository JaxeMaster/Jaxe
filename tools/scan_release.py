"""Check a Jaxe release package and prepare VirusTotal notes. Only --scan can upload."""
import argparse
from datetime import datetime, timezone
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import time
from urllib.parse import quote, urlsplit

REPO = "JaxeMaster/Jaxe"
SITE = "https://www.virustotal.com"
API = SITE + "/api/v3"
SUMS = "SHA256SUMS.txt"
HEADING = "## Virus scan"
DIRECT_LIMIT = 32_000_000


def package_name(tag):
    match = re.fullmatch(r"(linux-|nvidia-)?(v[0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[0-9]+)", tag)
    if not match:
        raise ValueError("Check the Jaxe release tag")
    if match[1] == "linux-":
        return f"jaxe-{tag}.tar.xz"
    if match[1] == "nvidia-":
        return f"jaxe-nvidia-4gb-{match[2]}.zip"
    return f"jaxe-{tag}.zip"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check_asset(release, name, data):
    assets = [a for a in release["assets"] if a["name"].lower() == name.lower()]
    if (len(assets) != 1 or assets[0]["name"] != name or assets[0]["state"] != "uploaded"
            or assets[0]["size"] != len(data) or assets[0]["digest"] != "sha256:" + sha(data)):
        raise ValueError(f"Missing, ambiguous or different GitHub asset: {name}")


def check_sum(manifest, name, digest):
    matches = re.findall(r"^([0-9a-f]{64})[ \t]+\*?" + re.escape(name) + r"\r?$",
                         manifest.decode("utf-8-sig"), re.M | re.I)
    if len(matches) != 1 or matches[0].lower() != digest:
        raise ValueError(f"Missing, duplicate or wrong {SUMS} entry for {name}")


def github(tag):
    return json.loads(subprocess.check_output(
        ["gh", "release", "view", tag, "-R", "github.com/" + REPO, "--json",
         "tagName,body,isDraft,assets"], timeout=45))


def local_key():
    # Keep secrets out of the checkout and child process environments. Never source a shell file.
    path = Path.home() / ".config" / "jaxe" / "virustotal.env"
    try:
        lines = path.read_text(encoding="utf-8-sig").splitlines()
    except FileNotFoundError:
        return None
    except (OSError, UnicodeError):
        raise ValueError("Cannot read the local VirusTotal key file") from None
    entries = [line.strip() for line in lines if line.strip() and not line.lstrip().startswith("#")]
    if not entries:
        return None
    if len(entries) != 1 or not entries[0].startswith("VT_API_KEY="):
        raise ValueError("Invalid VirusTotal key file. Use one VT_API_KEY= entry")
    return entries[0].partition("=")[2].strip()


class VirusTotal:
    def __init__(self):
        self.key = os.environ.get("VT_API_KEY") or os.environ.get("VIRUSTOTAL_API_KEY") or local_key()
        if not self.key:
            raise ValueError("No VT_API_KEY. Set it in ~/.config/jaxe/virustotal.env or use the reviewed website procedure.")
        if not re.fullmatch(r"[!-~]+", self.key):
            raise ValueError("Invalid VirusTotal key format")
        self.next_request = 0

    def request(self, url, *, upload=None, allow_missing=False):
        target = urlsplit(url)
        # The large-file service is only for the one-time upload returned by the API.
        large_upload = (upload is not None and target.netloc == "bigfiles.virustotal.com"
                        and target.path.startswith("/_ah/upload/"))
        if target.scheme != "https" or target.fragment or not (target.netloc == "www.virustotal.com" or large_upload):
            raise ValueError("Unexpected VirusTotal endpoint. Use the website.")
        # No redirects or retries of a POST. Keep the key and one-use URL out of errors.
        headers = {"x-apikey": self.key, "Accept": "application/json"}
        body = None
        if upload:
            name, data = upload
            boundary = secrets.token_hex(24)
            start = (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; '
                     f'filename="{name}"\r\nContent-Type: application/octet-stream\r\n\r\n').encode()
            end = f"\r\n--{boundary}--\r\n".encode()
            body = (start, data, end)
            headers.update({"Content-Type": f"multipart/form-data; boundary={boundary}",
                            "Content-Length": str(len(start) + len(data) + len(end))})
        time.sleep(max(0, self.next_request - time.monotonic()))
        self.next_request = time.monotonic() + 16
        connection = http.client.HTTPSConnection(target.netloc, timeout=180)
        try:
            path = target.path + ("?" + target.query if target.query else "")
            connection.request("POST" if upload else "GET", path, body=body, headers=headers)
            response = connection.getresponse()
            raw = response.read()
            if response.status == 404 and allow_missing and json.loads(raw)["error"]["code"] == "NotFoundError":
                return None
            if response.status != 200:
                raise ValueError(f"VirusTotal HTTP {response.status}. Check by hash before retrying.")
            payload = json.loads(raw)
            if not isinstance(payload, dict) or "data" not in payload:
                raise ValueError("Unexpected VirusTotal response")
            return payload
        except http.client.InvalidURL:
            raise ValueError("Invalid VirusTotal endpoint") from None
        finally:
            connection.close()

    def report(self, name, data, digest, submit):
        file_url = f"{API}/files/{digest}"
        report = self.request(file_url, allow_missing=True)
        if report is None:
            if not submit:
                raise ValueError("No report available yet. No upload attempted.")
            if len(data) > 650_000_000:
                raise ValueError("Package exceeds the VirusTotal upload limit")
            endpoint = (self.request(API + "/files/upload_url")["data"]
                        if len(data) > DIRECT_LIMIT else API + "/files")
            submitted = self.request(endpoint, upload=(name, data))["data"]
            if submitted["type"] != "analysis" or not submitted["id"]:
                raise ValueError("Missing analysis ID. Check by hash before retrying.")
            analysis_url = API + "/analyses/" + quote(submitted["id"], safe="")
            for _ in range(40):
                analysis = self.request(analysis_url)
                if analysis["data"]["id"] != submitted["id"] or analysis["data"]["type"] != "analysis":
                    raise ValueError("Wrong VirusTotal analysis")
                status = analysis["data"]["attributes"]["status"]
                if status == "completed":
                    file_info = analysis.get("meta", {}).get("file_info")
                    if file_info is not None and file_info["sha256"] != digest:
                        raise ValueError("VirusTotal analysed different bytes")
                    break
                if status not in {"queued", "in-progress"}:
                    raise ValueError("Unknown VirusTotal analysis state")
            else:
                raise ValueError("Analysis pending. Resume with --lookup, do not resubmit.")
            report = self.request(file_url)
        item = report["data"]
        info = item["attributes"]
        if (item["type"] != "file" or item["id"] != digest or info["sha256"] != digest
                or info["size"] != len(data)):
            raise ValueError("VirusTotal file identity mismatch")
        stats = info["last_analysis_stats"]
        categories = ("malicious", "suspicious", "undetected", "harmless")
        if (any(type(stats.get(k)) is not int or stats[k] < 0 for k in categories)
                or not sum(stats[k] for k in categories)):
            raise ValueError("Missing engine results")
        # Do not let a zero headline hide a vendor flag.
        flagged = {vendor: [verdict["category"], verdict.get("result")]
                   for vendor, verdict in info.get("last_analysis_results", {}).items()
                   if verdict["category"] in {"malicious", "suspicious"}}
        if flagged:
            print(f"{SITE}/gui/file/{digest}/detection")
            print("Flagged by " + ", ".join(sorted(flagged)))
        stamp = info["last_analysis_date"]
        if type(stamp) is not int or not 0 < stamp <= time.time() + 300:
            raise ValueError("Invalid analysis date")
        counts = "   |   ".join(f"{stats[k]} {k}" for k in categories)
        return counts, "Analysed", stamp, stats["malicious"], stats["suspicious"], flagged


def observed(values, link):
    url, flagged, total, suspicious = values
    if (url != link or not all(re.fullmatch(r"[0-9]{1,4}", n) for n in values[1:])
            or not 0 < int(total) or max(int(flagged), int(suspicious)) > int(total)):
        raise ValueError("Check the completed public report URL and displayed vendor counts")
    counts = f"{int(flagged)} of {int(total)} vendors flagged this file · {int(suspicious)} suspicious"
    return counts, "Checked", time.time(), int(flagged), int(suspicious), None


def review_note(review, digest, malicious, suspicious, vendors=None):
    """Retain the public assessment alongside the original verdicts."""
    if not review:
        if malicious or suspicious:
            raise ValueError("Do not publish without a review of this file report")
        return ""
    findings = review.get("findings")
    text = review.get("assessment")
    if (review.get("sha256") != digest or not isinstance(findings, dict) or not findings
            or not isinstance(text, str) or not text.strip() or not text.isprintable()
            or any(c in text for c in "<>@") or len(text) > 500):
        raise ValueError("Check review hash, vendor findings and public assessment")
    totals = {"malicious": 0, "suspicious": 0}
    labels = []
    for vendor, pair in sorted(findings.items()):
        if (not vendor or not isinstance(pair, list) or len(pair) != 2 or pair[0] not in totals
                or (pair[1] is not None and not isinstance(pair[1], str))):
            raise ValueError("Check review vendor and verdict format")
        label = f"{vendor} ({pair[0]}) {pair[1] or 'no label'}"
        if not label.isprintable() or any(c in label for c in "`<>@"):
            raise ValueError("Invalid vendor label in review")
        labels.append(f"`{label}`")
        totals[pair[0]] += 1
    if (totals["malicious"] != malicious or totals["suspicious"] != suspicious
            or (vendors is not None and findings != vendors)):
        raise ValueError("The review does not match the current report")
    return "**Detection review** " + ", ".join(labels) + ". " + text.strip()


def verify_results(block, output, digest):
    if len(block) not in (4, 5):
        raise ValueError("Invalid report section")
    api = re.fullmatch(r"Analysed [0-9-]+ [0-9:]+ UTC · (\d+) malicious · (\d+) suspicious · "
                       r"(\d+) undetected · (\d+) harmless\.", block[1])
    web = re.fullmatch(r"Checked [0-9-]+ [0-9:]+ UTC · (\d+) of ([1-9]\d*) vendors flagged this file · "
                       r"(\d+) suspicious\.", block[1])
    if api and sum(map(int, api.groups())):
        malicious, suspicious = int(api[1]), int(api[2])
    elif web and max(int(web[1]), int(web[3])) <= int(web[2]):
        malicious, suspicious = int(web[1]), int(web[3])
    else:
        raise ValueError("Require a completed report with explicit counts")
    file = output / "review.json"
    review = json.loads(file.read_text(encoding="utf-8")) if file.exists() else None
    note = review_note(review, digest, malicious, suspicious)
    if block[4:] != ([note] if note else []):
        raise ValueError("The report does not match the recorded review")


def format_notes(body, name, digest, link, counts, date, snapshot, note):
    block = (f"{HEADING}\n\n[Open the VirusTotal report](<{link}>) for `{name}`.{snapshot}\n\n"
             f"{date} · {counts.replace('   |   ', ' · ')}.\n\n"
             f"SHA-256 `{digest}`\n\n"
             "Results can change. A scan cannot guarantee safety or cover every file inside the archive.")
    if note:
        block += "\n\n" + note
    match = re.search(r"^## Update[ \t]*\r?$", body, re.M)
    offset = match.start() if match else len(body)
    return "\n\n".join(s.strip() for s in (body[:offset], block, body[offset:]) if s.strip()) + "\n"


def snapshot_link(tag, filename):
    return f" [Scan summary (PNG)](<https://github.com/{REPO}/releases/download/{tag}/{filename}>)"


def add_image_checksum(manifest, png, image):
    updated = manifest.rstrip(b"\r\n") + f"\n{sha(image)} *{png}\n".encode()
    check_sum(updated, png, sha(image))
    return updated


def verify(release, output, name, digest, link, png, original):
    notes = (output / "notes.md").read_text(encoding="utf-8").strip()
    if (release["body"].replace("\r\n", "\n").strip() != notes
            or notes.count(HEADING) != 1 or notes.count("virustotal.com/") != 1
            or f"[Open the VirusTotal report](<{link}>) for `{name}`." not in notes
            or f"SHA-256 `{digest}`" not in notes):
        raise ValueError("Check published notes, scan link and hash against the selected package")
    block = notes.split(HEADING, 1)[1].split("\n## ", 1)[0].strip().split("\n\n")
    verify_results(block, output, digest)
    manifest = (output / SUMS).read_bytes()
    check_asset(release, SUMS, manifest)
    check_sum(manifest, name, digest)
    if (output / png).exists():
        image = (output / png).read_bytes()
        check_asset(release, png, image)
        original = add_image_checksum(original, png, image)
        if notes.count(snapshot_link(release["tagName"], png)) != 1:
            raise ValueError("Wrong or missing scan summary link")
    elif "Scan summary (PNG)" in notes or any(a["name"] == png for a in release["assets"]):
        raise ValueError("Missing local scan summary")
    if manifest != original:
        raise ValueError("Unexpected change to the original checksum manifest")
    print("Verified package, manifest and scan notes on GitHub", "draft" if release["isDraft"] else "release")


def run(args):
    tag, path = args.tag, args.archive
    name = package_name(tag)
    if path.name != name or path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"Expected the final package {name}")
    # Hash and, if requested, submit the very same bytes.
    data = path.read_bytes()
    digest = sha(data)
    manifest = path.with_name(SUMS).read_bytes()
    check_sum(manifest, name, digest)
    release = github(tag)
    if release["tagName"] != tag:
        raise ValueError("Wrong GitHub tag")
    check_asset(release, name, data)
    link = f"{SITE}/gui/file/{digest}/detection"
    png = f"jaxe-scan-{tag}.png"
    print(f"{name}  {len(data)} bytes  SHA-256 {digest}", flush=True)
    if args.verify:
        return verify(release, args.verify, name, digest, link, png, manifest)
    if not (args.web or args.scan or args.lookup):
        print("Package matches GitHub and local manifest. No VirusTotal request or result.")
        return
    if args.scan and release["isDraft"] is not True:
        raise ValueError("Uploads are only for a verified draft approved for publication")
    output = args.out
    if output.exists():
        raise ValueError("Use a new output directory. Review prior results first.")
    if not release["body"].strip() or re.search(r"## Virus scan|virustotal\.com/", release["body"], re.I):
        raise ValueError("Check missing notes or an existing scan before proceeding")
    if args.web:
        result = observed(args.web, link)
    else:
        result = VirusTotal().report(name, data, digest, args.scan)
    counts, label, stamp, malicious, suspicious, vendors = result
    date = label + datetime.fromtimestamp(stamp, timezone.utc).strftime(" %Y-%m-%d %H:%M UTC")
    print(f"{link}\n{date}  {counts}", flush=True)
    if vendors and not (malicious or suspicious):
        raise ValueError("Do not publish. Vendor findings disagree with report totals")
    review = json.loads(args.review.read_text(encoding="utf-8-sig")) if args.review else None
    note = review_note(review, digest, malicious, suspicious, vendors)
    output.mkdir(parents=True)
    if note:
        (output / "review.json").write_text(json.dumps(review, indent=2), encoding="utf-8")
    snapshot = ""
    if not args.text_only:
        subprocess.run(["pwsh.exe", "-NoProfile", "-NonInteractive", "-File",
                        str(Path(__file__).with_name("scan_summary.ps1")), name, digest, date, counts,
                        str(output.resolve() / png)], check=True, timeout=30)
        image = (output / png).read_bytes()
        manifest = add_image_checksum(manifest, png, image)
        snapshot = snapshot_link(tag, png)
    notes = format_notes(release["body"], name, digest, link, counts, date, snapshot, note)
    (output / SUMS).write_bytes(manifest)
    (output / "notes.md").write_text(notes, encoding="utf-8", newline="\n")
    print(f"Prepared {output}. No GitHub changes made.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("tag")
    parser.add_argument("archive", type=Path, help="Final package next to SHA256SUMS.txt")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--scan", action="store_true", help="Submit the approved draft package if absent")
    mode.add_argument("--lookup", action="store_true", help="Retrieve by hash only, never upload")
    mode.add_argument("--web", nargs=4, metavar=("REPORT_URL", "FLAGGED", "TOTAL", "SUSPICIOUS"),
                      help="Record a manually checked, completed public report")
    mode.add_argument("--verify", type=Path, metavar="DIR", help="Compare prepared files with GitHub")
    parser.add_argument("--review", type=Path, help="Record an assessed false positive for these bytes and verdicts")
    parser.add_argument("--out", type=Path, help="New directory for notes, final checksums and PNG")
    parser.add_argument("--text-only", action="store_true", help="Use only when PNG creation is unavailable")
    args = parser.parse_args(argv)
    if args.review and not (args.web or args.lookup):
        parser.error("Use --review with --lookup or --web after checking the completed report")
    if bool(args.scan or args.lookup or args.web) != bool(args.out) or (args.text_only and not args.out):
        parser.error("Provide --out only and always with --scan, --lookup or --web")
    try:
        run(args)
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError,
            http.client.HTTPException, AttributeError) as error:
        message = str(error) if type(error) is ValueError else type(error).__name__
        parser.exit(1, f"Unverified: {message}. Inspect any submission by hash before retrying.\n")


if __name__ == "__main__":
    main()
