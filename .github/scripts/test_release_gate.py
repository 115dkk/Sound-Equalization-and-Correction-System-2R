"""Unit tests for release_gate.py (python -m unittest, no dependencies)."""
import contextlib
import io
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import release_gate as g


class ShipsTest(unittest.TestCase):
    def test_build_inputs_ship(self):
        for path in [
            "crates/secs-engine/src/lib.rs",
            "crates/secs-types/src/ipc.rs",
            "apps/secs2r/src/main.rs",
            "apps/secs2r/tauri.conf.json",
            "apps/secs2r/icons/icon.ico",
            "apps/secs2r/ui/src/App.tsx",
            "apps/secs2r/ui/index.html",
            "apps/secs2r/ui/vite.config.ts",
            "apps/secs2r/ui/src/screens/measure/MeasureScreen.tsx",
            "apps/secs2r/ui/package-lock.json",
            "apps/secs2r/ui/src/ipc/bindings/Request.ts",
            "apps/secs2r-cli/src/main.rs",
            "apps/secs2r/icons/icon.ico",
            "apps/secs2r/icons/window/bubble-32.png",
            "bindings/python/Cargo.toml",
            "bindings/python/pyproject.toml",
            "bindings/python/src/lib.rs",
            "bindings/python/secs2r/__init__.py",
            "bindings/dotnet/native/Cargo.toml",
            "bindings/dotnet/native/src/ffi.rs",
            "bindings/dotnet/Secs2R/Secs2R.csproj",
            "bindings/dotnet/Secs2R/Engine.cs",
            "bindings/dotnet/Secs2R/NativeMethods.g.cs",
            "bindings/dotnet/LICENSE",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "LICENSE",
            "UPSTREAM.toml",
        ]:
            self.assertTrue(g.ships(path), path)

    def test_tests_docs_policy_oracle_and_ci_do_not_ship(self):
        for path in [
            "crates/secs-engine/tests/rc.rs",
            "crates/secs-dsp/benches/perf.rs",
            "crates/secs-jos/fuzz/fuzz_targets/parse.rs",
            "crates/secs-engine/README.md",
            "crates/secs-policy/tests/gates.rs",
            "crates/secs-policy/src/lib.rs",
            "apps/secs2r/ui/src/ipc/client.test.ts",
            "apps/secs2r/ui/node_modules/react/index.js",
            "apps/secs2r/ui/.gitignore",
            "apps/secs2r/ui/gallery.html",
            "apps/secs2r/ui/src/gallery/main.tsx",
            "apps/secs2r/ui/src/gallery/tour/scenes.ts",
            "apps/secs2r/ui/scripts/screen-tour.mjs",
            "apps/secs2r/icons/render_icons.py",
            "apps/secs2r/ui/src/screens/specimens.ts",
            "apps/secs2r/ui/src/screens/measure/specimens.tsx",
            "apps/secs2r/ui/src/host/specimens.tsx",
            "apps/secs2r/ui/src/screens/measure/fixtures.ts",
            "apps/secs2r/ui/src/ipc/fixtures.ts",
            "apps/secs2r/ui/src/ipc/mock.ts",
            "apps/secs2r/ui/src/ipc/recorded.ts",
            "apps/secs2r/ui/src/ipc/recorded/results.json",
            "apps/secs2r/ui/src/host/mockApi.ts",
            "apps/secs2r/ui/src/test/render.tsx",
            "apps/secs2r/ui/src/screens/calibrate/__snapshots__/typedNotes.test.ts.snap",
            "crates/secs-sys/examples/hardware_probe.rs",
            "crates/secs-engine-testkit/src/lib.rs",
            "bindings/python/tests/test_secs2r.py",
            "bindings/python/README.md",
            "bindings/dotnet/tests/Secs2R.Tests/EngineTests.cs",
            "bindings/dotnet/README.md",
            "features.toml",
            "unsafe-budget.toml",
            "deny.toml",
            "docs/adr/0001-fork-layout-and-upstream.md",
            ".github/workflows/ci.yml",
            "CONTEXT.md",
            "README.md",
            "THIRD_PARTY_NOTICES.md",
            "src/secs/correction_engine.py",
            "tests/test_model.py",
            "tools/qa_capture.py",
            "",
        ]:
            self.assertFalse(g.ships(path), path)

    def test_every_file_the_screens_import_ships(self):
        """The gallery's own files are left out by name, so nothing an app
        page reaches may carry such a name: its change would not be released."""
        ui = Path(__file__).resolve().parents[2] / "apps/secs2r/ui"
        imported = re.compile(r"""(?:\bfrom|\bimport|\bimport\(|@import|\burl\()\s*["']?(\.\.?/[^"'?)\s]+)""")
        # The two pages vite.config.ts builds for the app and the host shell.
        pending = [ui / "src/main.tsx", ui / "src/host/main.tsx"]
        reached: set[Path] = set()
        while pending:
            file = pending.pop()
            if file in reached:
                continue
            reached.add(file)
            if file.suffix not in (".ts", ".tsx", ".css"):
                continue
            for relative in imported.findall(file.read_text(encoding="utf-8")):
                target = (file.parent / relative).resolve()
                found = [path for path in (target, Path(f"{target}.ts"), Path(f"{target}.tsx"),
                                           target / "index.ts") if path.is_file()]
                self.assertTrue(found, f"{file} imports {relative}")
                pending.append(found[0])
        own = [path.relative_to(ui.parents[2]).as_posix() for path in reached if path.is_relative_to(ui)]
        self.assertGreater(len(own), 200)
        self.assertEqual([path for path in own if not g.ships(path)], [])


class VersionTest(unittest.TestCase):
    CARGO = """[workspace]
members = ["crates/*", "apps/*"]

[workspace.package]
version = "0.0.1"
edition = "2024"

[workspace.dependencies]
serde = { version = "1.0.229" }
"""

    LOCK = """version = 4

[[package]]
name = "secs-types"
version = "0.0.1"
dependencies = [
 "serde",
]

[[package]]
name = "unrelated"
version = "0.0.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"
"""

    def test_workspace_version_reads_and_writes_only_the_package_table(self):
        self.assertEqual(g.workspace_version(self.CARGO), "0.0.1")
        bumped = g.set_workspace_version(self.CARGO, "0.1.0")
        self.assertEqual(g.workspace_version(bumped), "0.1.0")
        self.assertIn('serde = { version = "1.0.229" }', bumped)
        with self.assertRaises(ValueError):
            g.workspace_version('[package]\nversion = "1.0.0"\n')

    def test_lock_rewrite_leaves_registry_packages_alone(self):
        lock = g.set_lock_versions(self.LOCK, "0.0.1", "0.1.0")
        self.assertIn('name = "secs-types"\nversion = "0.1.0"', lock)
        self.assertIn('name = "unrelated"\nversion = "0.0.1"', lock)

    def test_fuzz_lock_follows_the_workspace_packages_whatever_it_held(self):
        fuzz = """version = 4

[[package]]
name = "secs-types"
version = "0.0.0"

[[package]]
name = "secs2r-fuzz"
version = "0.0.0"

[[package]]
name = "unrelated"
version = "0.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"""
        members = g.workspace_packages(self.LOCK, "0.0.1")
        self.assertEqual(members, {"secs-types"})
        lock = g.set_member_versions(fuzz, members, "0.1.0")
        self.assertIn('name = "secs-types"\nversion = "0.1.0"', lock)
        self.assertIn('name = "secs2r-fuzz"\nversion = "0.0.0"', lock)
        self.assertIn('name = "unrelated"\nversion = "0.0.0"', lock)

    def test_latest_tag_ignores_suffixed_tags(self):
        tags = ["v0.1.0-pre.11", "v0.1.9", "v0.1.10", "v0.2.0-rc.1", "x", "v2.0.0-beta.1.2.0"]
        self.assertEqual(g.latest_tag(tags), "v0.1.10")
        self.assertIsNone(g.latest_tag(["v0.1.0-pre.11"]))

    def test_bump_kind_follows_commit_subjects(self):
        self.assertEqual(g.bump_kind(["fix: a", "docs: b"]), "patch")
        self.assertEqual(g.bump_kind(["fix: a", "feat(engine): b"]), "minor")
        self.assertEqual(g.bump_kind(["refactor!: drop the old API"]), "minor")
        self.assertEqual(g.bump_kind(["fix: x\n\nBREAKING CHANGE: y"]), "minor")
        self.assertEqual(g.bump_kind(["chore: feature flags"]), "patch")
        self.assertEqual(g.bump_kind([]), "patch")

    def test_prerelease_means_major_zero(self):
        self.assertTrue(g.is_prerelease("0.9.3"))
        self.assertFalse(g.is_prerelease("1.0.0"))
        with self.assertRaises(ValueError):
            g.parse_version("0.1.0-pre.11")


class DecideTest(unittest.TestCase):
    def test_untagged_version_releases_as_is(self):
        self.assertEqual(g.decide("0.0.1", set(), [], []), ("release", "0.0.1"))
        self.assertEqual(g.decide("1.0.0", {"v0.9.0"}, [], []), ("release", "1.0.0"))

    def test_shipped_changes_bump(self):
        tags = {"v0.1.0"}
        self.assertEqual(g.decide("0.1.0", tags, ["Cargo.lock"], ["fix: a"]),
                         ("bump", "0.1.1"))
        self.assertEqual(g.decide("0.1.3", {"v0.1.3"}, ["crates/x/src/lib.rs"],
                                  ["feat: b"]),
                         ("bump", "0.2.0"))

    def test_the_major_version_is_never_raised_by_the_gate(self):
        self.assertEqual(g.decide("1.0.0", {"v0.65.0", "v1.0.0"}, ["crates/x/src/lib.rs"],
                                  ["feat!: c\n\nBREAKING CHANGE: d"]),
                         ("bump", "1.1.0"))

    def test_nothing_shipped_does_nothing(self):
        self.assertEqual(g.decide("0.1.0", {"v0.1.0"}, [], []), ("none", "0.1.0"))

    def test_stale_triggers_do_not_release(self):
        self.assertFalse(g.is_stale("a" * 40, "a" * 40))
        self.assertTrue(g.is_stale("a" * 40, "b" * 40))
        # Without a readable main head the gate keeps its decision.
        self.assertFalse(g.is_stale("a" * 40, ""))

    def test_bump_skips_taken_versions(self):
        self.assertEqual(g.decide("0.1.0", {"v0.1.0", "v0.1.1"}, ["Cargo.toml"],
                                  ["fix: a"]),
                         ("bump", "0.1.2"))

    def test_bump_commit_skips_ci_and_keeps_its_subject(self):
        message = g.bump_commit_message("0.2.0")
        subject, _, body = message.partition("\n\n")
        self.assertEqual(subject, "chore(release): v0.2.0")
        # The deploy-key push starts push workflows; this keeps them off.
        self.assertIn("[skip ci]", body)
        # The subject still reads as a patch-level message for bump_kind.
        self.assertEqual(g.bump_kind([message]), "patch")

    def test_bump_commit_names_the_crates_version(self):
        message = g.bump_commit_message("0.31.0", "0.2.0")
        subject, _, body = message.partition("\n\n")
        self.assertEqual(subject, "chore(release): v0.31.0")
        self.assertIn("api v0.2.0", body)
        self.assertIn("[skip ci]", body)
        self.assertEqual(g.bump_kind([message]), "patch")


class ApiTest(unittest.TestCase):
    PUBLISHED = (
        '[package]\nname = "secs-types"\nversion = "0.1.0"\nedition.workspace = true\n'
        '\n[dependencies]\nserde.workspace = true\n'
    )
    UNPUBLISHED = (
        '[package]\nname = "secs-sys"\nversion.workspace = true\npublish.workspace = true\n'
    )
    WORKSPACE = (
        '[workspace.package]\nversion = "0.30.0"\n\n[workspace.dependencies]\n'
        'secs-types = { path = "crates/secs-types", version = "=0.1.0" }\n'
        'secs-oracle = { path = "crates/secs-oracle" }\n'
        'other = { version = "=0.1.0" }\n'
    )
    PYTHON = (
        '[package]\nname = "secs-py"\nversion = "0.1.0"\n\n[dependencies]\n'
        'secs = { package = "api", version = "=0.1.0" }\n'
        'pyo3 = { version = "0.30.1" }\n'
    )

    def test_reads_and_sets_the_literal_version(self):
        self.assertEqual(g.package_field(self.PUBLISHED, "name"), "secs-types")
        self.assertEqual(g.package_field(self.PUBLISHED, "version"), "0.1.0")
        moved = g.set_package_version(self.PUBLISHED, "0.2.0")
        self.assertEqual(g.package_field(moved, "version"), "0.2.0")
        self.assertIn("serde.workspace = true", moved)
        with self.assertRaises(ValueError):
            g.package_field(self.UNPUBLISHED, "version")

    def test_moves_only_the_named_exact_requirements(self):
        moved = g.set_exact_requirements(self.WORKSPACE, {"secs-types"}, "0.1.0", "0.2.0")
        self.assertIn('secs-types = { path = "crates/secs-types", version = "=0.2.0" }', moved)
        self.assertIn('other = { version = "=0.1.0" }', moved)
        self.assertIn('version = "0.30.0"', moved)

    def test_python_manifest_follows_the_api_version(self):
        moved = g.set_package_version(self.PYTHON, "0.2.0")
        moved = g.set_dependency_versions(moved, {"api", "secs-py"}, "0.1.0", "0.2.0")
        self.assertEqual(g.package_field(moved, "version"), "0.2.0")
        self.assertIn('secs = { package = "api", version = "=0.2.0" }', moved)
        self.assertIn('pyo3 = { version = "0.30.1" }', moved)

    def test_exact_requirements_move_by_package_name_not_by_version(self):
        # A third-party crate pinned at the API's version number stays put.
        manifest = (
            '[package]\nname = "secs-py"\nversion = "0.9.0"\n\n[dependencies]\n'
            'secs = { package = "api", version = "=0.9.0" }\n'
            'libloading = "=0.9.0"\n'
        )
        moved = g.set_dependency_versions(manifest, {"api"}, "0.9.0", "0.10.0")
        self.assertIn('secs = { package = "api", version = "=0.10.0" }', moved)
        self.assertIn('libloading = "=0.9.0"', moved)
        workspace = (
            '[workspace.dependencies]\n'
            'secs-types = { path = "crates/secs-types", version = "=0.9.0" }\n'
            'libloading = "=0.9.0"\n'
        )
        moved = g.set_exact_requirements(workspace, {"secs-types"}, "0.9.0", "0.10.0")
        self.assertIn('secs-types = { path = "crates/secs-types", version = "=0.10.0" }', moved)
        self.assertIn('libloading = "=0.9.0"', moved)
        self.assertEqual(g.dependency_package('secs = { package = "api", path = "a" }'), "api")
        self.assertEqual(g.dependency_package("[dependencies]"), None)

    def test_packaged_files_exclude_tests_examples_and_benches(self):
        changed = [
            "crates/secs-types/src/ipc.rs",
            "crates/secs-types/tests/wire.rs",
            "crates/secs-types/README.md",
            "crates/secs-service/examples/support/case.rs",
            "crates/secs-sys/src/lib.rs",
            "apps/secs2r/src/main.rs",
            "bindings/python/src/lib.rs",
            "bindings/python/tests/test_secs2r.py",
        ]
        self.assertEqual(
            g.api_files(
                changed,
                ["crates/secs-types", "crates/secs-service", "bindings/python"],
            ),
            [
                "crates/secs-types/src/ipc.rs",
                "crates/secs-types/README.md",
                "bindings/python/src/lib.rs",
            ],
        )

    def test_binding_packages_take_their_whole_directory(self):
        # The NuGet package packs the C# library beside its crate, so a change
        # there bumps the API version too; its test project does not.
        for manifest, package_dir in g.BINDINGS:
            self.assertTrue(manifest.as_posix().startswith(package_dir + "/"), manifest)
        dirs = [package_dir for _, package_dir in g.BINDINGS]
        changed = [
            "bindings/dotnet/native/src/ffi.rs",
            "bindings/dotnet/Secs2R/Engine.cs",
            "bindings/dotnet/tests/Secs2R.Tests/EngineTests.cs",
            "bindings/python/src/lib.rs",
        ]
        self.assertEqual(
            g.api_files(changed, dirs),
            [
                "bindings/dotnet/native/src/ffi.rs",
                "bindings/dotnet/Secs2R/Engine.cs",
                "bindings/python/src/lib.rs",
            ],
        )

    def test_api_decision(self):
        self.assertEqual(g.api_decide("0.1.0", set(), [], []), ("publish", "0.1.0"))
        self.assertEqual(g.api_decide("0.1.0", {"api-v0.1.0"}, [], []), ("none", "0.1.0"))
        self.assertEqual(g.api_decide("0.1.0", {"api-v0.1.0"}, ["crates/x/src/a.rs"], ["fix: a"]),
                         ("bump", "0.1.1"))
        self.assertEqual(g.api_decide("0.1.0", {"api-v0.1.0"}, ["crates/x/src/a.rs"], ["feat: a"]),
                         ("bump", "0.2.0"))
        self.assertEqual(g.api_decide("0.1.0", {"api-v0.1.0", "api-v0.1.1"},
                                      ["crates/x/src/a.rs"], ["fix: a"]), ("bump", "0.1.2"))

    def test_untagged_crates_of_a_tagged_release_release_it_again(self):
        tags = {"v0.1.0", "v0.2.0"}
        self.assertTrue(g.resumes_api("none", "0.2.0", tags, "0.1.1", {"api-v0.1.0"}))
        # The release before the one released again is the one below it.
        self.assertEqual(g.latest_tag(tags - {"v0.2.0"}), "v0.1.0")
        # Published crates, a release already under way and an untagged
        # version are left to the other rules.
        self.assertFalse(g.resumes_api("none", "0.2.0", tags, "0.1.1", {"api-v0.1.1"}))
        self.assertFalse(g.resumes_api("bump", "0.2.0", tags, "0.1.1", {"api-v0.1.0"}))
        self.assertFalse(g.resumes_api("release", "0.3.0", tags, "0.1.1", {"api-v0.1.0"}))
        self.assertFalse(g.resumes_api("none", "0.3.0", tags, "0.1.1", {"api-v0.1.0"}))

    def test_lock_entries_of_the_crates_move_together(self):
        lock = (
            '[[package]]\nname = "secs-types"\nversion = "0.1.0"\ndependencies = []\n\n'
            '[[package]]\nname = "secs2r"\nversion = "0.30.0"\n\n'
            '[[package]]\nname = "serde"\nversion = "0.1.0"\nsource = "registry+https://x"\n'
        )
        moved = g.set_member_versions(lock, {"secs-types"}, "0.2.0")
        self.assertIn('name = "secs-types"\nversion = "0.2.0"', moved)
        self.assertIn('name = "secs2r"\nversion = "0.30.0"', moved)
        self.assertIn('name = "serde"\nversion = "0.1.0"', moved)


class PlanTest(unittest.TestCase):
    HEAD = "a" * 40
    NEWER_HEAD = "b" * 40
    APP_VERSION = "0.10.0"
    API_VERSION = "0.2.0"
    API_MANIFEST = Path("crates/secs-api/Cargo.toml")
    APP_FILE = "apps/secs2r/src/main.rs"
    API_FILE = "crates/secs-api/src/lib.rs"

    def facts(self, **overrides):
        defaults = {
            "trigger_head": self.HEAD,
            "main_head": self.HEAD,
            "app_tags": frozenset({f"v{self.APP_VERSION}"}),
            "workspace_version": self.APP_VERSION,
            "shipped_files": (),
            "shipped_messages": (),
            "api_version": self.API_VERSION,
            "api_tags": frozenset({f"api-v{self.API_VERSION}"}),
            "api_changed_files": (),
            "api_messages": (),
            "binding_versions": (
                (Path("bindings/python/Cargo.toml"), self.API_VERSION),
                (Path("bindings/dotnet/native/Cargo.toml"), self.API_VERSION),
            ),
            "publish_set": {
                "sound-equalization-and-correction-system-rust-api": self.API_MANIFEST,
            },
            "version_set": {
                "sound-equalization-and-correction-system-rust-api": self.API_MANIFEST,
                "secs-py": Path("bindings/python/Cargo.toml"),
                "secs-dotnet-sys": Path("bindings/dotnet/native/Cargo.toml"),
            },
            "github_ref": "refs/heads/main",
        }
        defaults.update(overrides)
        return g.Facts(**defaults)

    def test_plan_does_not_read_write_or_print(self):
        with mock.patch.object(g, "_git", side_effect=AssertionError("git read")), \
             mock.patch.object(g, "_read", side_effect=AssertionError("file read")), \
             mock.patch.object(g, "_write", side_effect=AssertionError("file write")), \
             mock.patch("builtins.print") as printing:
            g.plan(self.facts())

        printing.assert_not_called()

    def test_untagged_workspace_version_releases_without_a_commit(self):
        planned = g.plan(self.facts(app_tags=frozenset()))

        self.assertEqual(planned.app_action, "release")
        self.assertEqual(planned.app_version, self.APP_VERSION)
        self.assertIsNone(planned.previous_tag)
        self.assertEqual(planned.api_action, "none")
        self.assertEqual(planned.api_version, self.API_VERSION)
        self.assertFalse(planned.bump_commit)
        self.assertIsNone(planned.api_bump)
        self.assertFalse(planned.stale)
        self.assertEqual(
            planned.log_lines,
            (
                f"head={self.HEAD[:12]} version=0.10.0 tagged=False previous=None",
                "shipped changes: []",
                "decision: release 0.10.0",
                "public API: none 0.2.0 (changed: [])",
            ),
        )

    def test_docs_only_change_after_tag_releases_nothing(self):
        planned = g.plan(self.facts())

        self.assertEqual(planned.app_action, "none")
        self.assertEqual(planned.app_version, self.APP_VERSION)
        self.assertEqual(planned.previous_tag, f"v{self.APP_VERSION}")
        self.assertEqual(planned.api_action, "none")
        self.assertFalse(planned.bump_commit)
        self.assertEqual(
            planned.log_lines,
            (
                f"head={self.HEAD[:12]} version=0.10.0 tagged=True previous=v0.10.0",
                "shipped changes: []",
                "decision: none 0.10.0",
            ),
        )

    def test_fix_to_shipped_app_file_plans_patch_bump_without_api_publish(self):
        planned = g.plan(
            self.facts(
                shipped_files=(self.APP_FILE,),
                shipped_messages=("fix: repair app",),
            )
        )

        self.assertEqual(planned.app_action, "bump")
        self.assertEqual(planned.app_version, "0.10.1")
        self.assertEqual(planned.api_action, "none")
        self.assertTrue(planned.bump_commit)
        self.assertIsNone(planned.api_bump)

    def test_feat_to_shipped_app_file_plans_minor_bump(self):
        planned = g.plan(
            self.facts(
                shipped_files=(self.APP_FILE,),
                shipped_messages=("feat: add app behavior",),
            )
        )

        self.assertEqual(planned.app_action, "bump")
        self.assertEqual(planned.app_version, "0.11.0")
        self.assertEqual(planned.api_action, "none")
        self.assertTrue(planned.bump_commit)

    def test_api_change_plans_app_and_api_patch_bumps(self):
        facts = self.facts(
            shipped_files=(self.API_FILE,),
            shipped_messages=("fix: repair public API",),
            api_changed_files=(self.API_FILE,),
            api_messages=("fix: repair public API",),
        )
        planned = g.plan(facts)

        self.assertEqual(planned.app_action, "bump")
        self.assertEqual(planned.app_version, "0.10.1")
        self.assertEqual(planned.api_action, "bump")
        self.assertEqual(planned.api_version, "0.2.1")
        self.assertEqual(
            planned.api_bump,
            (self.API_VERSION, "0.2.1", facts.version_set),
        )
        self.assertTrue(planned.bump_commit)
        self.assertEqual(
            planned.log_lines[-1],
            f"public API: bump 0.2.1 (changed: ['{self.API_FILE}'])",
        )

    def test_stale_trigger_releases_nothing(self):
        planned = g.plan(
            self.facts(
                main_head=self.NEWER_HEAD,
                shipped_files=(self.APP_FILE,),
                shipped_messages=("fix: trigger old run",),
            )
        )

        self.assertTrue(planned.stale)
        self.assertEqual(planned.app_action, "none")
        self.assertEqual(planned.app_version, self.APP_VERSION)
        self.assertEqual(planned.api_action, "none")
        self.assertFalse(planned.bump_commit)
        self.assertEqual(
            planned.log_lines[0],
            f"main is at {self.NEWER_HEAD[:12]}, past this trigger; its run releases instead",
        )
        self.assertEqual(planned.log_lines[-1], "decision: none 0.10.0")

    def test_missing_api_tag_resumes_tagged_app_with_prior_previous_tag(self):
        planned = g.plan(
            self.facts(
                app_tags=frozenset({"v0.9.9", "v0.10.0"}),
                api_tags=frozenset(),
            )
        )

        self.assertEqual(planned.app_action, "release")
        self.assertEqual(planned.app_version, self.APP_VERSION)
        self.assertEqual(planned.previous_tag, "v0.9.9")
        self.assertEqual(planned.api_action, "publish")
        self.assertEqual(planned.api_version, self.API_VERSION)
        self.assertFalse(planned.bump_commit)
        self.assertEqual(
            planned.log_lines,
            (
                f"head={self.HEAD[:12]} version=0.10.0 tagged=True previous=v0.10.0",
                "shipped changes: []",
                "decision: none 0.10.0",
                "api-v0.2.0 is not tagged; releasing v0.10.0 again "
                "to finish its publishing (previous=v0.9.9)",
                "public API: publish 0.2.0 (changed: [])",
            ),
        )

    def test_rejected_push_after_main_moves_becomes_nothing_released(self):
        facts = self.facts(
            shipped_files=(self.APP_FILE,),
            shipped_messages=("fix: race with main",),
        )
        planned = g.plan(facts)

        with mock.patch.object(g, "_commit_bump", return_value=None) as commit, \
             contextlib.redirect_stdout(io.StringIO()):
            outputs = g.execute(planned, facts)

        commit.assert_called_once_with(
            self.APP_VERSION,
            "0.10.1",
            self.HEAD,
            None,
        )
        self.assertEqual(
            outputs,
            {
                "should_release": "false",
                "version": self.APP_VERSION,
                "tag": f"v{self.APP_VERSION}",
                "prerelease": "true",
                "previous_tag": f"v{self.APP_VERSION}",
                "release_sha": self.HEAD,
                "api_publish": "false",
                "api_version": self.API_VERSION,
                "api_tag": f"api-v{self.API_VERSION}",
            },
        )

    def test_rejected_push_without_main_move_propagates_failure(self):
        facts = self.facts(
            shipped_files=(self.APP_FILE,),
            shipped_messages=("fix: rejected bump",),
        )
        planned = g.plan(facts)

        with mock.patch.object(
            g,
            "_commit_bump",
            side_effect=SystemExit("bump push failed while main was unchanged"),
        ), contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(
            SystemExit, "bump push failed while main was unchanged"
        ):
            g.execute(planned, facts)

    def test_mismatched_binding_version_raises_before_ref_check(self):
        python = Path("bindings/python/Cargo.toml")
        facts = self.facts(
            shipped_files=(self.APP_FILE,),
            shipped_messages=("fix: make binding version inconsistent",),
            binding_versions=((python, "0.2.9"),),
            github_ref="refs/heads/not-main",
        )

        with self.assertRaisesRegex(
            SystemExit,
            r"bindings[\\/]python[\\/]Cargo.toml version 0.2.9 does not match API 0.2.0",
        ):
            g.plan(facts)

    def test_non_main_ref_raises_before_a_due_bump_commit(self):
        facts = self.facts(
            shipped_files=(self.APP_FILE,),
            shipped_messages=("fix: run from wrong ref",),
            github_ref="refs/heads/not-main",
        )

        with self.assertRaisesRegex(SystemExit, "a bump commits to main; run on main"):
            g.plan(facts)

    def test_api_change_waits_when_no_app_file_ships(self):
        readme = "crates/secs-api/README.md"
        planned = g.plan(
            self.facts(
                api_changed_files=(readme,),
                api_messages=("docs: update API README",),
            )
        )

        self.assertEqual(planned.app_action, "none")
        self.assertEqual(planned.api_action, "none")
        self.assertEqual(planned.api_version, self.API_VERSION)
        self.assertFalse(planned.bump_commit)
        self.assertNotIn("public API:", "\n".join(planned.log_lines))

    def test_stale_trigger_does_not_resume_an_unfinished_api_publish(self):
        planned = g.plan(
            self.facts(
                main_head=self.NEWER_HEAD,
                app_tags=frozenset({"v0.9.9", "v0.10.0"}),
                api_tags=frozenset(),
            )
        )

        self.assertTrue(planned.stale)
        self.assertEqual(planned.app_action, "none")
        self.assertEqual(planned.previous_tag, "v0.10.0")
        self.assertEqual(planned.api_action, "none")
        self.assertFalse(planned.bump_commit)
        log = "\n".join(planned.log_lines)
        self.assertNotIn("finish its publishing", log)
        self.assertNotIn("public API:", log)


class GitFailureTest(unittest.TestCase):
    @staticmethod
    def result(returncode=0, stdout="", stderr=""):
        return subprocess.CompletedProcess([], returncode, stdout, stderr)

    def test_failed_push_with_unchanged_main_fails(self):
        runs = [self.result(), self.result(), self.result(), self.result(),
                self.result(1, stderr="permission denied"), self.result(),
                self.result(stdout="a" * 40 + "\n")]
        with mock.patch.object(g, "_read", side_effect=[VersionTest.CARGO, VersionTest.LOCK]), \
             mock.patch.object(g, "FUZZ_LOCK", Path("no-fuzz-workspace/Cargo.lock")), \
             mock.patch.object(g, "_write"), mock.patch.object(g, "_run", side_effect=runs), \
             self.assertRaisesRegex(SystemExit, "bump push failed"):
            g._commit_bump("0.0.1", "0.0.2", "a" * 40)

    def test_failed_push_with_advanced_main_skips(self):
        runs = [self.result(), self.result(), self.result(), self.result(),
                self.result(1, stderr="non-fast-forward"), self.result(),
                self.result(stdout="b" * 40 + "\n")]
        with mock.patch.object(g, "_read", side_effect=[VersionTest.CARGO, VersionTest.LOCK]), \
             mock.patch.object(g, "FUZZ_LOCK", Path("no-fuzz-workspace/Cargo.lock")), \
             mock.patch.object(g, "_write"), mock.patch.object(g, "_run", side_effect=runs):
            self.assertIsNone(g._commit_bump("0.0.1", "0.0.2", "a" * 40))

    def test_bump_also_rewrites_and_stages_the_fuzz_lock(self):
        fuzz_lock = 'version = 4\n\n[[package]]\nname = "secs-types"\nversion = "0.0.0"\n'
        runs = [self.result()] * 5 + [self.result(stdout="c" * 40 + "\n")]
        with tempfile.TemporaryDirectory() as folder:
            fuzz = Path(folder) / "Cargo.lock"
            fuzz.write_text(fuzz_lock)
            with mock.patch.object(g, "_read",
                                   side_effect=[VersionTest.CARGO, VersionTest.LOCK, fuzz_lock]), \
                 mock.patch.object(g, "FUZZ_LOCK", fuzz), \
                 mock.patch.object(g, "_write") as write, \
                 mock.patch.object(g, "_run", side_effect=runs) as run:
                self.assertEqual(g._commit_bump("0.0.1", "0.0.2", "a" * 40), "c" * 40)
        written = {path: text for (path, text), _ in write.call_args_list}
        self.assertIn('name = "secs-types"\nversion = "0.0.2"', written[fuzz])
        self.assertIn(str(fuzz), run.call_args_list[2].args)

    def test_fetch_failure_fails_and_prints_stderr(self):
        with mock.patch.object(g, "_run", return_value=self.result(1, stderr="network down")), \
             contextlib.redirect_stderr(io.StringIO()) as stderr, \
             self.assertRaisesRegex(SystemExit, "git fetch failed"):
            g.fetch_remote_main(tags=True)
        self.assertIn("network down", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
