import io
import json
import os
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import updater_config as m


class OverlayTest(unittest.TestCase):
    def test_release_windows_overlay_has_resources_and_no_key(self):
        config = m.overlay(True, None)
        self.assertEqual(set(config), {"bundle"})
        resources = config["bundle"]["resources"]
        self.assertEqual(resources["../../target/release/secs2r-host.json.sig"], "secs2r-host.json.sig")
        self.assertEqual(sorted(resources.values()), sorted([
            "secs2r-cli.exe", "secs2r-host.exe", "secs2r-host-shell.exe",
            "secs2r-host.json", "secs2r-host.json.sig",
        ]))

    def test_the_windows_installer_keeps_the_licences_beside_the_companions(self):
        """`tauri build --config` merges its overlay as a JSON merge patch
        (RFC 7386), so the resources of tauri.conf.json stay."""
        def merged(target, patch_):
            if not isinstance(patch_, dict):
                return patch_
            result = dict(target) if isinstance(target, dict) else {}
            for key, value in patch_.items():
                result[key] = merged(result.get(key), value)
            return result

        app = Path(__file__).resolve().parents[2] / "apps/secs2r"
        base = json.loads((app / "tauri.conf.json").read_text(encoding="utf-8"))
        licences = {"../../LICENSE": "LICENSE.txt",
                    "THIRD-PARTY-NOTICES.txt": "THIRD-PARTY-NOTICES.txt"}
        self.assertEqual(base["bundle"]["resources"], licences)
        for source in licences:
            self.assertTrue((app / source).is_file(), source)
        self.assertEqual(merged(base, m.overlay(True, None))["bundle"]["resources"],
                         {**licences, **m.WINDOWS_RESOURCES})

    def test_ci_key_replaces_the_pubkey_only_when_set(self):
        self.assertEqual(m.overlay(False, None), {})
        self.assertEqual(m.overlay(False, "KEY"), {"plugins": {"updater": {"pubkey": "KEY"}}})

    def test_insecure_transport_joins_the_key(self):
        self.assertEqual(m.overlay(False, "KEY", True), {"plugins": {"updater": {
            "pubkey": "KEY", "dangerousInsecureTransportProtocol": True}}})
        self.assertEqual(m.overlay(False, None, False), {})

    def test_cli_reads_the_named_variable_and_ignores_blank(self):
        for value, expected in (("KEY\n", {"plugins": {"updater": {"pubkey": "KEY"}}}), ("  ", {})):
            with patch.dict(os.environ, {"TEST_PUBKEY": value}):
                out = io.StringIO()
                with redirect_stdout(out):
                    self.assertEqual(m.main(["--pubkey-env", "TEST_PUBKEY"]), 0)
                self.assertEqual(json.loads(out.getvalue()), expected)
        out = io.StringIO()
        with redirect_stdout(out):
            m.main(["--windows-resources"])
        self.assertIn("bundle", json.loads(out.getvalue()))


if __name__ == "__main__":
    unittest.main()
