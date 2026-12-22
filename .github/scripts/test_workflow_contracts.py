"""ci.yml rehearses what release.yml ships, so the steps they share stay the same.

The pairs below are the steps that are the same text in both files today
(audit 2026-12 A59): CI's bundle job builds the installers with the release
build's matrix and steps, its test job sets up Linux as the release build does
before it tests, its wheel job builds the Python packages as pypi-build does,
its update test installs the update check's tauri-driver, and its lint job
verifies the crates.io packages as crates-check does. A step changed in
one file only fails here: change both, or take the pair out of the list on
purpose. Comments and blank lines are not compared, since each file explains
its steps in its own words. The companion binaries are built by one local
action, `.github/actions/companion-binaries`, which ci_scope.py counts as an
input of the bundle job; its pair here checks that both files call it the same
way.

python -m unittest, no dependencies.
"""
from __future__ import annotations

import unittest
from pathlib import Path

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"

# (ci.yml job, release.yml job, a line that picks the step out of its job)
STEP_PAIRS = (
    ("bundle", "build", "- name: Install the pinned toolchain (rust-toolchain.toml)"),
    ("bundle", "build", "- name: Build companion binaries"),
    ("bundle", "build", "- name: Prepare macOS playback and recording"),
    ("test", "build", "- name: Linux packages for Tauri and ALSA"),
    ("test", "build", "- name: Lua compiler for generated REAPER scripts"),
    ("python-wheels", "pypi-build", "- name: Build the source distribution"),
    ("python-wheels", "pypi-build", "command: build"),
    ("update-e2e", "update-check", "- name: Install tauri-driver"),
    ("lint", "crates-check", "- name: crates.io packages build"),
)
# (ci.yml job, release.yml job) whose matrices must list the same builds.
MATRIX_PAIRS = (("bundle", "build"),)


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _significant(lines: list[str]) -> list[str]:
    return [line for line in lines if line.strip() and not line.lstrip().startswith("#")]


def jobs(text: str) -> dict[str, list[str]]:
    """Each job id under the top-level ``jobs:`` key, with the lines below it."""
    out: dict[str, list[str]] = {}
    current = None
    inside = False
    for line in text.splitlines():
        if line.rstrip() == "jobs:":
            inside = True
            continue
        if not inside or not line.strip() or line.lstrip().startswith("#"):
            if current is not None:
                out[current].append(line)
            continue
        if _indent(line) == 0:
            break
        if _indent(line) == 2 and line.rstrip().endswith(":"):
            current = line.strip()[:-1]
            out[current] = []
        elif current is not None:
            out[current].append(line)
    return out


def _block(lines: list[str], key: str) -> list[str]:
    """The lines nested under the first ``key:`` line, comments dropped."""
    lines = _significant(lines)
    for index, line in enumerate(lines):
        if line.strip().split(" &")[0] == key + ":":
            below = []
            for nested in lines[index + 1:]:
                if _indent(nested) <= _indent(line):
                    break
                below.append(nested)
            return below
    raise LookupError(f"no {key}: block")


def steps(job_lines: list[str]) -> list[str]:
    """The job's steps, each dedented to its ``- `` line."""
    body = _block(job_lines, "steps")
    if not body:
        return []
    indent = _indent(body[0])
    out: list[list[str]] = []
    for line in body:
        if _indent(line) == indent and line.lstrip().startswith("- "):
            out.append([])
        out[-1].append(line[indent:])
    return ["\n".join(step) for step in out]


def step(text: str, job: str, picks: str) -> str:
    """The one step of ``job`` with a line that starts with ``picks``."""
    if job not in jobs(text):
        raise LookupError(f"no job {job}")
    found = [
        candidate
        for candidate in steps(jobs(text)[job])
        if any(line.strip().startswith(picks) for line in candidate.splitlines())
    ]
    if len(found) != 1:
        raise LookupError(f"{len(found)} steps of {job} match {picks!r}")
    return found[0]


def matrix(text: str, job: str) -> str:
    lines = _block(_block(jobs(text)[job], "strategy"), "matrix")
    indent = _indent(lines[0]) if lines else 0
    return "\n".join(line[indent:] for line in lines)


class WorkflowContractTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ci = (WORKFLOWS / "ci.yml").read_text(encoding="utf-8")
        cls.release = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")

    def test_shared_steps_are_the_same_in_both_workflows(self):
        for ci_job, release_job, picks in STEP_PAIRS:
            with self.subTest(step=picks, ci=ci_job, release=release_job):
                self.assertEqual(
                    step(self.ci, ci_job, picks), step(self.release, release_job, picks)
                )

    def test_ci_builds_the_installers_the_release_builds(self):
        for ci_job, release_job in MATRIX_PAIRS:
            with self.subTest(ci=ci_job, release=release_job):
                self.assertTrue(matrix(self.ci, ci_job))
                self.assertEqual(matrix(self.ci, ci_job), matrix(self.release, release_job))


SAMPLE = """\
name: sample
on: push
jobs:
  first:
    strategy: &shared
      fail-fast: false
      matrix:
        include:
          - name: linux
            os: ubuntu-24.04
    runs-on: ${{ matrix.os }}
    steps:
      # Explains the build.
      - name: Build
        shell: bash
        run: |
          cargo build
          # a shell comment

      - uses: some/action@v1
        with:
          command: build
  second:
    runs-on: ubuntu-24.04
    steps:
      - name: Build
        run: cargo build --release
env:
  X: "1"
"""


class ParserTest(unittest.TestCase):
    def test_jobs_stop_at_the_next_top_level_key(self):
        self.assertEqual(list(jobs(SAMPLE)), ["first", "second"])
        self.assertNotIn('X: "1"', "\n".join(jobs(SAMPLE)["second"]))

    def test_steps_drop_comments_and_blank_lines(self):
        self.assertEqual(
            steps(jobs(SAMPLE)["first"]),
            [
                "- name: Build\n  shell: bash\n  run: |\n    cargo build",
                "- uses: some/action@v1\n  with:\n    command: build",
            ],
        )

    def test_a_step_changed_in_one_job_differs(self):
        self.assertNotEqual(step(SAMPLE, "first", "- name: Build"), step(SAMPLE, "second", "- name: Build"))

    def test_a_missing_or_ambiguous_step_is_an_error(self):
        with self.assertRaisesRegex(LookupError, "0 steps"):
            step(SAMPLE, "first", "- name: Renamed")
        with self.assertRaisesRegex(LookupError, "no job"):
            step(SAMPLE, "third", "- name: Build")
        twice = SAMPLE.replace("command: build", "command: build\n      - name: Build\n        run: x")
        with self.assertRaisesRegex(LookupError, "2 steps"):
            step(twice, "first", "- name: Build")

    def test_matrix_ignores_the_yaml_anchor(self):
        self.assertEqual(matrix(SAMPLE, "first"), "include:\n  - name: linux\n    os: ubuntu-24.04")


if __name__ == "__main__":
    unittest.main()
