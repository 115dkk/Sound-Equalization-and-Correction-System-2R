"""Shared subprocess wrappers for trusted CI scripts."""
from __future__ import annotations

import subprocess


def run(*args: str, check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(
        list(args),
        check=check,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


def git(*args: str, runner=run) -> str:
    """The trimmed output of a git command, non-ASCII file names unescaped.

    By default git quotes and escapes such a name (``"docs/\\355..."``), and
    no path pattern of the callers matches it then.
    """
    return runner("git", "-c", "core.quotepath=off", *args).stdout.strip()
