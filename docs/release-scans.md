# Scan the final package

For each patch or prerelease, include a VirusTotal file report for the archive players download. [VirusTotal shares submissions](https://docs.virustotal.com/reference/files-scan) with its community. The file may become available **before GitHub publication**. Only submit the final archive approved for public distribution. Keep private builds, credentials, game data, saves and logs out. Skip submission for embargoed builds, draft-only work and verification requests.

**A reviewed false positive does not block a release.** Scan every final package with VirusTotal and scan the staged assets locally. Keep the verdicts visible. Hold for credible malware, tampering, an unreviewed finding or incomplete or mismatched scan evidence. Never publish known malware. Vendor replies are optional for a documented assessment.

## 1. Match the exact download

Run the [Windows packaging checks](../README.md#building-from-source) for Windows ZIPs. Create a GitHub draft for the approved commit with the package, any separate downloads and the original player notes. Verify the target and uploaded files. Keep `SHA256SUMS.txt` locally beside the package with entries for each download. Upload the final manifest in step 3.

Run the commands from the repository root with Python 3.11+, an authenticated GitHub CLI and PowerShell. PNG generation uses PowerShell 7 on Windows. On other platforms add `--text-only` when generating notes. Set `$tag` to the draft tag and `$package` to the full path of the archive. Use one run per distribution.

Follow the [release naming rules](../README.md#release-naming) for new packages. Use the original tag and filename when verifying an older release.

| Tag | Distribution archive |
|---|---|
| `vYYYY.MM.DD.N` | `jaxe-vYYYY.MM.DD.N.zip` |
| `linux-vYYYY.MM.DD.N` | `jaxe-linux-vYYYY.MM.DD.N.tar.xz` |

A rebuild, signature change or repack invalidates the previous evidence. The report covers only the named archive. GitHub source archives, separate downloads and individual members may have different results.

```powershell
$scan = 'tools/scan_release.py'
$out = Join-Path (Split-Path -Parent $package) "scan-$tag"
python -B $scan $tag $package
if ($LASTEXITCODE) { throw 'Resolve the package or draft mismatch' }
```

This reads GitHub and checks the exact tag, uploaded filename, byte count and SHA-256 against the package and local checksum entry. It makes no VirusTotal request. Keep the output directory new and outside the package. Upload only explicitly named files.

## 2. Obtain one completed public file report

**With an API key** the helper checks `VT_API_KEY`, then `VIRUSTOTAL_API_KEY`, then the user-only file `~/.config/jaxe/virustotal.env` (on Windows, `%USERPROFILE%\.config\jaxe\virustotal.env`). Keep this file outside Git and restrict its permissions to your account. Save one plain `VT_API_KEY=` line with the key after the equals sign. Never echo the file or put the key in commands, logs or chat. The helper reads it only for API requests and does not export it to child processes.

Use the [API within its limits](https://docs.virustotal.com/reference/public-vs-premium-api). Only `--scan` can upload. The large-file service can return an HTTPS upload path under `bigfiles.virustotal.com/_ah/upload/`. Never log the full one-time URL.

```powershell
python -B $scan $tag $package --scan --out $out
if ($LASTEXITCODE) { throw 'Check report status before retrying' }
```

The helper looks up the SHA-256 first. Only an explicit missing file causes an upload. It uses the [large-file endpoint](https://docs.virustotal.com/reference/files-upload-url) above 32 MB, polls for completion, checks the file report and shows malicious, suspicious, undetected and harmless counts. Timeouts, failures and unsupported formats are excluded from those categories. The timestamp comes from the report. An existing complete report for identical bytes can be reused.

**Without a key** use the [VirusTotal website](https://www.virustotal.com/gui/home/upload) interactively. Search for the full SHA-256 first. If absent, select only `$package` and confirm the upload once. Wait for the completed file report. Match the full SHA-256 in Details and check the size. Open the public Detection tab in a signed-out view. Copy its [canonical link](https://docs.virustotal.com/docs/most-recent-report) into `$reportUrl` and transcribe both displayed numbers into `$flagged` and `$total`. Check each vendor for suspicious results too. Record their count in `$suspicious` even when the headline shows zero. If any verdict is unclear, stop. Never infer the numbers or use a bare hash link as evidence.

```powershell
python -B $scan $tag $package --web $reportUrl $flagged $total $suspicious --out $out
if ($LASTEXITCODE) { throw 'Review the URL, displayed counts and package' }
```

This mode verifies the URL against the file hash and checks the arithmetic. It relies on the operator for completion and results. Its timestamp is the observation time. Do not scrape the web UI.

**Recovery** · On a timeout, lost response or quota error check by hash first. Wait for the service or quota as needed. Use `python -B $scan $tag $package --lookup --out $out` to resume without uploading, or use the website. Use a fresh output directory after a partial write. For a PNG rendering failure retry the lookup or reviewed web route with `--text-only`. Keep the report, dated text and SHA-256. If no completed public report is available, keep the draft, report the reason and resume from this step. Do not substitute a URL reputation check or a private vendor ticket.

## Review detections

Compare the archive and changed components with their sources, the preceding release, local scans and available behavior reports. A single credible finding can be enough to stop. Examples include an unexpected executable, an unexplained integrity failure or corroborated malicious behavior. A low count or one vendor's name alone cannot settle a case. Never disable protection or modify a file to chase a verdict.

If the evidence supports a false positive, record the reason, each vendor and the exact label for this SHA-256. Distinguish your assessment from vendor confirmation. A repeat finding can use earlier evidence after checking the new bytes and the current report. No standing exception for a vendor or file name. If the evidence cannot resolve a credible concern, keep the draft and investigate.

For a reviewed report use a local JSON file with `sha256`, `findings` and `assessment`. Map each vendor to its category and label, for example `{"Example":["malicious","Generic.A"]}`. Use JSON null for an absent label. The assessment is one short, public sentence about the evidence. Never include a key, local path or private report. Use the exact values from the live report. Run the existing lookup again with `--review $reviewFile` and a fresh output directory, or add that option to the reviewed website command. The API path checks the vendor names, labels and counts. Check the names and labels manually on the website path. The helper records the assessment in the public notes, preserves counts in the image and saves a local review.json for verification. Keep that file out of release assets.

## 3. Review, attach and verify

- Review `notes.md` and the PNG in `$out`. The [helper](../tools/scan_release.py) inserts **Virus scan** before **Update** or appends it if that heading is absent. Compare the public report, hash, counts, timestamp and filenames. The [PNG](../tools/scan_summary.ps1) is a Jaxe summary. Keep all detections visible. A scan cannot certify safety or establish a false positive.
- Recheck the live report immediately before publishing. Reassess any changed detections and update the public evidence first. The helper pauses for review if a report contains detections.
- Check the target SHA, draft status and all assets again. Keep the original archive byte-for-byte unchanged. The output manifest preserves the original download entries and adds the PNG checksum. Use that final manifest for upload and the full release audit. Keep working files out of the asset list.

For a new verified draft, upload the missing files once and set the reviewed notes. On an interrupted run inspect the draft first. Skip already matching assets and edits. Resolve conflicts without blindly overwriting or deleting anything.

```powershell
$extra = @(Join-Path $out 'SHA256SUMS.txt')
$png = Join-Path $out "jaxe-scan-$tag.png"
if (Test-Path -LiteralPath $png) { $extra += $png }
gh release upload $tag @extra -R JaxeMaster/Jaxe
if ($LASTEXITCODE) { throw 'Inspect draft assets before retrying' }
gh release edit $tag -R JaxeMaster/Jaxe --draft --notes-file (Join-Path $out 'notes.md')
if ($LASTEXITCODE) { throw 'Inspect draft notes before retrying' }
python -B $scan $tag $package --verify $out
if ($LASTEXITCODE) { throw 'Resolve scan evidence mismatch' }
```

Verify the live report and finish any required assessment before publication. Repeat the last verification after authorized publication. Download the public package and PNG when present, check their digests and open the live report. Recheck the exact hash even if the live counts have changed since the snapshot. Include both links in release announcements.

Run `python -B tools/test_scan_release.py -v` for the offline checks.
