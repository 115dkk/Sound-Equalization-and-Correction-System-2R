#!/usr/bin/env python3
"""Release gate of release.yml: decides whether a push to main publishes,
and with which version (docs/adr/0006).

Versions are plain semver tags ``v<major>.<minor>.<patch>``. While the major
version was 0 every release was a GitHub prerelease; from 1.0.0 on every
release is official. The gate never raises the major version: 1.0.0 was, and
2.0.0 will be, declared by hand in Cargo.toml.

Decision policy:

* the workspace version has no tag yet             -> release it as is
                                                      (first release, or a
                                                      manual bump)
* tagged, shipped files changed since that tag     -> bump, commit the bump to
                                                      main, release it
* tagged, nothing shipped changed                  -> do nothing
* tagged, nothing shipped changed, but the crates   -> release the tagged
  of that release have no ``api-v`` tag                version again as is; a
                                                      publishing that stopped
                                                      half way and needed a
                                                      fix on main finishes
* the triggering commit is no longer main's head    -> do nothing; the run of
                                                      the newer push releases
                                                      everything shipped since
                                                      the last tag, this commit
                                                      included

The last rule makes "Re-run all jobs" of an old run harmless (it never mints a
second version for the same change). A failed release is retried with
"Re-run failed jobs", which keeps the gate's decision. Once a newer push has
released that version, publish_guard.py refuses the old build in both jobs that
publish, installers and crates. If main moves while the gate pushes its bump,
the push is rejected and the gate releases nothing for the same reason, instead
of rebasing later commits into this release.

The crates.io crates (docs/adr/0016), the ``secs2r`` Python package
(docs/adr/0019) and the ``Secs2R`` NuGet package (docs/adr/0032) carry a shared
version, read from ``crates/secs-api/Cargo.toml`` and tagged ``api-v<version>``
once published. When the app releases, the same rules apply to them: an
untagged version is published as is, and packaged files changed since the tag
bump every published Rust crate and the binding crates (``BINDINGS``) together
(and their exact ``=`` requirements and lock entries) in the same bump commit.
release.yml publishes them after the installers built.

The bump is minor when a commit that touched shipped files has a ``feat``
subject (``feat:``, ``feat(scope):``, ``feat!:``) or says ``BREAKING CHANGE``,
and patch otherwise. A breaking change is a minor bump too: only a hand raises
the major version.

A file ships when it is a build input of the released app: ``SHIP`` patterns
minus ``NOT_SHIPPED`` and anything under one of the ``NOT_SHIPPED_DIRS``. The
upstream Python tree
(``src/``, ``tests/``, ``tools/``) is the oracle and never ships.

The pure functions are unit-tested in ``test_release_gate.py``; ``main`` wires
them to git and ``$GITHUB_OUTPUT``.
"""
from __future__ import annotations

import argparse
import fnmatch
import os
import re
import sys
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from _git import git as _shared_git  # noqa: E402
from _git import run as _run  # noqa: E402
from workspace_crates import (  # noqa: E402
    BINDINGS,
    publish_set as workspace_publish_set,
    version_set as workspace_version_set,
)


def _git(*args):
    return _shared_git(*args, quotepath=False, runner=_run)


SHIP = (
    "crates/*",
    "apps/*",
    "bindings/python/*",
    "bindings/dotnet/*",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "LICENSE",
    # Compiled into every build (secs-service reports it).
    "UPSTREAM.toml",
)
NOT_SHIPPED = (
    # Published crate READMEs are packaged, but API publication is tied to an
    # app release below; a README-only change waits for that release.
    "*.md",
    "crates/secs-policy/*",
    "crates/secs-oracle/*",
    # Test helpers of the engine; no app or package links them.
    "crates/secs-engine-testkit/*",
    "*.test.ts",
    "*.test.tsx",
    ".gitignore",
    # The screen gallery, its screen tour and their screenshot scripts:
    # `npm run build`, which Tauri runs, builds index.html alone (vite --mode
    # app), so none of these reach an installer (docs/DESIGN.md §7).
    "apps/secs2r/ui/gallery.html",
    "apps/secs2r/ui/src/gallery/*",
    "apps/secs2r/ui/scripts/*",
    # What only the gallery and the tests import: the specimens, their
    # fixtures and the mock service with its recorded answers.
    # test_release_gate.py follows the pages' imports to keep it so.
    "specimens.ts",
    "specimens.tsx",
    "fixtures.ts",
    "apps/secs2r/ui/src/ipc/mock.ts",
    "apps/secs2r/ui/src/ipc/recorded.ts",
    "apps/secs2r/ui/src/ipc/recorded/*",
    "apps/secs2r/ui/src/host/mockApi.ts",
    "apps/secs2r/ui/src/test/*",
    "*.snap",
    # Makes the icons next to it; the icons ship, the script does not.
    "apps/secs2r/icons/*.py",
)
NOT_SHIPPED_DIRS = ("tests", "examples", "benches", "fuzz", "node_modules")

TAG_RE = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
MINOR_SUBJECT_RE = re.compile(r"^(feat|minor)(\([^)]*\))?!?:")
BREAKING_RE = re.compile(r"^[a-z]+(\([^)]*\))?!:|BREAKING[ -]CHANGE", re.MULTILINE)

CARGO_TOML = Path("Cargo.toml")
CARGO_LOCK = Path("Cargo.lock")
# The fuzz workspace (fuzz/Cargo.toml) locks the same path crates.
FUZZ_LOCK = Path("fuzz/Cargo.lock")

# The crates.io crates (ADR 0016) share one version of their own, kept by the
# public crate's manifest and tagged api-vX.Y.Z when published. Files under
# these directories of a published crate are not in its package.
API_MANIFEST = Path("crates/secs-api/Cargo.toml")
# BINDINGS, imported from workspace_crates, names each binding crate's manifest
# and the directory whose files go into that package (the NuGet package also
# packs the C# library beside its crate).
API_NOT_PACKAGED_DIRS = ("tests", "examples", "benches")


@dataclass(frozen=True)
class Facts:
    trigger_head: str
    main_head: str
    app_tags: frozenset[str]
    workspace_version: str
    shipped_files: tuple[str, ...]
    shipped_messages: tuple[str, ...]
    api_version: str | None
    api_tags: frozenset[str]
    api_changed_files: tuple[str, ...]
    api_messages: tuple[str, ...]
    binding_versions: tuple[tuple[Path, str], ...]
    publish_set: dict[str, Path]
    version_set: dict[str, Path]
    github_ref: str


@dataclass(frozen=True)
class Plan:
    app_action: str
    app_version: str
    previous_tag: str | None
    api_action: str
    api_version: str | None
    bump_commit: bool
    api_bump: tuple[str, str, dict[str, Path]] | None
    stale: bool
    log_lines: tuple[str, ...]


class _PlanError(SystemExit):
    """A planning failure with the lines main had already printed before it."""

    def __init__(self, message: str, log_lines) -> None:
        super().__init__(message)
        self.log_lines = tuple(log_lines)


# ---------------------------------------------------------------------------
# Pure logic (unit-tested)
# ---------------------------------------------------------------------------
def _matches(path: str, patterns) -> bool:
    base = path.rsplit("/", 1)[-1]
    for pat in patterns:
        if pat.endswith("/*"):
            prefix = pat[:-2]
            if path == prefix or path.startswith(prefix + "/"):
                return True
        elif fnmatch.fnmatch(base, pat) or fnmatch.fnmatch(path, pat):
            return True
    return False


def ships(path: str) -> bool:
    if not path or not _matches(path, SHIP) or _matches(path, NOT_SHIPPED):
        return False
    return not any(part in NOT_SHIPPED_DIRS for part in path.split("/")[:-1])


def shipped_files(changed) -> list:
    return [f for f in changed if ships(f)]


def parse_version(v: str) -> tuple[int, int, int]:
    m = re.match(r"^(\d+)\.(\d+)\.(\d+)$", v.strip())
    if not m:
        raise ValueError(f"not a plain major.minor.patch version: {v!r}")
    return tuple(int(x) for x in m.groups())


def latest_tag(tags) -> str | None:
    """Highest plain ``vX.Y.Z`` tag; suffixed tags are ignored."""
    valid = [t for t in tags if TAG_RE.match(t)]
    return max(valid, key=lambda t: parse_version(t[1:])) if valid else None


def bump_kind(messages) -> str:
    """``minor`` or ``patch`` from the full messages of the shipped commits."""
    for msg in messages:
        subject = msg.strip().splitlines()[0] if msg.strip() else ""
        if MINOR_SUBJECT_RE.match(subject) or BREAKING_RE.search(msg):
            return "minor"
    return "patch"


def bumped(version: str, kind: str) -> str:
    major, minor, patch = parse_version(version)
    if kind == "minor":
        return f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch + 1}"


def decide(version: str, tags, shipped: list, messages):
    """Return ``(action, version)``: action is ``release``, ``bump`` or ``none``."""
    if f"v{version}" not in tags:
        return "release", version
    if not shipped:
        return "none", version
    candidate = bumped(version, bump_kind(messages))
    while f"v{candidate}" in tags:
        candidate = bumped(candidate, "patch")
    return "bump", candidate


def resumes_api(action: str, version: str, tags, api_version: str, api_tags) -> bool:
    """Whether a push that releases nothing must still finish the tagged
    release: its crates never got their ``api-v`` tag, so their publishing
    stopped half way. ``action`` is ``none`` here only when nothing shipped
    changed since the tag, so the installers built again are the same."""
    return (action == "none" and f"v{version}" in tags
            and f"api-v{api_version}" not in api_tags)


def is_stale(head: str, main_head: str) -> bool:
    """A trigger is stale when main has moved past it (or was rewritten)."""
    return bool(main_head) and head != main_head


def is_prerelease(version: str) -> bool:
    return parse_version(version)[0] == 0


def workspace_version(cargo_toml: str) -> str:
    """``[workspace.package].version`` of the root Cargo.toml."""
    section = None
    for line in cargo_toml.splitlines():
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            section = header.group(1).strip()
            continue
        m = re.match(r'^\s*version\s*=\s*"([^"]+)"', line)
        if m and section == "workspace.package":
            return m.group(1)
    raise ValueError("no [workspace.package] version in Cargo.toml")


def set_workspace_version(cargo_toml: str, new: str) -> str:
    lines = cargo_toml.splitlines(keepends=True)
    section = None
    for i, line in enumerate(lines):
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            section = header.group(1).strip()
            continue
        if section == "workspace.package" and re.match(r'^\s*version\s*=\s*"', line):
            lines[i] = re.sub(r'"[^"]+"', f'"{new}"', line, count=1)
            return "".join(lines)
    raise ValueError("no [workspace.package] version in Cargo.toml")


def _package_lines(manifest: str):
    """(index, line) of the lines in a manifest's [package] table."""
    section = None
    for i, line in enumerate(manifest.splitlines(keepends=True)):
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            section = header.group(1).strip()
            continue
        if section == "package":
            yield i, line


def package_field(manifest: str, field: str) -> str:
    """A literal string field (``name``, ``version``) of [package]."""
    for _, line in _package_lines(manifest):
        m = re.match(rf'^\s*{field}\s*=\s*"([^"]+)"', line)
        if m:
            return m.group(1)
    raise ValueError(f"no literal [package] {field}")


def set_package_version(manifest: str, new: str) -> str:
    lines = manifest.splitlines(keepends=True)
    for i, line in _package_lines(manifest):
        if re.match(r'^\s*version\s*=\s*"', line):
            lines[i] = re.sub(r'"[^"]+"', f'"{new}"', line, count=1)
            return "".join(lines)
    raise ValueError("no literal [package] version")


def dependency_package(line: str):
    """The package a one-line dependency entry points at: its ``package`` key
    when it renames the crate, else its own key; None for other lines.

    A version string alone says nothing about whose version it is: a
    third-party crate pinned with ``=`` can share the API's version number
    (``libloading = "=0.9.0"`` beside API 0.9.0), so every rewrite of exact
    requirements goes by the package name."""
    key = re.match(r"^\s*([A-Za-z0-9_-]+)\s*=", line)
    if not key:
        return None
    renamed = re.search(r'\bpackage\s*=\s*"([^"]+)"', line)
    return renamed.group(1) if renamed else key.group(1)


def set_exact_requirements(cargo_toml: str, names, old: str, new: str) -> str:
    """Move the ``=old`` requirements of the named crates in
    [workspace.dependencies] to ``=new``; other lines stay as they are."""
    lines = cargo_toml.splitlines(keepends=True)
    section = None
    for i, line in enumerate(lines):
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            section = header.group(1).strip()
            continue
        if section == "workspace.dependencies" and dependency_package(line) in names:
            lines[i] = line.replace(f'"={old}"', f'"={new}"')
    return "".join(lines)


def set_dependency_versions(manifest: str, names, old: str, new: str) -> str:
    """Move the named crates' exact requirements in one package's
    [dependencies] table."""
    lines = manifest.splitlines(keepends=True)
    section = None
    for i, line in enumerate(lines):
        header = re.match(r"^\s*\[([^\]]+)\]\s*$", line)
        if header:
            section = header.group(1).strip()
            continue
        if section == "dependencies" and dependency_package(line) in names:
            lines[i] = line.replace(f'"={old}"', f'"={new}"')
    return "".join(lines)


def api_files(changed, crate_dirs) -> list:
    """Changed files that are in a published crate's package."""
    out = []
    for path in changed:
        for crate in crate_dirs:
            if path.startswith(crate + "/"):
                inside = path[len(crate) + 1:].split("/")[:-1]
                if not any(part in API_NOT_PACKAGED_DIRS for part in inside):
                    out.append(path)
                break
    return out


def api_decide(version: str, tags, changed: list, messages):
    """``(action, version)`` for the crates.io crates: ``publish`` a version
    that has no ``api-v`` tag yet (the first release, or a publish that
    stopped half way), ``bump`` when packaged files changed since the tag,
    else ``none``. The bump follows ``bump_kind``; before 1.0 a minor bump is
    the one that may break callers."""
    if f"api-v{version}" not in tags:
        return "publish", version
    if not changed:
        return "none", version
    candidate = bumped(version, bump_kind(messages))
    while f"api-v{candidate}" in tags:
        candidate = bumped(candidate, "patch")
    return "bump", candidate


def plan(facts: Facts) -> Plan:
    """Decide what the release gate will do without reading or writing."""
    current_tag = f"v{facts.workspace_version}"
    previous = latest_tag(facts.app_tags)
    app_action, app_version = decide(
        facts.workspace_version,
        facts.app_tags,
        list(facts.shipped_files),
        facts.shipped_messages,
    )
    stale = is_stale(facts.trigger_head, facts.main_head)
    lines = []
    if stale:
        lines.append(
            f"main is at {facts.main_head[:12]}, past this trigger; "
            "its run releases instead"
        )
        app_action, app_version = "none", facts.workspace_version
    lines.extend((
        f"head={facts.trigger_head[:12]} version={facts.workspace_version} "
        f"tagged={current_tag in facts.app_tags} previous={previous}",
        f"shipped changes: {list(facts.shipped_files[:20])}",
        f"decision: {app_action} {app_version}",
    ))

    # The crates.io crates publish only with an app release. Most packaged
    # files ship in the app too; packaged README files wait for that release.
    api_action = "none"
    api_version = facts.api_version
    api_bump = None
    if api_version is not None:
        for binding, binding_version in facts.binding_versions:
            if binding_version != api_version:
                raise _PlanError(
                    f"{binding} version {binding_version} does not match API {api_version}",
                    lines,
                )
        if not stale and resumes_api(
            app_action,
            facts.workspace_version,
            facts.app_tags,
            api_version,
            facts.api_tags,
        ):
            # The update check and the notes compare with the release before
            # this one, as the run that tagged it did.
            app_action = "release"
            previous = latest_tag(facts.app_tags - {current_tag})
            lines.append(
                f"api-v{api_version} is not tagged; releasing "
                f"v{facts.workspace_version} again to finish its publishing "
                f"(previous={previous})"
            )
        if app_action != "none":
            api_action, api_version = api_decide(
                api_version,
                facts.api_tags,
                list(facts.api_changed_files),
                facts.api_messages,
            )
            lines.append(
                f"public API: {api_action} {api_version} "
                f"(changed: {list(facts.api_changed_files[:20])})"
            )
            if api_action == "bump":
                api_bump = (
                    facts.api_version,
                    api_version,
                    facts.version_set,
                )

    bump_commit = app_action == "bump" or api_action == "bump"
    if bump_commit and facts.github_ref != "refs/heads/main":
        raise _PlanError("a bump commits to main; run on main", lines)

    return Plan(
        app_action=app_action,
        app_version=app_version,
        previous_tag=previous,
        api_action=api_action,
        api_version=api_version,
        bump_commit=bump_commit,
        api_bump=api_bump,
        stale=stale,
        log_lines=tuple(lines),
    )


def set_lock_versions(lock: str, old: str, new: str) -> str:
    """Rewrite ``old`` to ``new`` for the workspace packages of a Cargo.lock.

    Registry and git packages carry a ``source`` line right after ``version``;
    workspace members do not, so a dependency that happens to share the
    version is left alone.
    """
    pattern = re.compile(
        r'(?m)^(\[\[package\]\]\r?\nname = "[^"]+"\r?\nversion = ")'
        + re.escape(old) + r'("\r?\n)(?!source = )'
    )
    new_lock, n = pattern.subn(lambda m: m.group(1) + new + m.group(2), lock)
    if n == 0:
        raise ValueError(f"no workspace package at {old} in Cargo.lock")
    return new_lock


def workspace_packages(lock: str, version: str) -> set[str]:
    """Names of the workspace packages of a Cargo.lock at ``version``."""
    return set(re.findall(
        r'(?m)^\[\[package\]\]\r?\nname = "([^"]+)"\r?\nversion = "'
        + re.escape(version) + r'"\r?\n(?!source = )',
        lock,
    ))


def set_member_versions(lock: str, names: set[str], new: str) -> str:
    """Set ``new`` for the named path packages of another Cargo.lock.

    The fuzz workspace locks the path crates it fuzzes. Its lock was left at
    an older version by earlier bumps, so the version it holds is replaced
    whatever it is; its own package and registry packages stay as they are
    (audit #92 TD-60).
    """
    pattern = re.compile(
        r'(?m)^(\[\[package\]\]\r?\nname = "([^"]+)"\r?\nversion = ")[^"]*("\r?\n)(?!source = )'
    )
    return pattern.sub(
        lambda m: m.group(1) + new + m.group(3) if m.group(2) in names else m.group(0),
        lock,
    )


def _read(path: Path) -> str:
    with open(path, encoding="utf-8", newline="") as fh:
        return fh.read()


def _write(path: Path, text: str) -> None:
    with open(path, "w", encoding="utf-8", newline="") as fh:
        fh.write(text)


def bump_commit_message(new: str, api: str | None = None) -> str:
    """Message of the bump commit. The bump is pushed with the release deploy
    key, which starts push workflows (the workflow token did not), so the body
    carries ``[skip ci]``: the bump commit starts neither release.yml nor
    ci.yml, and the release it belongs to is built by the run that made it.
    ``api`` is the crates.io version the same commit moves to, if any."""
    body = f"api v{api}\n\n[skip ci]" if api else "[skip ci]"
    return f"chore(release): v{new}\n\n{body}"


def fetch_remote_main(*, tags: bool = False) -> str:
    """Fetch main into its remote-tracking ref and return that named ref."""
    args = ["git", "fetch"]
    if tags:
        args.extend(["--tags", "--force"])
    args.extend(["--quiet", "origin", "main:refs/remotes/origin/main"])
    fetched = _run(*args, check=False)
    if fetched.returncode != 0:
        print(fetched.stderr, file=sys.stderr, end="")
        raise SystemExit("git fetch failed")
    return _git("rev-parse", "origin/main")


def gather() -> Facts:
    """Read the repository and environment facts used by :func:`plan`."""
    trigger_head = os.environ.get("GITHUB_SHA") or _git("rev-parse", "HEAD")
    main_head = fetch_remote_main(tags=True)
    app_tags = frozenset(_git("tag", "-l", "v*").splitlines())
    version = workspace_version(_read(CARGO_TOML))
    current_tag = f"v{version}"

    shipped = []
    shipped_messages = []
    if current_tag in app_tags:
        # --no-renames: a shipped file moved out of a shipped path must count.
        shipped = shipped_files(
            _git(
                "diff", "--no-renames", "--name-only", current_tag, trigger_head
            ).splitlines()
        )
        if shipped:
            log = _git(
                "log",
                "--no-merges",
                "--format=%B%x00",
                f"{current_tag}..{trigger_head}",
                "--",
                *shipped,
            )
            shipped_messages = [message for message in log.split("\x00") if message.strip()]

    api_version = None
    api_tags = frozenset()
    api_changed = []
    api_messages = []
    binding_versions = []
    api_manifests = {}
    version_manifests = {}
    if API_MANIFEST.exists():
        api_version = package_field(_read(API_MANIFEST), "version")
        root = Path.cwd()
        api_manifests = workspace_publish_set(root)
        version_manifests = workspace_version_set(root)
        package_dirs = [
            manifest.parent.relative_to(root).as_posix()
            for manifest in api_manifests.values()
        ]
        for binding, package_dir in BINDINGS:
            if not binding.exists():
                continue
            binding_version = package_field(_read(binding), "version")
            binding_versions.append((binding, binding_version))
            package_dirs.append(package_dir)
        api_tags = frozenset(_git("tag", "-l", "api-v*").splitlines())
        current_api_tag = f"api-v{api_version}"
        if current_api_tag in api_tags:
            api_changed = api_files(
                _git(
                    "diff",
                    "--no-renames",
                    "--name-only",
                    current_api_tag,
                    trigger_head,
                ).splitlines(),
                package_dirs,
            )
            if api_changed:
                log = _git(
                    "log",
                    "--no-merges",
                    "--format=%B%x00",
                    f"{current_api_tag}..{trigger_head}",
                    "--",
                    *api_changed,
                )
                api_messages = [
                    message for message in log.split("\x00") if message.strip()
                ]

    return Facts(
        trigger_head=trigger_head,
        main_head=main_head,
        app_tags=app_tags,
        workspace_version=version,
        shipped_files=tuple(shipped),
        shipped_messages=tuple(shipped_messages),
        api_version=api_version,
        api_tags=api_tags,
        api_changed_files=tuple(api_changed),
        api_messages=tuple(api_messages),
        binding_versions=tuple(binding_versions),
        publish_set=api_manifests,
        version_set=version_manifests,
        github_ref=os.environ.get("GITHUB_REF", "refs/heads/main"),
    )


def _commit_bump(old: str, new: str, started_head: str,
                 api: tuple[str, str, dict[str, Path]] | None = None) -> str | None:
    """Commit the bump and push it to main; None when main moved meanwhile.

    ``old == new`` leaves the app version alone. ``api`` is ``(old, new,
    {name: manifest})`` of the crates.io crates when they move too."""
    staged = [str(CARGO_TOML), str(CARGO_LOCK)]
    cargo_toml = _read(CARGO_TOML)
    lock = _read(CARGO_LOCK)
    fuzz_lock = _read(FUZZ_LOCK) if FUZZ_LOCK.exists() else None
    if old != new:
        cargo_toml = set_workspace_version(cargo_toml, new)
        members = workspace_packages(lock, old)
        lock = set_lock_versions(lock, old, new)
        if fuzz_lock is not None:
            fuzz_lock = set_member_versions(fuzz_lock, members, new)
    if api is not None:
        api_old, api_new, manifests = api
        for manifest in manifests.values():
            updated = set_package_version(_read(manifest), api_new)
            updated = set_dependency_versions(updated, set(manifests), api_old, api_new)
            _write(manifest, updated)
            staged.append(str(manifest))
        cargo_toml = set_exact_requirements(cargo_toml, set(manifests), api_old, api_new)
        lock = set_member_versions(lock, set(manifests), api_new)
        if fuzz_lock is not None:
            fuzz_lock = set_member_versions(fuzz_lock, set(manifests), api_new)
    _write(CARGO_TOML, cargo_toml)
    _write(CARGO_LOCK, lock)
    if fuzz_lock is not None:
        _write(FUZZ_LOCK, fuzz_lock)
        staged.append(str(FUZZ_LOCK))
    _run("git", "config", "user.name", "github-actions[bot]")
    _run("git", "config", "user.email",
         "41898282+github-actions[bot]@users.noreply.github.com")
    _run("git", "add", *staged)
    _run("git", "commit", "-m", bump_commit_message(new, api[1] if api else None))
    # The push goes over SSH with the release deploy key (the gate's checkout),
    # which the default branch's "Required checks" ruleset lets through; the
    # bump commit has no checks of its own. A rejected push is tolerated only
    # when a newer main commit explains it; authentication and network failures
    # must fail the release instead of becoming a successful no-op.
    push = _run("git", "push", "origin", "HEAD:main", check=False)
    if push.returncode == 0:
        return _git("rev-parse", "HEAD")
    main_head = fetch_remote_main()
    if is_stale(started_head, main_head):
        print(f"::warning::bump push rejected; main moved during the gate\n{push.stderr}")
        return None
    print(push.stderr, file=sys.stderr, end="")
    raise SystemExit("bump push failed while main was unchanged")


def execute(plan: Plan, facts: Facts) -> dict[str, str]:
    """Perform a planned bump, print its log, and return workflow outputs."""
    for line in plan.log_lines:
        print(line)

    app_action = plan.app_action
    app_version = plan.app_version
    api_action = plan.api_action
    api_version = plan.api_version
    release_sha = facts.trigger_head
    if plan.bump_commit:
        bumped_sha = _commit_bump(
            facts.workspace_version,
            app_version,
            facts.trigger_head,
            plan.api_bump,
        )
        if bumped_sha is None:
            app_action = "none"
            app_version = facts.workspace_version
            api_action = "none"
        else:
            release_sha = bumped_sha
            print(f"bumped to v{app_version}; release_sha={release_sha}")

    return {
        "should_release": "false" if app_action == "none" else "true",
        "version": app_version,
        "tag": f"v{app_version}",
        "prerelease": "true" if is_prerelease(app_version) else "false",
        "previous_tag": plan.previous_tag or "",
        "release_sha": release_sha,
        "api_publish": (
            "true" if app_action != "none" and api_action != "none" else "false"
        ),
        "api_version": api_version or "",
        "api_tag": "api-v" + api_version if api_version else "",
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.parse_args(argv)

    facts = gather()
    try:
        release_plan = plan(facts)
    except _PlanError as error:
        for line in error.log_lines:
            print(line)
        raise
    outputs = execute(release_plan, facts)
    payload = "".join(f"{key}={value}\n" for key, value in outputs.items())
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a", encoding="utf-8") as fh:
            fh.write(payload)
    print(payload, end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
