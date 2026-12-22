"""Unit tests for third_party_notices.py (python -m unittest, no dependencies)."""
import tempfile
import unittest
from pathlib import Path

import third_party_notices as n


def package(name, source="registry+https://example", **extra):
    return {"id": name, "name": name, "version": "1.0.0", "source": source,
            "license": "MIT", "authors": [], "repository": None, "license_file": None, **extra}


def node(name, *deps):
    return {"id": name, "deps": [
        {"pkg": dep, "dep_kinds": [{"kind": kind}]} for dep, kind in deps]}


class ChoiceTest(unittest.TestCase):
    def test_a_choice_takes_the_first_preferred_licence(self):
        self.assertEqual(n.chosen_license("Apache-2.0 OR MIT"), "MIT")
        self.assertEqual(n.chosen_license("MIT/Apache-2.0"), "MIT")
        self.assertEqual(n.chosen_license("Zlib OR Apache-2.0"), "Zlib")
        self.assertEqual(n.chosen_license("MPL-2.0"), "MPL-2.0")
        # Both parts of an AND apply, so nothing is chosen away.
        both = "(MIT OR Apache-2.0) AND Unicode-3.0"
        self.assertEqual(n.chosen_license(both), both)

    def test_the_file_named_for_the_licence_wins_and_a_notice_stays(self):
        names = ["Cargo.toml", "LICENSE-APACHE", "LICENSE-MIT", "NOTICE"]
        self.assertEqual(n.chosen_files(names, "MIT"), ["LICENSE-MIT", "NOTICE"])
        self.assertEqual(n.chosen_files(names, "(MIT OR Apache-2.0) AND Unicode-3.0"),
                         ["LICENSE-APACHE", "LICENSE-MIT", "NOTICE"])
        self.assertEqual(n.chosen_files(["COPYING", "README.md"], "MIT"), ["COPYING"])

    def test_a_crate_without_a_file_gets_the_notice_of_its_repository(self):
        crate = package("nano", authors=["sarah <>"], repository="https://github.com/sarah-ek/nano-gemm/")
        self.assertTrue(n.standard_text(crate, "MIT").startswith(
            "Copyright (c) 2024 sarah el kazdadi\n\nPermission is hereby"))

    def test_without_a_known_notice_the_authors_stand_in(self):
        text = n.standard_text(package("a", authors=["Ada <ada@example.org>", "Grace"]), "MIT")
        self.assertTrue(text.startswith("Copyright (c) Ada, Grace\n\nPermission is hereby"))
        self.assertNotIn("@", text)

    def test_a_crate_that_names_nobody_stops_the_generator(self):
        for authors in ([], ["<bot@example.org>"]):
            with self.assertRaisesRegex(ValueError, "UPSTREAM_COPYRIGHT.*nobody"):
                n.standard_text(package("nobody", authors=authors), "MIT")
        with self.assertRaisesRegex(ValueError, "LGPL-3.0-only"):
            n.standard_text(package("a", authors=["Ada"]), "LGPL-3.0-only")


class CrateEntryTest(unittest.TestCase):
    def texts(self, files, **extra):
        with tempfile.TemporaryDirectory() as name:
            for file, text in files.items():
                (Path(name) / file).write_text(text, encoding="utf-8")
            crate = package(extra.pop("name", "a"), authors=["Ada"],
                            manifest_path=str(Path(name) / "Cargo.toml"), **extra)
            return n.crate_entry(crate)["texts"]

    def test_the_packaged_licence_is_quoted_as_it_is(self):
        text = "Copyright Ada\n\nPermission is hereby granted, free\nof charge, to any person"
        self.assertEqual(self.texts({"LICENSE": text}), [text])

    def test_the_licences_of_code_a_crate_took_over_do_not_replace_its_own(self):
        own, eigen = self.texts({"COPYING.EIGEN.MPL2": "Mozilla Public License"})
        self.assertTrue(own.startswith("Copyright (c) Ada\n\nPermission is hereby"))
        self.assertEqual(eigen, "Mozilla Public License")

    def test_the_webview2_loader_keeps_microsofts_licence(self):
        own, loader = self.texts({}, name="webview2-com-sys")
        self.assertIn("Copyright (c) Ada", own)
        self.assertIn("Copyright (C) Microsoft Corporation. All rights reserved.", loader)


class ShippedTest(unittest.TestCase):
    def test_follows_normal_dependencies_of_the_roots_only(self):
        metadata = {
            "packages": [package("app", None), package("other", None), package("linked"),
                         package("deep"), package("tool"), package("tester"), package("unrelated")],
            "resolve": {"nodes": [
                node("app", ("linked", None), ("tool", "build"), ("tester", "dev")),
                node("other", ("unrelated", None)),
                node("linked", ("deep", None)), node("deep"), node("tool"), node("tester"),
                node("unrelated")]},
        }
        self.assertEqual(sorted(p["name"] for p in n.shipped(metadata, ("app",))),
                         ["deep", "linked"])
        with self.assertRaises(ValueError):
            n.shipped(metadata, ("renamed-app",))


class RenderTest(unittest.TestCase):
    def test_a_shared_text_is_printed_once_after_its_packages(self):
        def entry(name, text):
            return {"name": name, "version": "1", "license": "MIT", "url": "u", "texts": [text]}
        text = n.render("X", [("Rust packages", [entry("b", "same"), entry("a", "same"),
                                                 entry("c", "other")])])
        self.assertEqual(text.count("\nsame\n"), 1)
        self.assertLess(text.index("a 1 (MIT) u"), text.index("b 1 (MIT) u"))
        self.assertLess(text.index("b 1 (MIT) u"), text.index("\nsame\n"))
        self.assertLess(text.index("\nsame\n"), text.index("c 1 (MIT) u"))

    def test_line_ends_and_outer_blanks_do_not_make_two_texts(self):
        self.assertEqual(n.normalized("\ufeff\r\nMIT  \r\nline\r\n\r\n"), "MIT\nline")

    def test_npm_development_packages_do_not_ship(self):
        with tempfile.TemporaryDirectory() as name:
            modules = Path(name) / "node_modules"
            (modules / "react").mkdir(parents=True)
            (modules / "react/LICENSE").write_text("MIT text", encoding="utf-8")
            lock = {"packages": {
                "": {}, "node_modules/react": {"version": "19.0.0", "license": "MIT"},
                "node_modules/vite": {"version": "8.0.0", "license": "MIT", "dev": True}}}
            self.assertEqual([e["name"] for e in n.npm_entries(lock, modules)], ["react"])


class CommittedFilesTest(unittest.TestCase):
    def test_every_product_has_its_file_with_the_fonts_in_the_app(self):
        repo = Path(__file__).resolve().parents[2]
        for name in n.PRODUCTS:
            self.assertTrue((repo / name).is_file(), name)
        app = (repo / "apps/secs2r/THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
        for words in ("Pretendard", "Sarasa", "Orbit", "SIL OPEN FONT LICENSE", "SciPy", "Impulcifer",
                      "Mads Marquart", "Bill Avery", "Microsoft Corporation", "tauri-gstreamer-plugin"):
            self.assertTrue(words in app, words)
        self.assertFalse("the package authors" in app)


if __name__ == "__main__":
    unittest.main()
