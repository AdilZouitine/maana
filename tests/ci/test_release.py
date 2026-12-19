"""Rehearse release verification against a temporary synthetic bundle."""

import tempfile
import unittest
from pathlib import Path

from scripts import release


class BundleTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.bundle = self.root / "dist"
        self.bundle.mkdir()
        for name in release.PAYLOAD:
            (self.bundle / name).write_bytes(b"synthetic")
        self.allowed = release.sign(self.bundle, self.root)
        release.verify(self.bundle, self.allowed)

    def test_stray_file(self):
        (self.bundle / "private.lean").touch()
        with self.assertRaisesRegex(ValueError, "unexpected contents"):
            release.verify(self.bundle, self.allowed)

    def test_symlink_with_matching_bytes(self):
        outside = self.root / "outside"
        client = self.bundle / "mana"
        client.rename(outside)
        client.symlink_to(outside)
        with self.assertRaisesRegex(ValueError, "regular files"):
            release.verify(self.bundle, self.allowed)

    def test_corruption(self):
        (self.bundle / "mana").write_bytes(b"bad")
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            release.verify(self.bundle, self.allowed)

    def test_unsigned_replacement_manifest(self):
        (self.bundle / "mana").write_bytes(b"bad")
        (self.bundle / "SHA256SUMS").write_bytes(release.manifest(self.bundle))
        with self.assertRaisesRegex(ValueError, "signature rejected"):
            release.verify(self.bundle, self.allowed)

    def test_incomplete_sbom(self):
        with self.assertRaisesRegex(ValueError, "missing packages"):
            release.check_sbom({"packages": []}, {("mana-cli", "0.1.0")})
