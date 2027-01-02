"""Tests of candidate.py, with the standard library only: python3 tools/ci/test_candidate.py"""
import contextlib
import io
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

import candidate

REVISION = "a" * 40


class Candidate(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def run_with(self, *names, version="1.0.0-rc.1", revision=REVISION):
        for name in names:
            (self.folder / name).write_bytes(name.encode())
        with contextlib.redirect_stdout(io.StringIO()):
            return candidate.main([str(self.folder), version, revision])

    def check(self):
        return subprocess.run(["sha256sum", "-c", "SHA256SUMS"], cwd=self.folder, capture_output=True).returncode

    def test_every_file_is_described_and_can_be_checked(self):
        names = ["app-debug.apk", "compose.minimo.yaml", "compose.yaml", "requiem-app", "requiem-backup.sh", "requiem-image-1.0.0-rc.1-amd64.tar.gz"]
        self.assertEqual(self.run_with(*names), 0)
        manifest = json.loads((self.folder / "candidate.json").read_text())
        self.assertEqual([f["name"] for f in manifest["files"]], names)
        self.assertEqual((manifest["version"], manifest["revision"]), ("1.0.0-rc.1", REVISION))
        self.assertEqual(self.check(), 0)
        (self.folder / "app-debug.apk").write_bytes(b"cut")
        self.assertNotEqual(self.check(), 0)

    def test_the_files_of_every_system_are_known(self):
        self.assertEqual(self.run_with("Requiem_1.0.0-rc.1_x64-setup.exe", "Requiem_1.0.0-rc.1_universal.dmg", "Requiem.ipa"), 0)

    def test_again_over_its_own_files(self):
        self.run_with("compose.yaml")
        self.assertEqual(self.run_with("compose.yaml"), 0)
        self.assertEqual(self.check(), 0)

    def test_refuses_what_it_does_not_know(self):
        with self.assertRaises(SystemExit):
            self.run_with("secret.jks")

    def test_refuses_a_stable_version_a_short_revision_and_nothing_at_all(self):
        with self.assertRaises(SystemExit):
            self.run_with("compose.yaml", version="1.0.0")
        with self.assertRaises(SystemExit):
            self.run_with("compose.yaml", revision="abc1234")
        (self.folder / "compose.yaml").unlink()
        with self.assertRaises(SystemExit):
            self.run_with()

    def test_every_version_is_found_in_this_revision(self):
        found = candidate.tools()
        self.assertTrue(all(found.values()), found)


if __name__ == "__main__":
    unittest.main()
