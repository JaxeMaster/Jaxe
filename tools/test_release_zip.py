"""Run with python -B tools/test_release_zip.py."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo

from check_release_zip import check_release


class ReleaseZip(unittest.TestCase):
    def check_layout(self, engine="bin/jaxe.exe", *extra):
        with TemporaryDirectory() as tmp:
            archive = Path(tmp) / "jaxe.zip"
            with ZipFile(archive, "w") as out:
                for name in ("jaxe Launcher.cmd", "jaxe.ps1", engine, "bin/D3D12/D3D12Core.dll",
                             "bin/shader-replace/test.dxil", *extra):
                    entry = ZipInfo()
                    # Keep the actual separator in the central directory on Windows.
                    entry.filename = name
                    out.writestr(entry, b"fixture")
            return check_release(archive)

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
