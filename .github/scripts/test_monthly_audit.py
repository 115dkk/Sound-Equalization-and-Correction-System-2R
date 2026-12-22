"""Runs the shell steps of monthly-audit.yml that decide what an audit reports.

They stay inside the workflow file because the audit sessions before them can
edit the checkout, so this test takes their text from there. ``gh`` is a
stand-in. python -m unittest, no dependencies.
"""
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

from test_workflow_contracts import WORKFLOWS, jobs, step

WORKFLOW = (WORKFLOWS / "monthly-audit.yml").read_text(encoding="utf-8")
# Keeps every issue and comment body under $RUNNER_TEMP/posted.
GH = """#!/bin/sh
case "$1 $2" in "issue create"|"issue comment") ;; *) exit 0 ;; esac
[ "$2" = create ] && echo https://github.com/o/r/issues/7
while [ $# -gt 1 ]; do
  [ "$1" = --body-file ] && cat "$2" >> "$RUNNER_TEMP/posted"
  shift
done
exit 0
"""


def script(name: str) -> str:
    text = step(WORKFLOW, "audit", f"- name: {name}")
    return textwrap.dedent(text.partition("run: |\n")[2])


@unittest.skipIf(sys.platform == "win32", "the audit runs on Linux")
class MonthlyAuditTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.temp = Path(folder.name)
        self.repo = self.temp / "repo"
        self.logs = self.temp / "audit"
        for path in (self.repo, self.logs, self.temp / "bin"):
            path.mkdir()
        gh = self.temp / "bin" / "gh"
        gh.write_text(GH, encoding="utf-8")
        gh.chmod(0o755)

    def run_step(self, name, **env):
        return subprocess.run(
            ["bash", "-e", "-c", script(name)], cwd=self.repo, text=True, capture_output=True, timeout=30,
            env={**os.environ, "PATH": f"{self.temp / 'bin'}:{os.environ['PATH']}",
                 "RUNNER_TEMP": str(self.temp), "GITHUB_REPOSITORY": "o/r", "GITHUB_RUN_ID": "4711",
                 "GITHUB_STEP_SUMMARY": str(self.temp / "summary"), "AUDIT_MODEL": "model",
                 "CHANGED": "3", "PLUGIN_REF": "plugin", "HEAD_SHA": "abc", **env})

    def issue(self, architecture, debt, session="tech-debt", log=None):
        (self.repo / "ARCHITECTURE_AUDIT.md").write_text("part one\n", encoding="utf-8")
        (self.repo / "TECH_DEBT_AUDIT.md").write_text("part two\n", encoding="utf-8")
        if log is not None:
            (self.logs / f"{session}-session.md").write_text(log, encoding="utf-8")
        done = self.run_step("Open the audit issue", ARCHITECTURE=architecture, DEBT=debt)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return (self.temp / "posted").read_text(encoding="utf-8")

    def test_a_complete_audit_reports_both_parts_and_no_failure(self):
        for architecture in ("success", "skipped"):
            posted = self.issue(architecture, "success", log="done\n")
            self.assertNotIn("끝나지 않았습니다", posted)
            self.assertIn("part one", posted)
            self.assertIn("part two", posted)
            self.assertIn("main에 커밋합니다", posted)

    def test_an_unfinished_second_part_is_offered_on_the_first(self):
        posted = self.issue("success", "failure", log="Working\nCredit balance is too low\n")
        head = posted[:posted.index("part one")]
        self.assertIn("2부(기술 부채)가 끝나지 않았습니다", head)
        self.assertIn("`Credit balance is too low`", head)
        self.assertIn("architecture_run=4711", head)
        # The file in the checkout is still the previous audit.
        self.assertNotIn("part two", posted)
        self.assertNotIn("main에 커밋합니다", posted)

    def test_an_unfinished_first_part_is_not_offered_as_a_base(self):
        posted = self.issue("failure", "skipped", "architecture", "Credit balance is too low\n")
        head = posted[:posted.index("part one")]
        self.assertIn("1부(아키텍처)가 끝나지 않았습니다", head)
        self.assertIn("`Credit balance is too low`", head)
        self.assertNotIn("architecture_run=", posted)
        self.assertNotIn("part two", posted)

    def test_a_session_ended_by_its_time_limit_left_no_last_line(self):
        self.assertIn("남긴 말 없이 끝났습니다", self.issue("success", "failure"))

    def test_the_second_session_starts_from_the_audited_commit(self):
        def git(*args):
            return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
                                  cwd=self.repo, check=True, capture_output=True, text=True).stdout.strip()
        git("init", "--quiet")
        (self.repo / ".gitignore").write_text("ARCHITECTURE_AUDIT.md\n", encoding="utf-8")
        (self.repo / "code.rs").write_text("audited", encoding="utf-8")
        git("add", "-A")
        git("commit", "--quiet", "-m", "audited")
        audited = git("rev-parse", "HEAD")
        (self.repo / "ARCHITECTURE_AUDIT.md").write_text("part one", encoding="utf-8")
        name = "Return to the audited commit"
        clean = self.run_step(name, AUDITED_SHA=audited)
        self.assertEqual((clean.returncode, clean.stdout), (0, ""), clean.stderr)

        (self.repo / "code.rs").write_text("fixed by the session", encoding="utf-8")
        git("commit", "--quiet", "-am", "the session's fix")
        (self.repo / "code.rs").write_text("edited", encoding="utf-8")
        (self.repo / "new_test.rs").touch()
        done = self.run_step(name, AUDITED_SHA=audited)
        self.assertEqual(done.returncode, 0, done.stderr)
        for discarded in ("::warning::", "the session's fix", "code.rs", "new_test.rs"):
            self.assertIn(discarded, done.stdout)
        self.assertEqual(git("rev-parse", "HEAD"), audited)
        self.assertEqual(git("status", "--porcelain"), "")
        self.assertEqual((self.repo / "ARCHITECTURE_AUDIT.md").read_text(encoding="utf-8"), "part one")

    def test_the_sessions_time_out_before_the_job_does(self):
        """A step's limit fails the step and the issue is still filed; the
        job's limit cancels everything after it."""
        job, *sessions = [int(minutes) for minutes in
                          re.findall(r"timeout-minutes: (\d+)", "\n".join(jobs(WORKFLOW)["audit"]))]
        self.assertEqual(len(sessions), 2)
        self.assertLessEqual(sum(sessions) + 15, job)


if __name__ == "__main__":
    unittest.main()
