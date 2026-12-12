"""Unit tests for shared relative-name and containment checks."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path, PurePosixPath

from _paths import inside, relative_name


class RelativeNameTests(unittest.TestCase):
    def test_relative_name_accepts_portable_components(self):
        self.assertEqual(
            relative_name("folder/file.txt", allow_backslash=False),
            PurePosixPath("folder/file.txt"),
        )

    def test_empty_absolute_drive_and_parent_are_rejected(self):
        for name in ("", "/absolute", "C:\\absolute", "C:relative", "../outside", "safe/../outside"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                relative_name(name, allow_backslash=True)

    def test_backslash_policy_is_explicit(self):
        with self.assertRaises(ValueError):
            relative_name("folder\\file.txt", allow_backslash=False)
        self.assertEqual(
            relative_name("folder\\file.txt", allow_backslash=True),
            PurePosixPath("folder/file.txt"),
        )
        with self.assertRaises(ValueError):
            relative_name("folder\\..\\outside", allow_backslash=True)


class InsideTests(unittest.TestCase):
    def test_resolves_a_child_and_rejects_root_or_outside(self):
        with tempfile.TemporaryDirectory() as temporary:
            parent = Path(temporary)
            root = parent / "root"
            root.mkdir()
            child = root / "folder" / "file"
            child.parent.mkdir()
            child.write_text("inside", encoding="utf-8")
            self.assertEqual(inside(root, child), child.resolve())
            for path in (root, parent / "outside"):
                with self.subTest(path=path), self.assertRaises(ValueError):
                    inside(root, path)

    def test_symlink_that_escapes_root_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            parent = Path(temporary)
            root = parent / "root"
            root.mkdir()
            outside = parent / "outside"
            outside.write_text("outside", encoding="utf-8")
            link = root / "link"
            try:
                link.symlink_to(outside)
            except OSError:
                self.skipTest("symlinks unavailable")
            with self.assertRaises(ValueError):
                inside(root, link)


if __name__ == "__main__":
    unittest.main()
