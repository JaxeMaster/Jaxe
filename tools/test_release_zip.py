"""Run with python -B tools/test_release_zip.py."""

import hashlib
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

import stage_radv
from check_release_zip import QUICKSAVE_FILES, check_release


class ReleaseZip(unittest.TestCase):
    def check_layout(self, engine="bin/jaxe.exe", *extra, name="jaxe.zip", version=None, tag=None,
                     starters=("jaxe Launcher.cmd",), launcher=b"fixture"):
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

    def test_bundled_radv_requires_complete_pack(self):
        launcher = b"function Initialize-DriverEngine("
        with self.assertRaisesRegex(ValueError, "RADV"):
            self.check_layout(launcher=launcher)
        with self.assertRaisesRegex(ValueError, "RADV"):
            self.check_layout("bin/jaxe.exe", "bin/d3d12.dll", launcher=launcher)

    def test_stage_and_verify_radv_against_external_pins(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp) / "stage"
            inputs = Path(tmp) / "inputs"
            (root / "bin").mkdir(parents=True)
            (root / "bin/jaxe.exe").write_bytes(b"engine")
            pins = {}
            for name in stage_radv.PINS:
                folder = inputs / "licenses" if name.startswith("licenses/") else inputs
                target = folder / Path(name).name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(name.encode())
                pins[name] = hashlib.sha256(name.encode()).hexdigest()
            drivers = {Path(k).name: v for k, v in pins.items() if k.endswith(".dll")}
            self.assertEqual(len(drivers), 8)
            self.assertTrue({"dxgi.dll", "d3d11.dll"} <= drivers.keys())
            self.assertTrue({"dxgi.dll", "d3d11.dll"} <= stage_radv.EXTERNAL)
            with patch.multiple(stage_radv, PINS=pins, DRIVERS=drivers, BUNDLED=inputs):
                stage_radv.stage(inputs, root)
                stage_radv.stage(inputs, root)
                names = [p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()]
                sources = root.parent / stage_radv.SOURCES
                stage_radv.check_radv(root, names, sources)
                with self.assertRaisesRegex(ValueError, "missing RADV"):
                    stage_radv.check_radv(root, names, root / stage_radv.SOURCES)
                with self.assertRaisesRegex(ValueError, "missing RADV"):
                    stage_radv.check_radv(root, [n for n in names if n != "bin/radv/d3d11.dll"], sources)
                with self.assertRaisesRegex(ValueError, "native directory"):
                    stage_radv.check_radv(root, names + ["bin/d3d11.dll"], sources)
                manifest = root / stage_radv.MANIFEST
                manifest.write_text("{}")
                with self.assertRaisesRegex(ValueError, "manifest"):
                    stage_radv.check_radv(root, names, sources)
                (root / "bin/radv/dxgi.dll").write_bytes(b"wrong")
                manifest.write_text(json.dumps(dict(drivers, **{"dxgi.dll": hashlib.sha256(b"wrong").hexdigest()})))
                with self.assertRaisesRegex(ValueError, "checksum"):
                    stage_radv.check_radv(root, names, sources)
                with self.assertRaises(FileExistsError):
                    stage_radv.stage(inputs, root)

    def test_managed_kerosene_needs_matching_patch(self):
        launcher = b"KeroseneChannel = 'Jaxe managed'\n$KeroseneTag = 'v0.15.0-alpha'"
        with self.assertRaisesRegex(ValueError, "missing managed Kerosene"):
            self.check_layout(launcher=launcher)
        files = ["kerosene-patched/" + f for f in ("Kerosene.asi", "kerosene.patch", "LICENSE", "THIRD-PARTY.txt")]
        with self.assertRaisesRegex(ValueError, "does not match"):
            self.check_layout("bin/jaxe.exe", *files, launcher=launcher)

    def test_source_launcher_needs_export(self):
        with self.assertRaisesRegex(ValueError, "Export-Launcher"):
            self.check_layout(launcher=rb'. "$PSScriptRoot\launcher\navigation.ps1"')
        self.assertEqual(self.check_layout(launcher=b"param([switch]$NoGui)"), 5)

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

    def test_nvidia_prerelease_requires_cmd_only_and_its_own_tag(self):
        name = "jaxe-nvidia-4gb-v2026.12.25.1.zip"
        version = "2026.12.25.1"
        tag = "nvidia-v" + version
        self.assertEqual(self.check_layout(name=name, tag=tag, version=version), 6)
        with self.assertRaisesRegex(ValueError, "tag"):
            self.check_layout(name=name, tag="v" + version, version=version)
        with self.assertRaisesRegex(ValueError, "jaxe Launcher.exe"):
            self.check_layout("bin/jaxe.exe", "jaxe Launcher.exe", name=name, tag=tag, version=version)

    def test_slashes_extract_nested_files(self):
        self.assertEqual(self.check_layout("bin/jaxe.exe", "docs/café.txt"), 6)

    def test_bundled_prone_needs_the_archive_pinned_by_the_launcher(self):
        digest = hashlib.sha256(b"fixture").hexdigest()
        launcher = ("AddProne = @{ Name = 'Prone Firing'\n"
                    f"    Pin = @{{ Tag = 'v1.0.1'; Packed = '{digest}' }} }}").encode()
        with self.assertRaisesRegex(ValueError, "AddProne"):
            self.check_layout(launcher=launcher)
        self.assertEqual(self.check_layout("bin/jaxe.exe", "preinstalled/AddProne.zip", launcher=launcher), 6)
        with self.assertRaisesRegex(ValueError, "AddProne"):
            self.check_layout("bin/jaxe.exe", "preinstalled/AddProne.zip",
                              launcher=launcher.replace(digest.encode(), b"0" * 64))

    def test_retired_radio_is_rejected_but_prone_is_allowed(self):
        for member in ("preinstalled/AddSpotify.zip", "PREINSTALLED/addspotify.ZIP", "bin/mods/zSpotifyRadioTrial.dll",
                       "preinstalled/SpotifyRadioBridgeCLI-v1.9.4.zip", "bin/mods/SpotifySpatialAudio.exe"):
            with self.subTest(member=member), self.assertRaisesRegex(ValueError, "Spotify"):
                self.check_layout("bin/jaxe.exe", member)
        with self.assertRaisesRegex(ValueError, "Spotify"):
            self.check_layout(launcher=b"Repo = 'Geovannisz/Spotify-Radio-Bridge'")
        self.assertEqual(self.check_layout("bin/jaxe.exe", "preinstalled/AddProne.zip"), 6)

    def test_player_zip_omits_root_guides_and_keeps_notices(self):
        for guide in ("README.md", "AMD-lighting.md", "MemoryManagement.md", "rx6000.MD"):
            with self.subTest(guide=guide), self.assertRaisesRegex(ValueError, "guide"):
                self.check_layout("bin/jaxe.exe", guide)
        self.assertEqual(self.check_layout("bin/jaxe.exe", "fast-bcpack-notices.md",
                                           "optiscaler/Licenses/FidelityFX_v2_LICENSE.md"), 7)

    def test_old_vise_scripts_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "vise-scripts"):
            self.check_layout("bin/jaxe.exe", "vise-scripts/autosave.luau")

    def test_quicksave_dll_requires_its_source_and_license(self):
        entries = ["bin/jaxe.exe", "mods/quicksave.dll"]
        source = ["licenses/quicksave/" + name for name in QUICKSAVE_FILES]
        self.assertEqual(self.check_layout(*entries, *source), 6 + len(source))
        for missing in ("source/LICENSE", "source/src/Main.cpp", "build.ps1"):
            with self.assertRaisesRegex(ValueError, "quicksave"):
                self.check_layout(*entries, *(name for name in source if not name.endswith(missing)))

    def test_windows_separator_in_engine_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "backslashes"):
            self.check_layout(r"bin\jaxe.exe")

    def test_mixed_separators_in_other_files_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "backslashes"):
            self.check_layout("bin/jaxe.exe", r"docs\readme.txt")

    def test_cmd_is_required(self):
        with self.assertRaisesRegex(ValueError, "jaxe Launcher.cmd"):
            self.check_layout(starters=())

    def test_retired_launcher_is_rejected_even_alongside_cmd(self):
        for starter in ("jaxe Launcher.exe", "JAXE LAUNCHER.EXE", "old/jaxe Launcher.exe"):
            with self.assertRaisesRegex(ValueError, "jaxe Launcher.exe"):
                self.check_layout(starters=("jaxe Launcher.cmd", starter))

    def test_flat_engine_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "bin/jaxe.exe"):
            self.check_layout("jaxe.exe")


if __name__ == "__main__":
    unittest.main()
