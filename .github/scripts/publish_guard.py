#!/usr/bin/env python3
"""Decide whether release.yml's publish and crates jobs may still publish their build.

"Re-run failed jobs" keeps the gate's decision of an old run. Meanwhile a
newer push may have released the same version from its own commit, because a
version without a tag is released as it is (release_gate.py). Uploading the
old build then would replace the newer assets under a tag that names the
newer commit, and a later version would lose the "latest" spot and the updater
manifest to an older one.

    python3 .github/scripts/publish_guard.py --tag v1.2.3 --sha <release sha>

It fails when the tag already names a commit after this build's, and otherwise
prints ``newest=true`` or ``newest=false`` for GITHUB_OUTPUT: only the newest
version takes "latest" and the ``updater`` release. A run that finishes the
crates of a tagged release builds a descendant of the tag, which passes.

The crates job adds ``--crates``: a version on crates.io can never be replaced,
and a library version this run left half published belongs to the newer app
release, whose run publishes the crates still missing. So it also fails when a
higher app version has a tag.

The pure functions are unit-tested in ``test_publish_guard.py``.
"""
from __future__ import annotations

import argparse
import os
import subprocess
import sys

from release_gate import latest_tag, parse_version


def refusal(tag: str, sha: str, tagged: str | None, sha_is_ancestor: bool) -> str | None:
    """Why this build must not be published, or None."""
    if tagged is None or tagged == sha or not sha_is_ancestor:
        return None
    return (f"{tag} was already released from {tagged[:12]}, which is newer than this run's "
            f"{sha[:12]}; publishing would replace its assets with an older build")


def is_newest(tag: str, tags) -> bool:
    """Whether no higher version has a tag."""
    newest = latest_tag(tags)
    return newest is None or parse_version(tag[1:]) >= parse_version(newest[1:])


def _git(*args: str, check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], check=check, capture_output=True, text=True,
                          encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--tag", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--crates", action="store_true",
                        help="also refuse when a higher version was released")
    args = parser.parse_args(argv)

    # The checkout is from when the run started; the tags may be newer.
    _git("fetch", "--quiet", "--tags", "--force", "origin")
    tags = _git("tag", "-l", "v*").stdout.split()
    tagged = None
    ancestor = False
    if args.tag in tags:
        tagged = _git("rev-list", "-n", "1", args.tag).stdout.strip()
        ancestor = _git("merge-base", "--is-ancestor", args.sha, tagged,
                        check=False).returncode == 0
    problem = refusal(args.tag, args.sha, tagged, ancestor)
    newest = is_newest(args.tag, tags)
    if problem is None and args.crates and not newest:
        problem = (f"{latest_tag(tags)} was released after {args.tag}; its run publishes the "
                   "crates that are missing, from the newer commit")
    if problem:
        print(f"::error::{problem}")
        return 1
    line = f"newest={'true' if newest else 'false'}"
    print(line)
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            handle.write(line + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
