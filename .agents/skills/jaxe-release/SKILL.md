---
name: jaxe-release
description: Prepare or verify a Jaxe release, package a playable archive, or check antivirus evidence before publication.
---

# Release Jaxe

Confirm the repository, requested platform, tag, previous full package and exact merged commit. Check existing drafts and tags before creating anything. Publication, public scanning and community announcements require the user's authorization for their respective scope. Keep a draft-only request local.

Follow the [release naming rules](../../../README.md#release-naming) for every new release, prerelease and hotfix. Never copy GPU vendor labels such as `(AMD)` or `(NVIDIA)` from older releases. Keep vendor names out of titles, tags, build labels, package filenames and announcement headlines. Describe hardware-specific fixes in the notes.

Run any live package smoke tests [uncapped](../jaxe-performance/references/protocol.md#uncapped-game-tests) using a disposable profile.

1. Follow the [build instructions](../../../README.md#building-from-source). Compare the staged inventory with the previous release, replace changed components from the verified build and check every checksum. Keep licenses, required source and build instructions. Omit the repository README and standalone engineering guides from the playable ZIP.
2. Run the Windows ZIP checker on Windows and Linux when preparing a Windows release. Check the launcher and updater with disposable fixtures. Scan the archive, extracted files and accompanying downloads locally. Record the results against the actual bytes.
3. Follow [Scan the final package](../../../docs/release-scans.md) for the approved public archive. Use the local key file or environment variables described there. Keep secrets and one-time URLs out of commands, logs and release notes.
4. **A reviewed false positive does not block a release.** Scan every final package with VirusTotal and scan the staged assets locally. Keep the verdicts visible. Hold for credible malware, tampering, an unreviewed finding or incomplete or mismatched scan evidence. Never publish known malware. Vendor replies are optional for a documented assessment.
5. Immediately before authorized publication, verify the live report still matches the reviewed evidence. Check the draft title and tag against the naming rules. For stable Windows releases, require the exact title `jaxe {tag}` and archive `jaxe-{tag}.zip`. Match the draft target, notes, archive and manifest. After publication check the tag, download digests and report links again. Return the evidence and any limitations.
