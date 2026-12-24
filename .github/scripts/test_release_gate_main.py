"""End-to-end tests for release_gate.main (python -m unittest, no network)."""
from __future__ import annotations

import contextlib
import io
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import release_gate as g


APP_VERSION = "0.10.0"
API_VERSION = "0.2.0"
API_PACKAGE = "sound-equalization-and-correction-system-rust-api"
OUTPUT_KEYS = {
    "should_release",
    "version",
    "tag",
    "prerelease",
    "previous_tag",
    "release_sha",
    "api_publish",
    "api_version",
    "api_tag",
}


class ReleaseGateMainTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.origin = self.root / "origin.git"
        self.clone = self.root / "clone"
        self.output = self.root / "github-output.txt"

        self.git("init", "--bare", "--initial-branch=main", str(self.origin), cwd=self.root)
        self.git("clone", str(self.origin), str(self.clone), cwd=self.root)
        self.git("config", "user.name", "Release Gate Test", cwd=self.clone)
        self.git("config", "user.email", "release-gate@example.invalid", cwd=self.clone)
        self.git("config", "core.autocrlf", "false", cwd=self.clone)
        self.git("config", "commit.gpgsign", "false", cwd=self.clone)
        self.write_fixture()
        self.git("add", ".", cwd=self.clone)
        self.git("commit", "-m", "chore: initial fixture", cwd=self.clone)
        self.git("push", "-u", "origin", "main", cwd=self.clone)
        self.initial_sha = self.head()

    def tearDown(self):
        root = self.root
        self.temporary.cleanup()
        self.assertFalse(root.exists())

    @staticmethod
    def git(*args, cwd, check=True):
        return subprocess.run(
            ["git", *args],
            cwd=cwd,
            check=check,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        ).stdout.strip()

    def write(self, relative, text):
        path = self.clone / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def write_fixture(self):
        self.write(
            "Cargo.toml",
            f"""[workspace]
members = ["apps/*", "bindings/python", "bindings/dotnet/native", "crates/*"]
resolver = "2"

[workspace.package]
version = "{APP_VERSION}"
edition = "2024"

[workspace.dependencies]
{API_PACKAGE} = {{ path = "crates/secs-api", version = "={API_VERSION}" }}
secs-core = {{ path = "crates/secs-core", version = "={API_VERSION}" }}
""",
        )
        self.write(
            "Cargo.lock",
            f"""version = 4

[[package]]
name = "{API_PACKAGE}"
version = "{API_VERSION}"

[[package]]
name = "secs-core"
version = "{API_VERSION}"
dependencies = [
 "{API_PACKAGE}",
]

[[package]]
name = "secs-dotnet-sys"
version = "{API_VERSION}"
dependencies = [
 "{API_PACKAGE}",
 "secs-core",
]

[[package]]
name = "secs-private"
version = "{APP_VERSION}"

[[package]]
name = "secs-py"
version = "{API_VERSION}"
dependencies = [
 "{API_PACKAGE}",
 "secs-core",
]

[[package]]
name = "secs2r-app"
version = "{APP_VERSION}"

[[package]]
name = "unrelated-registry-package"
version = "{API_VERSION}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"
""",
        )
        self.write(
            "crates/secs-api/Cargo.toml",
            f"""[package]
name = "{API_PACKAGE}"
version = "{API_VERSION}"
edition = "2024"
""",
        )
        self.write("crates/secs-api/src/lib.rs", "pub fn api() {}\n")
        self.write(
            "crates/secs-core/Cargo.toml",
            f"""[package]
name = "secs-core"
version = "{API_VERSION}"
edition = "2024"

[dependencies]
secs-api = {{ package = "{API_PACKAGE}", path = "../secs-api", version = "={API_VERSION}" }}
""",
        )
        self.write("crates/secs-core/src/lib.rs", "pub fn core() {}\n")
        self.write(
            "crates/secs-private/Cargo.toml",
            """[package]
name = "secs-private"
version.workspace = true
publish = false
edition.workspace = true
""",
        )
        self.write("crates/secs-private/src/lib.rs", "pub fn private() {}\n")
        self.write(
            "bindings/python/Cargo.toml",
            f"""[package]
name = "secs-py"
version = "{API_VERSION}"
publish = false
edition = "2024"

[dependencies]
secs-api = {{ package = "{API_PACKAGE}", path = "../../crates/secs-api", version = "={API_VERSION}" }}
secs-core = {{ path = "../../crates/secs-core", version = "={API_VERSION}" }}
""",
        )
        self.write("bindings/python/src/lib.rs", "pub fn python() {}\n")
        self.write(
            "bindings/dotnet/native/Cargo.toml",
            f"""[package]
name = "secs-dotnet-sys"
version = "{API_VERSION}"
publish = false
edition = "2024"

[dependencies]
secs-api = {{ package = "{API_PACKAGE}", path = "../../../crates/secs-api", version = "={API_VERSION}" }}
secs-core = {{ path = "../../../crates/secs-core", version = "={API_VERSION}" }}
""",
        )
        self.write("bindings/dotnet/native/src/lib.rs", "pub fn dotnet() {}\n")
        self.write(
            "apps/secs2r/Cargo.toml",
            """[package]
name = "secs2r-app"
version.workspace = true
publish = false
edition.workspace = true
""",
        )
        self.write("apps/secs2r/src/main.rs", "fn main() {}\n")
        self.write("docs/x.md", "fixture documentation\n")

    def head(self):
        return self.git("rev-parse", "HEAD", cwd=self.clone)

    def origin_main(self):
        return self.git(
            "--git-dir", str(self.origin), "rev-parse", "refs/heads/main", cwd=self.root
        )

    def commit_count(self):
        return int(self.git("rev-list", "--count", "HEAD", cwd=self.clone))

    def message(self, revision="HEAD"):
        return self.git("show", "-s", "--format=%B", revision, cwd=self.clone)

    def tag(self, name):
        self.git("tag", name, cwd=self.clone)
        self.git("push", "origin", f"refs/tags/{name}", cwd=self.clone)

    def tag_current_versions(self, *, app=True, api=True):
        if app:
            self.tag(f"v{APP_VERSION}")
        if api:
            self.tag(f"api-v{API_VERSION}")

    def commit_change(self, relative, message, *, push=True, replacement=None):
        path = self.clone / relative
        if replacement is None:
            with path.open("a", encoding="utf-8", newline="\n") as handle:
                handle.write(f"change for {message}\n")
        else:
            path.write_text(replacement, encoding="utf-8", newline="\n")
        self.git("add", relative, cwd=self.clone)
        self.git("commit", "-m", message, cwd=self.clone)
        sha = self.head()
        if push:
            self.git("push", "origin", "HEAD:main", cwd=self.clone)
        return sha

    def install_hook(self, body):
        hook = self.origin / "hooks" / "pre-receive"
        hook.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8", newline="\n")
        hook.chmod(0o755)

    def invoke(self, argv=(), *, sha=None, ref="refs/heads/main"):
        self.output.write_text("", encoding="utf-8")
        stdout = io.StringIO()
        stderr = io.StringIO()
        env = {
            "GITHUB_SHA": sha or self.head(),
            "GITHUB_REF": ref,
            "GITHUB_OUTPUT": str(self.output),
        }
        try:
            with (
                contextlib.chdir(self.clone),
                mock.patch.dict(os.environ, env),
                contextlib.redirect_stdout(stdout),
                contextlib.redirect_stderr(stderr),
            ):
                result = g.main(list(argv))
        finally:
            self.captured_stdout = stdout.getvalue()
            self.captured_stderr = stderr.getvalue()
        self.assertEqual(result, 0)
        return self.parse_outputs()

    def parse_outputs(self):
        payload = self.output.read_text(encoding="utf-8")
        outputs = {}
        for line in payload.splitlines():
            key, separator, value = line.partition("=")
            self.assertEqual(separator, "=", line)
            self.assertNotIn(key, outputs)
            outputs[key] = value
        self.assertEqual(set(outputs), OUTPUT_KEYS)
        return outputs

    def assert_no_outputs(self):
        self.assertEqual(self.output.read_text(encoding="utf-8"), "")

    def expected_outputs(
        self,
        *,
        should_release,
        version,
        previous_tag,
        release_sha,
        api_publish=False,
        api_version=API_VERSION,
    ):
        return {
            "should_release": "true" if should_release else "false",
            "version": version,
            "tag": f"v{version}",
            "prerelease": "true" if version.startswith("0.") else "false",
            "previous_tag": previous_tag,
            "release_sha": release_sha,
            "api_publish": "true" if api_publish else "false",
            "api_version": api_version,
            "api_tag": f"api-v{api_version}",
        }

    def manifest(self, relative):
        return (self.clone / relative).read_text(encoding="utf-8")

    def lock_versions(self):
        lock = self.manifest("Cargo.lock")
        return dict(
            re.findall(
                r'(?m)^\[\[package\]\]\r?\nname = "([^"]+)"\r?\nversion = "([^"]+)"',
                lock,
            )
        )

    def assert_versions(
        self,
        app_version,
        api_version,
        *,
        python_version=None,
        dotnet_version=None,
        lock_api_version=None,
    ):
        python_version = python_version or api_version
        dotnet_version = dotnet_version or api_version
        lock_api_version = lock_api_version or api_version

        root = self.manifest("Cargo.toml")
        core = self.manifest("crates/secs-core/Cargo.toml")
        python = self.manifest("bindings/python/Cargo.toml")
        dotnet = self.manifest("bindings/dotnet/native/Cargo.toml")
        private = self.manifest("crates/secs-private/Cargo.toml")

        self.assertEqual(g.workspace_version(root), app_version)
        self.assertEqual(
            g.package_field(self.manifest("crates/secs-api/Cargo.toml"), "version"),
            api_version,
        )
        self.assertEqual(g.package_field(core, "version"), api_version)
        self.assertEqual(g.package_field(python, "version"), python_version)
        self.assertEqual(g.package_field(dotnet, "version"), dotnet_version)
        self.assertIn("version.workspace = true", private)
        self.assertIn("publish = false", private)

        self.assertIn(
            f'{API_PACKAGE} = {{ path = "crates/secs-api", version = "={api_version}" }}',
            root,
        )
        self.assertIn(
            f'secs-core = {{ path = "crates/secs-core", version = "={api_version}" }}',
            root,
        )
        self.assertIn(
            f'package = "{API_PACKAGE}", path = "../secs-api", version = "={api_version}"',
            core,
        )
        for manifest in (python, dotnet):
            self.assertIn(f'package = "{API_PACKAGE}"', manifest)
            self.assertIn(f'version = "={api_version}"', manifest)
            self.assertEqual(manifest.count(f'version = "={api_version}"'), 2)

        lock = self.lock_versions()
        for package in (API_PACKAGE, "secs-core", "secs-dotnet-sys", "secs-py"):
            self.assertEqual(lock[package], lock_api_version, package)
        for package in ("secs-private", "secs2r-app"):
            self.assertEqual(lock[package], app_version, package)
        self.assertEqual(lock["unrelated-registry-package"], API_VERSION)

    def assert_bump_message(self, version, api_version=None):
        expected = f"chore(release): v{version}\n\n"
        if api_version is not None:
            expected += f"api v{api_version}\n\n"
        expected += "[skip ci]"
        self.assertEqual(self.message(), expected)

    def test_untagged_workspace_version_releases_without_a_commit(self):
        self.tag_current_versions(app=False, api=True)
        before_head = self.head()
        before_count = self.commit_count()

        outputs = self.invoke()

        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version=APP_VERSION,
                previous_tag="",
                release_sha=before_head,
            ),
        )
        self.assertEqual(self.head(), before_head)
        self.assertEqual(self.origin_main(), before_head)
        self.assertEqual(self.commit_count(), before_count)
        self.assertEqual(self.message(), "chore: initial fixture")
        self.assert_versions(APP_VERSION, API_VERSION)

    def test_hand_set_first_official_version_is_released_and_not_a_prerelease(self):
        self.tag_current_versions()
        self.commit_change("crates/secs-core/src/lib.rs", "fix: change a published crate")
        self.commit_change(
            "Cargo.toml",
            "feat: first official release",
            replacement=g.set_workspace_version(self.manifest("Cargo.toml"), "1.0.0"),
        )
        hand_set = self.commit_change(
            "Cargo.lock",
            "chore: match the lock file",
            replacement=g.set_member_versions(
                self.manifest("Cargo.lock"), {"secs-private", "secs2r-app"}, "1.0.0"
            ),
        )
        before_count = self.commit_count()

        outputs = self.invoke()

        # The app keeps the version set by hand; the changed crate still moves
        # the library version, in a commit of its own.
        self.assertNotEqual(self.head(), hand_set)
        self.assertEqual(self.commit_count(), before_count + 1)
        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version="1.0.0",
                previous_tag=f"v{APP_VERSION}",
                release_sha=self.head(),
                api_publish=True,
                api_version="0.2.1",
            ),
        )
        self.assertEqual(self.origin_main(), self.head())
        self.assert_versions("1.0.0", "0.2.1")

    def test_docs_only_change_after_tag_releases_nothing(self):
        self.tag_current_versions()
        changed = self.commit_change("docs/x.md", "docs: update fixture notes")
        before_count = self.commit_count()

        outputs = self.invoke()

        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=False,
                version=APP_VERSION,
                previous_tag=f"v{APP_VERSION}",
                release_sha=changed,
            ),
        )
        self.assertEqual(self.head(), changed)
        self.assertEqual(self.origin_main(), changed)
        self.assertEqual(self.commit_count(), before_count)
        self.assertEqual(self.message(), "docs: update fixture notes")
        self.assert_versions(APP_VERSION, API_VERSION)

    def test_fix_to_shipped_app_file_pushes_patch_bump_without_api_publish(self):
        self.tag_current_versions()
        trigger = self.commit_change("apps/secs2r/src/main.rs", "fix: repair app")
        before_count = self.commit_count()

        outputs = self.invoke()
        bump = self.head()

        self.assertNotEqual(bump, trigger)
        self.assertEqual(self.origin_main(), bump)
        self.assertEqual(self.commit_count(), before_count + 1)
        self.assert_bump_message("0.10.1")
        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version="0.10.1",
                previous_tag=f"v{APP_VERSION}",
                release_sha=bump,
            ),
        )
        self.assert_versions("0.10.1", API_VERSION)

    def test_a_shipped_file_with_a_non_ascii_name_releases(self):
        self.tag_current_versions()
        self.commit_change("apps/secs2r/src/音.txt", "feat: add an app file")

        outputs = self.invoke()

        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version="0.11.0",
                previous_tag=f"v{APP_VERSION}",
                release_sha=self.head(),
            ),
        )

    def test_feat_to_shipped_app_file_pushes_minor_bump(self):
        self.tag_current_versions()
        trigger = self.commit_change("apps/secs2r/src/main.rs", "feat: add app behavior")
        before_count = self.commit_count()

        outputs = self.invoke()
        bump = self.head()

        self.assertNotEqual(bump, trigger)
        self.assertEqual(self.origin_main(), bump)
        self.assertEqual(self.commit_count(), before_count + 1)
        self.assert_bump_message("0.11.0")
        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version="0.11.0",
                previous_tag=f"v{APP_VERSION}",
                release_sha=bump,
            ),
        )
        self.assert_versions("0.11.0", API_VERSION)

    def test_api_change_bumps_app_published_crates_bindings_requirements_and_lock(self):
        self.tag_current_versions()
        trigger = self.commit_change("crates/secs-api/src/lib.rs", "fix: repair public API")
        before_count = self.commit_count()

        outputs = self.invoke()
        bump = self.head()

        self.assertNotEqual(bump, trigger)
        self.assertEqual(self.origin_main(), bump)
        self.assertEqual(self.commit_count(), before_count + 1)
        self.assert_bump_message("0.10.1", "0.2.1")
        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version="0.10.1",
                previous_tag=f"v{APP_VERSION}",
                release_sha=bump,
                api_publish=True,
                api_version="0.2.1",
            ),
        )
        self.assert_versions("0.10.1", "0.2.1")

    def test_stale_trigger_releases_nothing_when_origin_main_has_newer_commit(self):
        self.tag_current_versions()
        trigger = self.commit_change("apps/secs2r/src/main.rs", "fix: trigger old run")
        newer = self.commit_change("docs/x.md", "docs: newer main commit")
        before_count = self.commit_count()

        outputs = self.invoke(sha=trigger)

        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=False,
                version=APP_VERSION,
                previous_tag=f"v{APP_VERSION}",
                release_sha=trigger,
            ),
        )
        self.assertEqual(self.head(), newer)
        self.assertEqual(self.origin_main(), newer)
        self.assertEqual(self.commit_count(), before_count)
        self.assertEqual(self.message(), "docs: newer main commit")
        self.assert_versions(APP_VERSION, API_VERSION)

    def test_missing_api_tag_releases_tagged_app_again_with_prior_previous_tag(self):
        self.tag("v0.9.9")
        self.tag_current_versions(app=True, api=False)
        before_head = self.head()
        before_count = self.commit_count()

        outputs = self.invoke()

        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=True,
                version=APP_VERSION,
                previous_tag="v0.9.9",
                release_sha=before_head,
                api_publish=True,
            ),
        )
        self.assertEqual(self.head(), before_head)
        self.assertEqual(self.origin_main(), before_head)
        self.assertEqual(self.commit_count(), before_count)
        self.assertEqual(self.message(), "chore: initial fixture")
        self.assert_versions(APP_VERSION, API_VERSION)

    def test_rejected_push_releases_nothing_when_hook_moves_main(self):
        self.tag_current_versions()
        trigger = self.commit_change("apps/secs2r/src/main.rs", "fix: race with main")
        race = self.commit_change(
            "docs/x.md", "docs: commit selected by rejecting hook", push=False
        )
        self.git("push", "origin", f"{race}:refs/heads/race", cwd=self.clone)
        self.git("reset", "--hard", trigger, cwd=self.clone)
        self.install_hook(
            f"unset GIT_QUARANTINE_PATH\n"
            f"git update-ref refs/heads/main {race}\n"
            "exit 1"
        )
        before_count = self.commit_count()

        outputs = self.invoke(sha=trigger)
        bump = self.head()

        self.assertNotEqual(bump, trigger)
        self.assertEqual(self.git("rev-parse", "HEAD^", cwd=self.clone), trigger)
        self.assertEqual(self.origin_main(), race)
        self.assertEqual(self.message(race), "docs: commit selected by rejecting hook")
        self.assertEqual(self.commit_count(), before_count + 1)
        self.assert_bump_message("0.10.1")
        self.assertEqual(
            outputs,
            self.expected_outputs(
                should_release=False,
                version=APP_VERSION,
                previous_tag=f"v{APP_VERSION}",
                release_sha=trigger,
            ),
        )
        self.assert_versions("0.10.1", API_VERSION)

    def test_rejected_push_raises_when_main_did_not_move(self):
        self.tag_current_versions()
        trigger = self.commit_change("apps/secs2r/src/main.rs", "fix: rejected bump")
        self.install_hook("exit 1")
        before_count = self.commit_count()

        with self.assertRaisesRegex(
            SystemExit, "bump push failed while main was unchanged"
        ):
            self.invoke(sha=trigger)

        self.assert_no_outputs()
        self.assertEqual(self.origin_main(), trigger)
        self.assertEqual(self.message(trigger), "fix: rejected bump")
        self.assertEqual(self.commit_count(), before_count + 1)
        self.assert_bump_message("0.10.1")
        self.assert_versions("0.10.1", API_VERSION)

    def test_mismatched_binding_version_raises_and_names_the_binding(self):
        self.tag_current_versions()
        python = self.manifest("bindings/python/Cargo.toml").replace(
            f'version = "{API_VERSION}"', 'version = "0.2.9"', 1
        )
        trigger = self.commit_change(
            "bindings/python/Cargo.toml",
            "fix: make binding version inconsistent",
            replacement=python,
        )
        before_count = self.commit_count()

        with self.assertRaisesRegex(
            SystemExit,
            r"bindings[\\/]python[\\/]Cargo.toml version 0.2.9 does not match API 0.2.0",
        ):
            self.invoke(sha=trigger)

        self.assert_no_outputs()
        self.assertEqual(self.head(), trigger)
        self.assertEqual(self.origin_main(), trigger)
        self.assertEqual(self.commit_count(), before_count)
        self.assertEqual(self.message(), "fix: make binding version inconsistent")
        self.assert_versions(
            APP_VERSION,
            API_VERSION,
            python_version="0.2.9",
            lock_api_version=API_VERSION,
        )

    def test_non_main_ref_raises_before_a_due_bump_commit(self):
        self.tag_current_versions()
        trigger = self.commit_change("apps/secs2r/src/main.rs", "fix: run from wrong ref")
        before_count = self.commit_count()

        with self.assertRaisesRegex(SystemExit, "a bump commits to main; run on main"):
            self.invoke(sha=trigger, ref="refs/heads/not-main")

        self.assert_no_outputs()
        self.assertEqual(self.head(), trigger)
        self.assertEqual(self.origin_main(), trigger)
        self.assertEqual(self.commit_count(), before_count)
        self.assertEqual(self.message(), "fix: run from wrong ref")
        self.assert_versions(APP_VERSION, API_VERSION)


if __name__ == "__main__":
    unittest.main()
