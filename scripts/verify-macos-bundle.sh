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
echo "$SIG" | grep -q "Authority=Developer ID Application: .*($TEAM_ID)" \
  || fail "not signed by a Developer ID Application identity of team $TEAM_ID"

ENT="$(codesign -d --entitlements - --xml "$APP" 2>/dev/null)"
for want in "$COMM" "com.apple.application-identifier" "com.apple.developer.team-identifier" "$APP_ID"; do
  echo "$ENT" | grep -q "$want" || fail "the signed entitlements lack $want"
done

PROFILE="$APP/Contents/embedded.provisionprofile"
[ -f "$PROFILE" ] || fail "restricted entitlements are signed in but $PROFILE is missing"
DECODED="$(security cms -D -i "$PROFILE")" || fail "the embedded profile does not decode"
for want in "$COMM" "com.apple.application-identifier" "com.apple.developer.team-identifier" "$APP_ID"; do
  echo "$DECODED" | grep -q "$want" || fail "the embedded profile lacks $want"
done

echo "ok: Developer ID signature, Focus entitlements and a matching embedded profile"
