"""Run with python -B tools/test_release_zip.py."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo

from check_release_zip import QUICKSAVE_FILES, check_release


class ReleaseZip(unittest.TestCase):
    def check_layout(self, engine="bin/jaxe.exe", *extra, name="jaxe.zip", version=None, tag=None,
                     starters=("jaxe Launcher.exe", "jaxe Launcher.cmd"), launcher=b"fixture"):
        with TemporaryDirectory() as tmp:
            archive = Path(tmp) / name
            with ZipFile(archive, "w") as out:
                for member in (*starters, "jaxe.ps1", engine, "bin/D3D12/D3D12Core.dll",
                               "bin/shader-replace/test.dxil", *extra):
                    entry = ZipInfo()
                    # Keep the actual separator in the central directory on Windows.
                    entry.filename = member
                    out.writestr(entry, launcher if member == "jaxe.ps1" else b"fixture")
                if version is not None:
                    out.writestr("version.txt", version)
            return check_release(archive, tag=tag)

    def test_source_launcher_needs_export(self):
        with self.assertRaisesRegex(ValueError, "Export-Launcher"):
            self.check_layout(launcher=rb'. "$PSScriptRoot\launcher\navigation.ps1"')
        self.assertEqual(self.check_layout(launcher=b"param([switch]$NoGui)"), 6)

    def test_published_name_requires_matching_version(self):
        name = "jaxe-v2026.12.11.2.zip"
        with self.assertRaisesRegex(ValueError, "version.txt"):
            self.check_layout(name=name, version="2026.12.11.1")
        with self.assertRaisesRegex(ValueError, "version.txt"):
            self.check_layout(name=name)

    def test_tag_matches_asset_and_utf8_version(self):
        name = "jaxe-v2026.12.11.2.zip"
        for tag in ("v2026.12.11.2", "jaxe-v2026.12.11.2"):
            self.assertEqual(self.check_layout(name=name, version="\ufeff2026.12.11.2\r\n", tag=tag), 7)
        for tag in ("v2026.12.11.3", "v2026.12.11.2-rc"):
            with self.assertRaisesRegex(ValueError, "tag"):
                self.check_layout(name=name, version="2026.12.11.2", tag=tag)
        with self.assertRaisesRegex(ValueError, "name"):
            self.check_layout(name="other.zip", version="2026.12.11.2", tag="v2026.12.11.2")

    def test_slashes_extract_nested_files(self):
        self.assertEqual(self.check_layout("bin/jaxe.exe", "docs/café.txt"), 7)

    def test_old_vise_scripts_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "vise-scripts"):
            self.check_layout("bin/jaxe.exe", "vise-scripts/autosave.luau")

    def test_quicksave_dll_requires_its_source_and_license(self):
        entries = ["bin/jaxe.exe", "mods/quicksave.dll"]
        source = ["licenses/quicksave/" + name for name in QUICKSAVE_FILES]
        self.assertEqual(self.check_layout(*entries, *source), 7 + len(source))
        for missing in ("source/LICENSE", "source/src/Main.cpp", "build.ps1"):
            with self.assertRaisesRegex(ValueError, "quicksave"):
                self.check_layout(*entries, *(name for name in source if not name.endswith(missing)))

    def test_windows_separator_in_engine_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "backslashes"):
            self.check_layout(r"bin\jaxe.exe")

    def test_mixed_separators_in_other_files_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "backslashes"):
            self.check_layout("bin/jaxe.exe", r"docs\readme.txt")

    def test_each_launcher_starter_is_required(self):
        starters = ("jaxe Launcher.exe", "jaxe Launcher.cmd")
        for missing in starters:
            with self.assertRaisesRegex(ValueError, missing):
                self.check_layout(starters=[name for name in starters if name != missing])

    def test_flat_engine_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "bin/jaxe.exe"):
            self.check_layout("jaxe.exe")


if __name__ == "__main__":
    unittest.main()
