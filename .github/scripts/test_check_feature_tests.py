"""Unit tests for check_feature_tests.py (python -m unittest, no dependencies)."""
import contextlib
import io
import os
import pathlib
import re
import tempfile
import unittest
from unittest import mock

import check_feature_tests as c


class CheckTest(unittest.TestCase):
    REGISTRY = {"feature": [
        {"id": "a", "status": "implemented", "tests": ["secs-types::envelope_wire_shape", "secs-policy::gate"]},
        {"id": "b", "status": "planned", "tests": ["secs-engine::not_yet"]},
    ]}

    def test_only_implemented_features_count(self):
        self.assertEqual(c.referenced_tests(self.REGISTRY),
                         {"secs-types": {"envelope_wire_shape"}, "secs-policy": {"gate"}})

    def test_terse_list_parsing(self):
        text = "ipc::tests::envelope_wire_shape: test\nipc::export_bindings_request: test\nbench_x: bench\n"
        self.assertEqual(c.listed_tests(text), {"envelope_wire_shape", "export_bindings_request"})

    def test_missing_reports_crate_and_name(self):
        wanted = {"secs-types": {"envelope_wire_shape", "orphan"}}
        listed = {"secs-types": {"envelope_wire_shape"}}
        self.assertEqual(c.missing(wanted, listed, {}), ["secs-types::orphan"])
        self.assertEqual(c.missing({"x": {"t"}}, {}, {}), ["x::t"])

    def test_test_listed_only_as_ignored_is_missing(self):
        wanted = {"secs-engine": {"runs", "manual_only"}}
        listed = {"secs-engine": {"runs", "manual_only"}}
        ignored = {"secs-engine": {"manual_only"}}
        self.assertEqual(c.missing(wanted, listed, ignored), ["secs-engine::manual_only"])

    def test_ignored_ci_jobs_exist_in_ci_yml(self):
        workflow = pathlib.Path(__file__).resolve().parents[1] / "workflows" / "ci.yml"
        jobs = set(re.findall(r"^  ([a-z0-9-]+):$", workflow.read_text(encoding="utf-8"), re.M))
        for job in c.IGNORED_CI_TESTS.values():
            self.assertIn(job, jobs)

    def test_union_accepts_a_test_one_leg_lists_and_ignores_only_when_every_leg_does(self):
        linux = {"listed": {"a": ["unix_only", "both", "flaky"]}, "ignored": {"a": ["flaky"]}}
        windows = {"listed": {"a": ["windows_only", "both", "flaky"]}, "ignored": {"a": []}}
        listed, ignored = c.union_listings([linux, windows])
        self.assertEqual(listed, {"a": {"unix_only", "windows_only", "both", "flaky"}})
        self.assertEqual(ignored, {"a": set()})
        wanted = {"a": {"unix_only", "windows_only", "both", "flaky"}}
        self.assertEqual(c.missing(wanted, listed, ignored), [])
        only_ignored = c.union_listings([
            {"listed": {"a": ["slow"]}, "ignored": {"a": ["slow"]}},
            {"listed": {"a": ["slow"]}, "ignored": {"a": ["slow"]}},
        ])
        self.assertEqual(only_ignored[1], {"a": {"slow"}})

    def test_public_api_crate_is_listed_with_its_workspace_features(self):
        api = "sound-equalization-and-correction-system-rust-api"
        self.assertIn("--all-features", c.list_command(api, False))
        self.assertEqual(c.list_command(api, True)[-1], "--ignored")
        plain = c.list_command("secs-graph", False)
        self.assertNotIn("--all-features", plain)
        self.assertEqual(plain[-3:], ["--list", "--format", "terse"])

    def test_eqapo_playback_job_allows_its_ignored_test(self):
        wanted = {"secs-filters": {"exported_configs_play_as_designed"}}
        listed = {"secs-filters": {"exported_configs_play_as_designed"}}
        ignored = {"secs-filters": {"exported_configs_play_as_designed"}}
        self.assertEqual(c.missing(wanted, listed, ignored), [])


LINUX = {"unix", 'target_os="linux"', 'target_family="unix"', 'target_arch="x86_64"'}
WINDOWS = {"windows", 'target_os="windows"', 'target_family="windows"', 'target_arch="x86_64"'}


class OtherOsTest(unittest.TestCase):
    """A missing test is excused only when a platform condition leaves it out."""

    def left_out(self, files, host=LINUX, root="src/lib.rs"):
        with tempfile.TemporaryDirectory() as name:
            for path, text in files.items():
                file = pathlib.Path(name) / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(text, encoding="utf-8")
            return c.left_out_tests(pathlib.Path(name) / root, host)

    def test_a_condition_on_the_function_or_around_it_excuses(self):
        files = {
            "src/lib.rs": """
                #[cfg(windows)] #[test] fn on_the_function() {}
                #[test] #[cfg(all(test, target_os = "windows"))] fn below_the_attribute() {}
                #[cfg(windows)] mod tests { mod deep { #[test] fn in_a_module() {} } }
                #[cfg(not(unix))] pub(crate) mod pipe;
                mod service;
                #[cfg(windows)] #[path = "elsewhere/named.rs"] mod named;
            """,
            "src/pipe.rs": "mod inner;\n#[test] fn behind_the_mod_line() {}",
            "src/pipe/inner.rs": "#[test] fn behind_the_parent() {}",
            "src/service/mod.rs": "#![cfg(windows)]\n#[test] fn at_the_top_of_the_file() {}",
            "src/elsewhere/named.rs": "#[test] fn behind_a_path() {}",
        }
        names = {"on_the_function", "below_the_attribute", "in_a_module", "behind_the_mod_line",
                 "behind_the_parent", "at_the_top_of_the_file", "behind_a_path"}
        self.assertEqual(self.left_out(files), names)
        self.assertEqual(self.left_out(files, WINDOWS), set())

    def test_nothing_else_excuses(self):
        self.assertEqual(self.left_out({
            "src/lib.rs": """
                // #[cfg(windows)] #[test] fn commented() {}
                const TEXT: &str = r#"#[cfg(windows)] #[test] fn "quoted"() {}"#;
                #[test] fn orphan() {}
                #[cfg(windows)] fn helper() {}
                #[cfg(windows)] use std::os::windows as _;
                #[test] fn after_a_conditional_import() {}
                #[cfg(windows)] mod tests { const OPEN: char = '{'; }
                #[test] fn after_a_conditional_module() {}
                #[cfg(unix)] #[test] fn of_this_os() {}
                #[cfg(any(windows, unix))] #[test] fn of_both() {}
                #[cfg(feature = "engine")] #[test] fn of_a_feature() {}
                #[cfg(all(not(miri), feature = "windows"))] #[test] fn of_no_platform() {}
            """,
            # The case this check is for: a file no module includes.
            "src/forgotten.rs": "#[cfg(windows)] #[test] fn never_compiled() {}",
        }), set())

    def test_an_integration_test_file_is_its_own_root(self):
        self.assertEqual(self.left_out({
            "tests/apply.rs": "mod common;\n#[cfg(windows)]\n#[test]\nfn junction() {}",
            "tests/common/mod.rs": "#[cfg(windows)] #[test] fn shared() {}",
        }, root="tests/apply.rs"), {"junction", "shared"})

    def test_a_lone_run_passes_over_another_os_and_fails_for_an_orphan(self):
        registry = '[[feature]]\nid = "a"\nstatus = "implemented"\ntests = ["a::here", "a::junction"%s]\n'
        for extra, code in (("", 0), (', "a::orphan"', 1)):
            with self.subTest(extra=extra), tempfile.TemporaryDirectory() as name:
                pathlib.Path(name, "features.toml").write_text(registry % extra, encoding="utf-8")
                self.addCleanup(os.chdir, os.getcwd())
                os.chdir(name)
                out = io.StringIO()
                with (contextlib.redirect_stdout(out),
                      mock.patch.object(c, "cargo_listings", return_value=({"a": {"here"}}, {"a": set()})),
                      mock.patch.object(c, "other_os_tests", return_value={"a::junction", "a::other"})):
                    self.assertEqual(c.main([]), code)
                os.chdir(pathlib.Path(__file__).parent)
                excused, _, failed = out.getvalue().partition("::error::")
                self.assertIn("a::junction", excused)
                self.assertNotIn("a::other", excused)
                self.assertEqual("a::orphan" in failed, code == 1)


if __name__ == "__main__":
    unittest.main()
