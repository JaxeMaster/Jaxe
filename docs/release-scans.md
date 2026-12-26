# Scan the final package

For each patch or prerelease, include a VirusTotal file report for the archive players download. [VirusTotal shares submissions](https://docs.virustotal.com/reference/files-scan) with its community. The file may become available **before GitHub publication**. Only submit the final archive approved for public distribution. Keep private builds, credentials, game data, saves and logs out. Skip submission for embargoed builds, draft-only work and verification requests.

## 1. Match the exact download

Run the [Windows packaging checks](../README.md#building-from-source) for Windows ZIPs. Create a GitHub draft for the approved commit with the package, any separate downloads and the original player notes. Verify the target and uploaded files. Keep `SHA256SUMS.txt` locally beside the package with entries for each download. Upload the final manifest in step 3.

Run the commands from the repository root with Python 3.11+, an authenticated GitHub CLI and PowerShell. PNG generation uses PowerShell 7 on Windows. On other platforms add `--text-only` when generating notes. Set `$tag` to the draft tag and `$package` to the full path of the archive. Use one run per distribution.

| Tag | Distribution archive |
|---|---|
| `vYYYY.MM.DD.N` | `jaxe-vYYYY.MM.DD.N.zip` |
| `nvidia-vYYYY.MM.DD.N` | `jaxe-nvidia-4gb-vYYYY.MM.DD.N.zip` |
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

**With an API key** set `VT_API_KEY` or `VIRUSTOTAL_API_KEY` in your environment, subject to [API use limits](https://docs.virustotal.com/reference/public-vs-premium-api). Keep keys out of commands, logs and Git. Only `--scan` can upload a file.

```powershell
python -B $scan $tag $package --scan --out $out
if ($LASTEXITCODE) { throw 'Check report status before retrying' }
```

The helper looks up the SHA-256 first. Only an explicit missing file causes an upload. It uses the [large-file endpoint](https://docs.virustotal.com/reference/files-upload-url) above 32 MB, polls for completion, checks the file report and shows malicious, suspicious, undetected and harmless counts. Timeouts, failures and unsupported formats are excluded from those categories. The timestamp comes from the report. An existing complete report for identical bytes can be reused.

**Without a key** use the [VirusTotal website](https://www.virustotal.com/gui/home/upload) interactively. Search for the full SHA-256 first. If absent, select only `$package` and confirm the upload once. Wait for the completed file report. Match the full SHA-256 in Details and check the size. Open the public Detection tab in a signed-out view. Copy its [canonical link](https://docs.virustotal.com/docs/most-recent-report) into `$reportUrl` and transcribe both displayed numbers into `$flagged` and `$total`. Check the vendors for suspicious results too. Never infer the numbers or use a bare hash link as evidence.

```powershell
python -B $scan $tag $package --web $reportUrl $flagged $total --out $out
if ($LASTEXITCODE) { throw 'Review the URL, displayed counts and package' }
```

This mode verifies the URL against the file hash and checks the arithmetic. It relies on the operator for completion and results. Its timestamp is the observation time. Do not scrape the web UI.

**Recovery** · On a timeout, lost response or quota error check by hash first. Wait for the service or quota as needed. Use `python -B $scan $tag $package --lookup --out $out` to resume without uploading, or use the website. Use a fresh output directory after a partial write. For a PNG rendering failure retry the lookup or reviewed web route with `--text-only`. Keep the report, dated text and SHA-256. If no completed public report is available, keep the draft, report the reason and resume from this step. Do not substitute a URL reputation check or a private vendor ticket.

## 3. Review, attach and verify

- Review `notes.md` and the PNG in `$out`. The [helper](../tools/scan_release.py) inserts **Virus scan** before **Update** or appends it if that heading is absent. Compare the public report, hash, counts, timestamp and filenames. The [PNG](../tools/scan_summary.ps1) is a Jaxe summary. Keep all detections visible. A scan cannot certify safety or establish a false positive.
- If vendors flag the archive or return suspicious results, show the maintainer the live report and counts before publication. Review the finding and disposition before proceeding. Keep protection enabled. Never try successive builds just to lower detections.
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

Leave the draft unpublished until verification succeeds and any findings have been reviewed. Repeat the last verification after authorized publication. Download the public package and PNG when present, check their digests and open the live report. Recheck the exact hash even if the live counts have changed since the snapshot. Include both links in release announcements.

Run `python -B tools/test_scan_release.py -v` for the offline checks.
