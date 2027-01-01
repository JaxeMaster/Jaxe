"""Verify the offline FP8 approval tool with inert, synthetic containers."""
import hashlib
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import confirm_fp8_exact as fp8


def digest(data):
    return hashlib.sha256(data).hexdigest()


class ApprovalTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.pin = self.root / "fp8-exact.sha256"
        self.manifest = self.root / "4.1.2.sha256"
        self.stock = self.root / "bin" / "fsr"
        self.pack = self.root / "bin" / "fsr-exact" / "rx9000"
        self.stock.mkdir(parents=True)
        self.pack.mkdir(parents=True)
        for folder in (self.stock, self.pack):
            for name in fp8.COMPANIONS:
                (folder / name).write_bytes(name.encode())
        (self.stock / fp8.UPSCALER).write_bytes(b"stock")
        shaders = [b"DXBC" + bytes(20) + struct.pack("<II", 32, i) for i in range(156)]
        self.data = b"inert" + b"".join(shaders)
        self.dll = self.pack / fp8.UPSCALER
        self.dll.write_bytes(self.data)
        lines = "".join(f"{digest(blob)}  {i}.dxil\n" for i, blob in enumerate(shaders))
        self.manifest.write_bytes(lines.replace("\n", "\r\n").encode())
        overrides = patch.multiple(fp8, STOCK_SHA256=digest(b"stock"), MANIFEST_SHA256=digest(lines.encode()))
        overrides.start()
        self.addCleanup(overrides.stop)

    def verify(self, trusted=None):
        fp8.confirm(self.root, self.manifest, trusted or digest(self.data))

    def test_complete_match_writes_once(self):
        self.verify()
        self.assertEqual(self.pin.read_text().strip(), digest(self.data))
        with self.assertRaises(FileExistsError):
            self.verify()

    def test_shader_match_alone_is_insufficient(self):
        self.dll.write_bytes(self.data + b"unexpected")
        with self.assertRaisesRegex(ValueError, "reviewed FP8"):
            self.verify()
        self.assertFalse(self.pin.exists())

    def test_approved_file_still_needs_every_shader(self):
        data = self.data[:-1]
        self.dll.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "shaders"):
            self.verify(digest(data))
        self.assertFalse(self.pin.exists())

    def test_wrong_manifest_rejected(self):
        self.manifest.write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "checksum list"):
            self.verify()
        self.assertFalse(self.pin.exists())

    def test_changed_stock_and_companions_rejected(self):
        (self.stock / fp8.UPSCALER).write_bytes(b"new")
        with self.assertRaisesRegex(ValueError, "original AMD"):
            self.verify()
        (self.pack / fp8.COMPANIONS[0]).write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "companion mismatch"):
            self.verify()
        self.assertFalse(self.pin.exists())

    def test_unrelated_file_rejected(self):
        (self.pack / "other.dll").write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "only the three"):
            self.verify()
        self.assertFalse(self.pin.exists())


if __name__ == "__main__":
    unittest.main()
