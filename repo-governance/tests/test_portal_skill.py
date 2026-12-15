"""Portal bootstrap and account boundaries without private source or credentials."""
import hashlib
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "skills/create-assets/scripts/portal.py"
SPEC = importlib.util.spec_from_file_location("portal", SCRIPT)
portal = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(portal)


class PortalSkillTests(unittest.TestCase):
    def test_bad_download_never_installs_or_receives_session(self):
        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, {
            "PORTAL_LIBRARY_CLIENT_HOME": root, "PORTAL_LIBRARY_SESSION": "fixture",
        }), patch.object(subprocess, "run") as run:
            run.return_value.stdout = b"unverified"
            with self.assertRaisesRegex(ValueError, "verification failed"):
                portal.install(["--github", "owner/repository"])
            self.assertNotIn("PORTAL_LIBRARY_SESSION", run.call_args.kwargs["env"])
            self.assertFalse(portal.cache().exists())

    def test_bad_cache_and_scope_fail_closed(self):
        scope = ["--account", "1"*32, "--profile", "2"*32]
        with self.assertRaises(SystemExit) as error:
            portal.main([*scope, "--account=" + "3"*32, "catalog"])
        self.assertEqual(error.exception.code, 2)
        with self.assertRaises(SystemExit) as error:
            portal.main([*scope, "profiles"])
        self.assertEqual(error.exception.code, 2)
        with tempfile.TemporaryDirectory() as root:
            env = dict(os.environ, PORTAL_LIBRARY_CLIENT_HOME=root, PORTAL_LIBRARY_SESSION="fake-token",
                       PORTAL_LIBRARY_ORIGIN="https://handshake-portal.com")
            for args in (["match", "test"], [*scope, "freshness", "--offline"],
                         [*scope, "serve", "--allow-write"], [*scope, "freshness", "--profile=other"]):
                result = subprocess.run([sys.executable, "-I", str(SCRIPT), *args], env=env,
                                        capture_output=True, timeout=30)
                self.assertEqual(result.returncode, 2)
                self.assertNotIn(b"fake-token", result.stdout + result.stderr)

    def test_client_integrity_precedes_execution(self):
        marker = b"test client"
        with patch.object(portal, "FILES", {"libraries.py": hashlib.sha256(marker).hexdigest()}):
            self.assertEqual(portal.checked("libraries.py", marker), marker)
            with self.assertRaises(ValueError):
                portal.checked("libraries.py", marker + b"!")


if __name__ == "__main__":
    unittest.main()
