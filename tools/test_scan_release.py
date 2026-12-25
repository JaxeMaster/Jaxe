"""Offline release workflow tests. All GitHub and VirusTotal calls use fixtures."""
from contextlib import redirect_stdout, redirect_stderr
from io import StringIO
import json
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch, Mock

import scan_release as scan


TAG = "v2026.01.01.1"


def asset(name, data):
    return {"name": name, "size": len(data), "state": "uploaded", "digest": "sha256:" + scan.sha(data)}


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.out = self.root / "result"
        self.path = self.root / scan.package_name(TAG)
        self.data = b"fixture only"
        self.digest = scan.sha(self.data)
        self.path.write_bytes(self.data)
        self.manifest = self.root / scan.SUMS
        self.manifest.write_text(f"{self.digest} *{self.path.name}\n")
        self.release = {"tagName": TAG, "isDraft": True, "body": "Patch notes.\r\n\r\n## Update\r\n\r\nUpdate.",
                        "assets": [asset(self.path.name, self.data)]}
        self.url = scan.SITE + "/gui/file/" + self.digest + "/detection"
        self.png = self.out / f"jaxe-scan-{TAG}.png"
        self.enterContext(patch.object(scan, "github", return_value=self.release))
        self.enterContext(patch.dict(os.environ, {"VT_API_KEY": "fixture-key"}))
        self.enterContext(patch("scan_release.time.sleep"))
        self.conn = self.enterContext(patch("scan_release.http.client.HTTPSConnection")).return_value

    def invoke(self, *args, error=None):
        output = StringIO()
        with redirect_stdout(output), redirect_stderr(output):
            command = [TAG, str(self.path), *map(str, args)]
            if error is None:
                scan.main(command)
            else:
                with self.assertRaises(SystemExit) as exc:
                    scan.main(command)
                self.assertEqual(exc.exception.code, 1)
                self.assertIn(error, output.getvalue())
        self.assertNotIn("fixture-key", output.getvalue())
        return output.getvalue()

    def respond(self, *items):
        self.conn.getresponse.side_effect = [
            Mock(status=status, read=Mock(return_value=json.dumps(body).encode())) for status, body in items]

    def report(self, flags=0):
        attrs = {"sha256": self.digest, "size": len(self.data), "last_analysis_date": 1767225600,
                 "last_analysis_stats": {"malicious": flags, "suspicious": 1, "undetected": 60,
                                         "harmless": 0, "timeout": 3, "type-unsupported": 10}}
        return 200, {"data": {"type": "file", "id": self.digest, "attributes": attrs}}

    @unittest.skipUnless(os.name == "nt" and shutil.which("pwsh.exe"), "PNG needs PowerShell 7 on Windows")
    def test_report_and_png_survive_draft_and_public_readback(self):
        self.respond(self.report(2))
        output = self.invoke("--scan", "--out", self.out)
        self.assertEqual(self.conn.request.call_count, 1)
        self.assertEqual(self.conn.request.call_args.args[0], "GET")
        self.assertIn("REVIEW", output)
        notes = (self.out / "notes.md").read_text(encoding="utf-8")
        self.assertIn("2 malicious · 1 suspicious · 60 undetected", notes)
        self.assertIn("Analysed 2026-01-01 00:00 UTC", notes)
        self.assertLess(notes.index(scan.HEADING), notes.index("## Update"))
        self.assertTrue(self.png.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"))
        self.release["body"] = notes.replace("\n", "\r\n")
        for path in (self.png, self.out / scan.SUMS):
            self.release["assets"].append(asset(path.name, path.read_bytes()))
        self.invoke("--verify", self.out)
        self.release["isDraft"] = False
        self.invoke("--verify", self.out)
        self.assertEqual(notes.count(self.url), 1)
        self.assertEqual(notes.count(self.png.name), 1)
        self.assertTrue(notes.endswith("## Update\n\nUpdate.\n"))
        self.release["body"] = notes.replace(self.digest, "0" * 64)
        self.invoke("--verify", self.out, error="notes")
        self.release["body"] = notes
        self.png.write_bytes(b"edited")
        self.invoke("--verify", self.out, error="different GitHub asset")

    def test_new_large_package_uploaded_once_and_completed_before_render(self):
        self.respond((404, {"error": {"code": "NotFoundError"}}),
                     (200, {"data": scan.SITE + "/_ah/upload/once"}),
                     (200, {"data": {"type": "analysis", "id": "id/1"}}),
                     (200, {"data": {"type": "analysis", "id": "id/1", "attributes": {"status": "queued"}}}),
                     (200, {"data": {"type": "analysis", "id": "id/1", "attributes": {"status": "completed"}},
                            "meta": {"file_info": {"sha256": self.digest}}}), self.report())
        with patch.object(scan, "DIRECT_LIMIT", 4):
            self.invoke("--scan", "--out", self.out, "--text-only")
        calls = self.conn.request.call_args_list
        self.assertEqual([c.args[0] for c in calls], ["GET", "GET", "POST", "GET", "GET", "GET"])
        self.assertTrue(calls[1].args[1].endswith("/files/upload_url"))
        self.assertEqual(calls[2].args[1], "/_ah/upload/once")
        self.assertEqual(calls[2].kwargs["body"][1], self.data)
        self.assertIn(self.path.name.encode(), calls[2].kwargs["body"][0])
        self.assertIn("id%2F1", calls[3].args[1])
        self.assertIn(self.digest, calls[-1].args[1])

    def test_preflight_and_invalid_draft_never_send_data(self):
        self.invoke()
        self.release["isDraft"] = False
        self.invoke("--scan", "--out", self.out, error="only for a verified draft")
        self.release["isDraft"] = True
        self.release["assets"][0]["digest"] = "sha256:" + "0" * 64
        self.invoke("--scan", "--out", self.out, error="different GitHub asset")
        self.manifest.write_bytes(self.manifest.read_bytes() * 2)
        self.invoke("--scan", "--out", self.out, error="duplicate")
        self.conn.request.assert_not_called()
        self.assertFalse(self.out.exists())

    def test_web_report_must_match_and_counts_must_be_plausible(self):
        for url, hits, total in ((self.url + "x", 0, 60), (self.url, 2, 1), (self.url, 0, 0)):
            self.invoke("--web", url, hits, total, "--out", self.out, error="completed public report")
        self.invoke("--web", self.url, 0, 61, "--out", self.out, "--text-only")
        notes = (self.out / "notes.md").read_text(encoding="utf-8")
        self.assertIn("Checked ", notes)
        self.assertIn("0 of 61 vendors flagged", notes)
        self.assertNotIn(".png", notes)
        self.assertEqual((self.out / scan.SUMS).read_bytes(), self.manifest.read_bytes())
        self.conn.request.assert_not_called()

    def test_no_upload_on_missing_lookup_or_api_errors(self):
        self.respond((404, {"error": {"code": "NotFoundError"}}), (429, {}), (302, {}))
        self.invoke("--lookup", "--out", self.out, error="No report")
        for status in ("429", "302"):
            self.invoke("--scan", "--out", self.out, error=status)
        self.assertTrue(all(c.args[0] == "GET" for c in self.conn.request.call_args_list))
        self.assertFalse(self.out.exists())

    def test_empty_response_is_not_a_missing_file(self):
        self.respond((200, None))
        self.invoke("--scan", "--out", self.out, error="Unexpected VirusTotal response")
        self.assertEqual(self.conn.request.call_count, 1)
        self.assertEqual(self.conn.request.call_args.args[0], "GET")

    def test_missing_key_and_existing_output_never_submit(self):
        with patch.dict(os.environ, {"VT_API_KEY": "", "VIRUSTOTAL_API_KEY": ""}):
            self.invoke("--scan", "--out", self.out, error="No VT_API_KEY")
        with patch.dict(os.environ, {"VT_API_KEY": "fixture-key\n"}):
            self.invoke("--scan", "--out", self.out, error="Invalid VirusTotal key")
        self.out.mkdir()
        self.invoke("--scan", "--out", self.out, error="new output directory")
        self.conn.request.assert_not_called()

    def test_changed_multiplayer_checksum_rejected_even_if_uploaded(self):
        self.manifest.write_bytes(self.manifest.read_bytes() + b"a" * 64 + b" *sixm.dll\n")
        self.invoke("--web", self.url, 1, 52, "--out", self.out, "--text-only")
        self.release["body"] = (self.out / "notes.md").read_text(encoding="utf-8")
        sums = self.out / scan.SUMS
        sums.write_bytes(sums.read_bytes().replace(b"a" * 64, b"b" * 64))
        self.release["assets"].append(asset(scan.SUMS, sums.read_bytes()))
        self.invoke("--verify", self.out, error="original checksum manifest")

    def test_text_only_includes_report_without_update_heading_and_refuses_duplicate(self):
        self.release["body"] = "One fix."
        self.respond(self.report())
        self.invoke("--lookup", "--out", self.out, "--text-only")
        notes = (self.out / "notes.md").read_text(encoding="utf-8")
        self.assertTrue(notes.startswith("One fix.\n\n## Virus scan\n"))
        self.assertIn(self.url, notes)
        self.release["body"] = notes
        self.release["assets"].append(asset(scan.SUMS, self.manifest.read_bytes()))
        self.invoke("--verify", self.out)
        self.invoke("--scan", "--out", self.root / "repeat", error="existing scan")
        self.assertEqual(self.conn.request.call_count, 1)

    def test_upload_url_must_be_trusted(self):
        for url in ("http://www.virustotal.com/path", "https://www.virustotal.com@fake.invalid/upload"):
            with self.assertRaisesRegex(ValueError, "endpoint"):
                scan.VirusTotal().request(url, upload=(self.path.name, self.data))
        self.conn.request.assert_not_called()

    def test_wrong_report_incomplete_results_and_pending_job_leave_no_notes(self):
        mismatch, empty = self.report(), self.report()
        mismatch[1]["data"]["attributes"]["sha256"] = "0" * 64
        empty[1]["data"]["attributes"]["last_analysis_stats"] = {}
        self.respond(mismatch, empty, (404, {"error": {"code": "NotFoundError"}}),
                     (200, {"data": {"type": "analysis", "id": "id"}}),
                     *[(200, {"data": {"type": "analysis", "id": "id",
                                       "attributes": {"status": "in-progress"}}})] * 40)
        for error in ("identity mismatch", "Missing engine results", "pending"):
            self.invoke("--scan", "--out", self.out, error=error)
        self.assertFalse(self.out.exists())
        self.assertEqual(sum(c.args[0] == "POST" for c in self.conn.request.call_args_list), 1)

    def test_platform_package_names(self):
        self.assertEqual(scan.package_name("linux-" + TAG), f"jaxe-linux-{TAG}.tar.xz")
        self.assertEqual(scan.package_name("nvidia-" + TAG), f"jaxe-nvidia-4gb-{TAG}.zip")
        with self.assertRaises(ValueError):
            scan.package_name("source-" + TAG)


if __name__ == "__main__":
    unittest.main()
