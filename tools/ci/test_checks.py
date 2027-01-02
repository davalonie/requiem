"""Tests of checks.py, with the standard library only: python3 tools/ci/test_checks.py"""
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import checks

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = (ROOT / ".github/workflows/pull-request.yml").read_text()
ALL = set(checks.CHECKS)


def needs(selected, **results):
    """GitHub's `needs` when the selected checks pass and the rest are skipped, except for `results`."""
    out = {"changes": {"result": "success", "outputs": {n: str(n in selected).lower() for n in ALL}}}
    out.update({n: {"result": "success" if n in selected else "skipped", "outputs": {}} for n in ALL})
    for name, result in results.items():
        out[name]["result"] = result
    return out


class Selection(unittest.TestCase):
    def test_representative_paths(self):
        for path, expected in {
            "README.md": set(),
            "docs/multiplatform/server.md": set(),
            "tests/contracts/README.md": set(),
            "crates/requiem-core/src/lib.rs": ALL - {"ios"},
            "Cargo.lock": ALL - {"ios"},
            "frontend/src/App.svelte": {"backend", "android", "app", "image"},
            "server/src/main.rs": {"rust", "image"},
            "server/helper/requiem_helper.py": {"backend", "rust", "image"},
            "server/helper/requirements.lock": {"backend", "rust", "image"},
            "middleware/homelab/store.py": {"backend", "rust"},
            "tests/contracts/playback.json": {"backend", "rust", "android", "app"},
            "tests/reference/captures/x.json": {"backend", "rust"},
            "tests/reference/ROUTES.md": {"backend", "rust"},
            "plugins/tauri-plugin-playback/src/lib.rs": {"android", "app"},
            "src-tauri/tauri.conf.json": {"android", "app"},
            "android/app/src/main/java/X.kt": {"backend", "android"},
            "android/app/src/test/java/X.kt": {"android"},
            "ios/Sources/X.swift": {"backend", "ios"},
            "compose.minimo.yaml": {"image"},
            "tools/release/smoke.py": {"image"},
            "tools/backup/requiem_backup.py": {"backend", "image"},
            ".github/workflows/rust-ci.yml": {"rust"},
            ".github/workflows/pull-request.yml": ALL,
            "tools/ci/checks.py": ALL,
        }.items():
            with self.subTest(path):
                self.assertEqual(checks.select([path]), expected)

    def test_a_name_that_only_begins_alike_is_not_inside(self):
        self.assertEqual(checks.select(["frontend-notes.txt", "servers/x", "Cargo.lock.txt"]), set())

    def test_every_place_exists(self):
        for place in {place for places in (*checks.CHECKS.values(), checks.EVERY) for place in places}:
            self.assertTrue((ROOT / place).exists(), place)

    def test_what_the_image_copies_is_watched(self):
        copied = re.findall(r"^!([^\n]+?)/?$", (ROOT / ".dockerignore").read_text(), re.M)
        self.assertGreater(len(copied), 4)
        self.assertEqual([p for p in copied if not checks.within(p, checks.CHECKS["image"])], [])

    def test_a_file_moved_away_counts_where_it_was(self):
        with tempfile.TemporaryDirectory() as folder:
            def git(*args):
                return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args], cwd=folder,
                                      check=True, capture_output=True, text=True).stdout.strip()
            git("init", "-q")
            for name in ("ios/Sources/Ñu.swift", "docs/a.md"):
                (Path(folder) / name).parent.mkdir(parents=True, exist_ok=True)
                (Path(folder) / name).write_text("the same text\n" * 20)
            git("add", "."), git("commit", "-qm", "one")
            git("mv", "ios/Sources/Ñu.swift", "docs/Ñu.swift"), git("commit", "-qm", "two")
            out = subprocess.run([sys.executable, Path(checks.__file__), "select", "HEAD^1", "HEAD"], cwd=folder, check=True,
                                 capture_output=True, text=True).stdout.split()
            self.assertEqual({line.split("=")[0] for line in out if line.endswith("=true")}, {"backend", "ios"})


class Requirement(unittest.TestCase):
    def test_selected_checks_that_pass_let_it_in(self):
        for selected in (set(), {"rust"}, ALL):
            self.assertEqual(checks.problems(needs(selected)), [])

    def test_a_check_that_did_not_pass_blocks(self):
        for result in ("failure", "cancelled", "skipped"):
            self.assertEqual(checks.problems(needs({"rust", "app"}, rust=result)), [f"rust: {result}"])

    def test_without_a_selection_nothing_gets_in(self):
        for result in ("failure", "cancelled"):
            self.assertIn(f"changes: {result}", checks.problems(needs(set(), changes=result)))
        self.assertEqual(len(checks.problems({})), 1 + len(ALL))
        lost = needs({"rust"})
        del lost["changes"]["outputs"]["rust"]
        self.assertEqual(checks.problems(lost), ["rust: not known whether it is needed"])

    def test_the_command_fails_as_github_reads_it(self):
        for given, code in ((needs(ALL), 0), (needs(ALL, image="failure"), 1)):
            done = subprocess.run([sys.executable, Path(checks.__file__), "require"], capture_output=True, text=True,
                                  env={**os.environ, "NEEDS": json.dumps(given)})
            self.assertEqual(done.returncode, code, done.stdout)


class Workflow(unittest.TestCase):
    """The pull request workflow runs, and waits for, exactly the checks that are chosen here."""

    def test_every_check_has_its_job_and_validate_waits_for_all(self):
        jobs = set(re.findall(r"^  ([a-z-]+):$", WORKFLOW.split("\njobs:\n")[1], re.M))
        self.assertEqual(jobs, ALL | set(checks.INFORMATIVE) | {"changes", "validate"})
        waited = re.search(r"  validate:.*?needs: \[([^\]]+)\]", WORKFLOW, re.S).group(1)
        self.assertEqual({name.strip() for name in waited.split(",")}, ALL | {"changes"})
        for name in ALL:
            self.assertIn(f"      {name}: ${{{{ steps.paths.outputs.{name} }}}}\n", WORKFLOW)
            self.assertIn(f"    if: needs.changes.outputs.{name} == 'true'\n", WORKFLOW)

    def test_an_informative_job_runs_with_its_check(self):
        for job, name in checks.INFORMATIVE.items():
            self.assertIn(f"  {job}:\n    needs: changes\n    if: needs.changes.outputs.{name} == 'true'\n", WORKFLOW)


if __name__ == "__main__":
    unittest.main()
