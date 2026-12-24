"""Unit tests for publish_guard.py (python -m unittest, no dependencies)."""
import contextlib
import io
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import publish_guard as g


class GuardTest(unittest.TestCase):
    """Against a real repository: an old run that is started again."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        root = Path(self.dir.name)
        self.origin, self.clone = root / "origin.git", root / "clone"
        self.git("init", "--quiet", "--bare", str(self.origin), cwd=root)
        self.git("clone", "--quiet", str(self.origin), str(self.clone), cwd=root)
        self.old = self.commit("old build")
        self.new = self.commit("newer push")
        cwd = os.getcwd()
        self.addCleanup(os.chdir, cwd)
        os.chdir(self.clone)

    def git(self, *args, cwd=None):
        return subprocess.run(
            ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
            cwd=cwd or self.clone, check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, message):
        self.git("commit", "--quiet", "--allow-empty", "-m", message)
        self.git("push", "--quiet", "origin", "HEAD:main")
        return self.git("rev-parse", "HEAD")

    def release(self, tag, sha):
        self.git("tag", tag, sha)
        self.git("push", "--quiet", "origin", tag)
        self.git("tag", "-d", tag)

    def run_guard(self, tag, sha, *options):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), mock.patch.dict(os.environ, {"GITHUB_OUTPUT": ""}):
            code = g.main(["--tag", tag, "--sha", sha, *options])
        return code, out.getvalue().strip()

    def test_a_first_release_and_the_same_run_again_may_publish(self):
        self.assertEqual(self.run_guard("v1.0.0", self.new), (0, "newest=true"))
        self.release("v1.0.0", self.new)
        self.assertEqual(self.run_guard("v1.0.0", self.new), (0, "newest=true"))

    def test_an_old_run_does_not_replace_the_same_version_of_a_newer_commit(self):
        self.release("v1.0.0", self.new)
        code, message = self.run_guard("v1.0.0", self.old)
        self.assertEqual(code, 1)
        self.assertIn("already released", message)

    def test_a_run_that_finishes_the_crates_of_a_tagged_release_passes(self):
        self.release("v1.0.0", self.old)
        self.assertEqual(self.run_guard("v1.0.0", self.new), (0, "newest=true"))

    def test_an_older_version_does_not_take_latest_back(self):
        self.release("v1.0.0", self.old)
        self.release("v1.0.1", self.new)
        self.assertEqual(self.run_guard("v1.0.0", self.old), (0, "newest=false"))

    # The library version both runs publish is untagged when the newer run's
    # crates stopped half way; the rest must come from its commit.
    def test_an_old_run_leaves_its_crates_to_the_same_version_of_a_newer_commit(self):
        self.release("v1.0.0", self.new)
        self.assertEqual(self.run_guard("v1.0.0", self.old, "--crates")[0], 1)

    def test_an_old_run_leaves_its_crates_to_a_newer_version(self):
        self.release("v1.0.0", self.old)
        self.release("v1.0.1", self.new)
        code, message = self.run_guard("v1.0.0", self.old, "--crates")
        self.assertEqual(code, 1)
        self.assertIn("v1.0.1 was released after v1.0.0", message)

    def test_the_newest_release_publishes_its_crates(self):
        self.assertEqual(self.run_guard("v1.0.0", self.old, "--crates"), (0, "newest=true"))
        self.release("v1.0.0", self.old)
        self.assertEqual(self.run_guard("v1.0.0", self.old, "--crates"), (0, "newest=true"))
        # A push that only finishes the crates builds a descendant of the tag.
        self.assertEqual(self.run_guard("v1.0.0", self.new, "--crates"), (0, "newest=true"))


if __name__ == "__main__":
    unittest.main()
