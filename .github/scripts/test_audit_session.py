"""Tests for audit_session.sh with a stand-in claude (python -m unittest)."""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("audit_session.sh")
CURL = "#!/bin/sh\necho '{\"value\": \"token\"}'\n"


@unittest.skipIf(sys.platform == "win32", "the audit runs on Linux")
class AuditSessionTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.root = Path(self.dir.name)
        self.repo = self.root / "repo"
        self.repo.mkdir()
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.tool("curl", CURL)
        for args in (["init", "--quiet"],
                     ["-c", "user.name=t", "-c", "user.email=t@example.invalid",
                      "commit", "--quiet", "--allow-empty", "-m", "audited"]):
            subprocess.run(["git", *args], cwd=self.repo, check=True)

    def tool(self, name, text):
        path = self.bin / name
        path.write_text(text, encoding="utf-8")
        path.chmod(0o755)

    def run_session(self, claude):
        self.tool("claude", "#!/bin/sh\n" + claude)
        env = {**os.environ, "PATH": f"{self.bin}:{os.environ['PATH']}",
               "RUNNER_TEMP": str(self.root), "AUDIT_MODEL": "model",
               "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "request", "ACTIONS_ID_TOKEN_REQUEST_URL": "url",
               "ANTHROPIC_API_KEY": "would outrank federation"}
        return subprocess.run(["bash", str(SCRIPT), "REPORT.md", str(self.root / "session.md")],
                              cwd=self.repo, env=env, input="the prompt", text=True,
                              capture_output=True, timeout=30)

    def test_passes_the_prompt_and_neither_the_oidc_request_nor_a_key(self):
        done = self.run_session(
            'for a in "$@"; do last="$a"; done\n'
            'echo "$last|${ACTIONS_ID_TOKEN_REQUEST_TOKEN:-none}|${ANTHROPIC_API_KEY:-none}" > REPORT.md\n'
            'cat "$ANTHROPIC_IDENTITY_TOKEN_FILE" >> REPORT.md\n')
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertEqual((self.repo / "REPORT.md").read_text(), "the prompt|none|none\ntoken")

    def test_an_error_names_the_session_s_last_line(self):
        done = self.run_session("echo Credit balance is too low\nexit 1\n")
        self.assertEqual(done.returncode, 1)
        self.assertIn("exit code 1: Credit balance is too low", done.stdout)

    def test_a_session_that_leaves_the_old_report_fails(self):
        (self.repo / "REPORT.md").write_text("last month")
        done = self.run_session("echo done\n")
        self.assertEqual(done.returncode, 1)
        self.assertIn("left REPORT.md unchanged", done.stdout)

    def test_a_session_without_a_report_fails(self):
        done = self.run_session("echo done\n")
        self.assertEqual(done.returncode, 1)
        self.assertIn("did not produce REPORT.md", done.stdout)


if __name__ == "__main__":
    unittest.main()
