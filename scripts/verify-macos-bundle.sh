#!/usr/bin/env bash
#
# Fail if the built macOS app carries the restricted Focus entitlement
# without the provisioning profile that grants it (macOS would kill such an
# app at launch), or if the signature is not a Developer ID one.
#
# Checks, on the .app under the target directory:
#   1. the signature verifies (codesign --verify --strict --deep)
#   2. it was signed by a "Developer ID Application" identity of team 6CF5T9S4B7
#   3. its entitlements include the three keys of macos/entitlements.focus.plist
#   4. Contents/embedded.provisionprofile exists, decodes, and grants all three
#      with the same app id and team id
#
# The smoke-launch step that follows is the real proof that macOS accepts the
# combination; this one says why when it does not.
#
# Usage: scripts/verify-macos-bundle.sh <target-triple>
#   Pass "." for a local build without --target (target/release).
set -euo pipefail

TARGET="${1:?usage: verify-macos-bundle.sh <target-triple>}"
TARGET_DIR="${CARGO_TARGET_DIR:-src-tauri/target}"
APP_ID="6CF5T9S4B7.com.5060solutions.aria"
TEAM_ID="6CF5T9S4B7"
COMM="com.apple.developer.usernotifications.communication"

APP=""
for rel in "$TARGET_DIR/$TARGET/release" "$TARGET_DIR/release"; do
  found="$(find "$rel/bundle/macos" -maxdepth 1 -name '*.app' 2>/dev/null | head -n 1 || true)"
  if [ -n "$found" ]; then APP="$found"; break; fi
done
[ -n "$APP" ] || { echo "verify-macos-bundle: no .app found under $TARGET_DIR" >&2; exit 1; }
echo "verifying $APP"

fail() { echo "verify-macos-bundle: $1" >&2; exit 1; }

codesign --verify --strict --deep "$APP" || fail "the signature does not verify"

SIG="$(codesign -dvv "$APP" 2>&1)"
grep -q "^Authority=Developer ID Application: .*($TEAM_ID)$" <<<"$SIG" \
  || fail "not signed by a Developer ID Application identity of team $TEAM_ID"

PROFILE="$APP/Contents/embedded.provisionprofile"
[ -f "$PROFILE" ] || fail "restricted entitlements are signed in but $PROFILE is missing"

# Read complete plists. With pipefail, a grep that exits on the first match
# can break the writer's pipe and reject a valid profile. Checking the actual
# values also distinguishes a granted entitlement from a disabled one.
python3 - "$APP" "$PROFILE" "$TEAM_ID" "$APP_ID" "$COMM" <<'PY'
import plistlib
import subprocess
import sys
from xml.parsers.expat import ExpatError

app, profile, team, app_id, communication = sys.argv[1:]
required = {
    "com.apple.developer.team-identifier": team,
    "com.apple.application-identifier": app_id,
    communication: True,
}


def fail(message):
    sys.exit(f"verify-macos-bundle: {message}")


def read_plist(label, *command):
    try:
        result = plistlib.loads(subprocess.check_output(command))
    except (subprocess.CalledProcessError, plistlib.InvalidFileException, ExpatError, ValueError):
        fail(f"could not decode {label}")
    if not isinstance(result, dict):
        fail(f"expected a dictionary in {label}")
    return result


def check(label, entitlements):
    if not isinstance(entitlements, dict):
        fail(f"{label} has no entitlement dictionary")
    for key, expected in required.items():
        value = entitlements.get(key)
        if type(value) is not type(expected) or value != expected:
            fail(f"{label} has a missing or incorrect {key}")


decoded = read_plist("embedded profile", "security", "cms", "-D", "-i", profile)
check("embedded profile", decoded.get("Entitlements"))
architectures = subprocess.check_output(
    ["lipo", "-archs", app + "/Contents/MacOS/aria"], text=True
).split()
if not architectures:
    fail("no architectures found in the application")
for arch in architectures:
    label = f"signed entitlements for {arch}"
    signed = read_plist(
        label, "codesign", "-d", "--arch", arch, "--entitlements", "-", "--xml", app
    )
    check(label, signed)
PY

echo "ok: Developer ID signature, Focus entitlements and a matching embedded profile"
