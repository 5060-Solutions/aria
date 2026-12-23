"""Exercise the release verifier without an Apple identity or signing credentials."""

import os
import plistlib
import subprocess
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).with_name("verify-macos-bundle.sh")
TEAM = "6CF5T9S4B7"
COMM = "com.apple.developer.usernotifications.communication"
APP_ID = "com.apple.application-identifier"
TEAM_ID = "com.apple.developer.team-identifier"
GRANTS = {TEAM_ID: TEAM, APP_ID: TEAM + ".com.5060solutions.aria", COMM: True}


class BundleTests(unittest.TestCase):
    def setUp(self):
        stage = tempfile.TemporaryDirectory(prefix="aria bundle ")
        self.addCleanup(stage.cleanup)
        self.root = Path(stage.name)
        contents = self.root / "release/bundle/macos/Aria.app/Contents"
        contents.mkdir(parents=True)
        self.profile = contents / "embedded.provisionprofile"
        self.profile.write_bytes(plistlib.dumps({"Entitlements": GRANTS}))
        for arch in ("arm64", "x86_64"):
            (self.root / arch).write_bytes(plistlib.dumps(GRANTS))
        self.tool("lipo", 'echo "arm64 x86_64"')
        self.tool("security", 'cat "$4"')
        self.tool("codesign", """
ARCH=arm64
if [ "$2" = --arch ]; then ARCH="$3"; fi
case "$1" in
  --verify) exit "${BAD_SIGNATURE:-0}" ;;
  -dvv) echo "Authority=Developer ID Application: Example (6CF5T9S4B7)" >&2 ;;
  -d) cat "$CARGO_TARGET_DIR/$ARCH" ;;
  *) exit 2 ;;
esac
""")

    def tool(self, name, script):
        path = self.root / name
        path.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
        path.chmod(0o700)

    def verify(self, success, **overrides):
        env = {
            **os.environ,
            "PATH": str(self.root) + os.pathsep + os.environ["PATH"],
            "CARGO_TARGET_DIR": str(self.root),
            **overrides,
        }
        result = subprocess.run(["bash", str(CHECK), "."], env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        return result.stderr

    def test_large_profile_with_trailing_data(self):
        # A short-circuiting grep used to close the pipe while echo was still writing.
        self.profile.write_bytes(plistlib.dumps({"Entitlements": GRANTS, "Padding": "x" * 512_000}))
        self.verify(True)

    def test_key_must_be_granted(self):
        self.profile.write_bytes(plistlib.dumps({"Entitlements": {**GRANTS, COMM: False}}))
        self.assertIn(COMM, self.verify(False))

    def test_an_unrelated_identifier_does_not_authorize_the_app(self):
        self.profile.write_bytes(plistlib.dumps({
            "Entitlements": {**GRANTS, APP_ID: TEAM + ".other"}, "Name": GRANTS[APP_ID],
        }))
        self.assertIn(APP_ID, self.verify(False))

    def test_both_slices_must_match(self):
        (self.root / "x86_64").write_bytes(plistlib.dumps({**GRANTS, TEAM_ID: "OTHER"}))
        message = self.verify(False)
        self.assertIn("x86_64", message)
        self.assertIn(TEAM_ID, message)

    def test_an_invalid_signature_stops_verification(self):
        self.assertIn("signature", self.verify(False, BAD_SIGNATURE="1"))

    def test_malformed_profile_fails(self):
        self.profile.write_bytes(b"unreadable")
        self.assertIn("could not decode", self.verify(False))

    def test_missing_profile_fails(self):
        self.profile.unlink()
        self.assertIn("missing", self.verify(False))


if __name__ == "__main__":
    unittest.main()
