"""Run with python -B tools/test_release_zip.py."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo

from check_release_zip import check_release


class ReleaseZip(unittest.TestCase):
    def check_layout(self, engine="bin/jaxe.exe", *extra, name="jaxe.zip", version=None, tag=None):
        with TemporaryDirectory() as tmp:
            archive = Path(tmp) / name
            with ZipFile(archive, "w") as out:
                for member in ("jaxe Launcher.cmd", "jaxe.ps1", engine, "bin/D3D12/D3D12Core.dll",
                               "bin/shader-replace/test.dxil", *extra):
                    entry = ZipInfo()
                    # Keep the actual separator in the central directory on Windows.
                    entry.filename = member
                    out.writestr(entry, b"fixture")
                if version is not None:
                    out.writestr("version.txt", version)
            return check_release(archive, tag=tag)

    def test_published_name_requires_matching_version(self):
        name = "jaxe-v2026.12.11.2.zip"
        with self.assertRaisesRegex(ValueError, "version.txt"):
            self.check_layout(name=name, version="2026.12.11.1")
        with self.assertRaisesRegex(ValueError, "version.txt"):
            self.check_layout(name=name)

    def test_tag_matches_asset_and_utf8_version(self):
        name = "jaxe-v2026.12.11.2.zip"
        for tag in ("v2026.12.11.2", "jaxe-v2026.12.11.2"):
            self.assertEqual(self.check_layout(name=name, version="\ufeff2026.12.11.2\r\n", tag=tag), 6)
        for tag in ("v2026.12.11.3", "v2026.12.11.2-rc"):
            with self.assertRaisesRegex(ValueError, "tag"):
                self.check_layout(name=name, version="2026.12.11.2", tag=tag)
        with self.assertRaisesRegex(ValueError, "name"):
            self.check_layout(name="other.zip", version="2026.12.11.2", tag="v2026.12.11.2")

    def test_slashes_extract_nested_files(self):
        self.assertEqual(self.check_layout("bin/jaxe.exe", "docs/café.txt"), 6)

    def test_windows_separator_in_engine_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "backslashes"):
            self.check_layout(r"bin\jaxe.exe")

    def test_mixed_separators_in_other_files_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "backslashes"):
            self.check_layout("bin/jaxe.exe", r"docs\readme.txt")

    def test_flat_engine_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "bin/jaxe.exe"):
            self.check_layout("jaxe.exe")


if __name__ == "__main__":
    unittest.main()
