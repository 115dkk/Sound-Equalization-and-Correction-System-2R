"""Tests for the workspace's crates.io publish and version sets."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import publish_crates
import workspace_crates as w


ROOT = Path(__file__).resolve().parents[2]
POLICY_PUBLISHING = ROOT / "crates/secs-policy/tests/publishing.rs"


class PublishRuleTest(unittest.TestCase):
    def test_rule_cases(self):
        cases = [
            ("missing", {}, {}, True),
            ("true", {"publish": True}, {}, True),
            ("false", {"publish": False}, {}, False),
            ("crates-io list", {"publish": ["crates-io"]}, {}, True),
            ("other list", {"publish": ["other"]}, {}, False),
            ("empty list", {"publish": []}, {}, False),
            (
                "workspace false",
                {"publish": {"workspace": True}},
                {"package": {"publish": False}},
                False,
            ),
            (
                "workspace missing",
                {"publish": {"workspace": True}},
                {"package": {}},
                True,
            ),
        ]
        for description, package, workspace, expected in cases:
            with self.subTest(description=description):
                self.assertEqual(w.publishes({"package": package}, workspace), expected)


class WorkspaceFixtureTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)

    def write(self, relative: str, text: str) -> None:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def test_members_expand_only_the_supported_suffix(self):
        self.write(
            "Cargo.toml",
            '[workspace]\nmembers = ["crates/*", "apps/exact"]\n',
        )
        self.write("crates/z/Cargo.toml", "[package]\nname = \"z\"\n")
        self.write("crates/a/Cargo.toml", "[package]\nname = \"a\"\n")
        (self.root / "crates/not-a-member").mkdir(parents=True)
        self.write("apps/exact/Cargo.toml", "[package]\nname = \"exact\"\n")

        self.assertEqual(
            w.members(self.root),
            sorted(
                [
                    self.root / "apps/exact/Cargo.toml",
                    self.root / "crates/a/Cargo.toml",
                    self.root / "crates/z/Cargo.toml",
                ]
            ),
        )

    def test_other_glob_characters_are_rejected(self):
        for pattern in ["crates/*/nested", "crates/a?", "crates/[ab]"]:
            with self.subTest(pattern=pattern):
                self.write("Cargo.toml", f'[workspace]\nmembers = ["{pattern}"]\n')
                with self.assertRaisesRegex(ValueError, "unsupported workspace member pattern"):
                    w.members(self.root)

    def test_publish_and_version_sets_stay_distinct(self):
        self.write(
            "Cargo.toml",
            """[workspace]
members = ["crates/*", "bindings/python", "bindings/dotnet/native"]

[workspace.package]
publish = false
""",
        )
        self.write("crates/public/Cargo.toml", '[package]\nname = "public"\n')
        self.write(
            "crates/registry/Cargo.toml",
            '[package]\nname = "registry"\npublish = ["other", "crates-io"]\n',
        )
        self.write(
            "crates/private/Cargo.toml",
            '[package]\nname = "private"\npublish.workspace = true\n',
        )
        self.write(
            "bindings/python/Cargo.toml",
            '[package]\nname = "secs-py"\npublish = false\n',
        )
        self.write(
            "bindings/dotnet/native/Cargo.toml",
            '[package]\nname = "secs-dotnet-sys"\npublish = false\n',
        )

        self.assertEqual(set(w.publish_set(self.root)), {"public", "registry"})
        self.assertEqual(
            set(w.version_set(self.root)),
            {"public", "registry", "secs-py", "secs-dotnet-sys"},
        )


class RealTreeAgreementTest(unittest.TestCase):
    @staticmethod
    def published_policy_names() -> set[str]:
        source = POLICY_PUBLISHING.read_text(encoding="utf-8")
        declaration = re.search(
            r"const\s+PUBLISHED\s*:[^=]+?=\s*\[(.*?)\];",
            source,
            flags=re.DOTALL,
        )
        if declaration is None:
            raise AssertionError(f"cannot find const PUBLISHED in {POLICY_PUBLISHING}")
        return set(re.findall(r'"([^"]+)"', declaration.group(1)))

    def test_publish_set_matches_the_rust_policy_answer(self):
        self.assertEqual(set(w.publish_set(ROOT)), self.published_policy_names())

    def test_publish_set_matches_cargo_metadata(self):
        cargo = shutil.which("cargo")
        if cargo is None:
            self.skipTest("cargo is not on PATH")
        result = subprocess.run(
            [
                cargo,
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--locked",
                "--offline",
            ],
            cwd=ROOT,
            check=False,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if result.returncode != 0:
            reason = result.stderr.strip() or result.stdout.strip() or "no diagnostic"
            self.skipTest(f"cargo metadata failed: {reason}")
        metadata = json.loads(result.stdout)
        self.assertEqual(
            set(w.publish_set(ROOT)),
            set(publish_crates.publishable(metadata)),
        )


if __name__ == "__main__":
    unittest.main()
