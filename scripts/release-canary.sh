#!/usr/bin/env bash
#
# Post-publish canary for a macOS release: download the published aarch64 DMG,
# verify signing and notarization, then launch the real binary under a
# throwaway HOME until it reports ready. Run by hand after every release.
#
# Usage: scripts/release-canary.sh <version> <work-dir>
#   <version>   e.g. 0.8.6 (no leading v)
#   <work-dir>  a fresh, empty directory for the download and mount point
#   CANARY_TEAM_ID  expected Developer ID team (default 6CF5T9S4B7)
#   CANARY_TIMEOUT_SECONDS  wait for the ready line (default 60)
#
# Also checks that latest.json on the release lists the version for every
# platform. Exits non-zero on the first failed check.
set -euo pipefail

VERSION="${1:?usage: release-canary.sh <version> <work-dir>}"
WORK="${2:?usage: release-canary.sh <version> <work-dir>}"
REPO="5060-Solutions/aria"
TEAM="${CANARY_TEAM_ID:-6CF5T9S4B7}"
TIMEOUT="${CANARY_TIMEOUT_SECONDS:-60}"
READY_LINE='SIP event forwarding started'
DMG="Aria_${VERSION}_aarch64.dmg"

mkdir -p "$WORK"
if [ -n "$(ls -A "$WORK")" ]; then echo "work dir must be empty: $WORK" >&2; exit 2; fi

MNT="$WORK/mnt"
APP_PID=""
cleanup() {
  [ -n "$APP_PID" ] && pkill -f "$MNT/.*/Contents/MacOS/aria" 2>/dev/null || true
  hdiutil detach "$MNT" -quiet 2>/dev/null || true
  rm -f "$WORK/$DMG"
}
trap cleanup EXIT

step() { printf '== %s\n' "$*"; }

step "latest.json lists $VERSION for every platform"
gh release download "v${VERSION}" -R "$REPO" -p latest.json -D "$WORK"
jq -e --arg v "$VERSION" '.version == $v and (.platforms | length > 0) and ([.platforms[] | (.url | length > 0) and (.signature | length > 0)] | all)' "$WORK/latest.json" >/dev/null
# Every platform URL must point at an asset that belongs to this release.
gh api "repos/$REPO/releases/tags/v${VERSION}" -q '.assets[].id' | sort -u >"$WORK/asset-ids.txt"
jq -r '.platforms[].url | split("/") | last' "$WORK/latest.json" | sort -u >"$WORK/manifest-ids.txt"
[ -z "$(comm -13 "$WORK/asset-ids.txt" "$WORK/manifest-ids.txt")" ] || { echo "latest.json points at assets outside v${VERSION}" >&2; exit 1; }
jq -r '.platforms | keys[]' "$WORK/latest.json" | sed 's/^/   platform: /'

step "download $DMG"
gh release download "v${VERSION}" -R "$REPO" -p "$DMG" -D "$WORK"
mkdir -p "$MNT"
hdiutil attach "$WORK/$DMG" -nobrowse -readonly -mountpoint "$MNT" -quiet
APP="$(find "$MNT" -maxdepth 1 -name '*.app' | head -n1)"
[ -n "$APP" ] || { echo "no .app in DMG" >&2; exit 1; }

step "codesign --verify --deep --strict"
codesign --verify --deep --strict --verbose=2 "$APP"
step "codesign -dv (team $TEAM)"
codesign -dv "$APP" 2>&1 | tee "$WORK/dv.txt"
grep -q "TeamIdentifier=$TEAM" "$WORK/dv.txt"
step "spctl"
spctl -a -vv "$APP" 2>&1 | tee "$WORK/spctl.txt"
grep -q 'accepted' "$WORK/spctl.txt"
grep -q 'Notarized Developer ID' "$WORK/spctl.txt"
step "stapler validate"
xcrun stapler validate "$APP"
step "CFBundleShortVersionString"
GOT="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
echo "   $GOT"
[ "$GOT" = "$VERSION" ]
step "entitlements"
codesign -d --entitlements - "$APP" 2>&1 | grep -q 'com.apple.security'
codesign -d --entitlements - "$APP" 2>&1 | grep 'com.apple.security' | sed 's/^/   /'

step "launch with a temporary HOME"
TMPHOME="$(mktemp -d)"
LOG="$WORK/launch.log"
# tauri-plugin-single-instance uses a fixed /tmp socket, so an Aria that is
# already running (for example the developer's own) would swallow this launch
# and the canary would exit at once. Deny this process that one socket so it
# starts as a first instance and never touches the running app's socket.
SB="$WORK/canary.sb"
cat >"$SB" <<'SBEOF'
(version 1)
(allow default)
(deny network-outbound (literal "/private/tmp/com_5060solutions_aria_si.sock"))
(deny file-write* (literal "/private/tmp/com_5060solutions_aria_si.sock"))
SBEOF
HOME="$TMPHOME" sandbox-exec -f "$SB" "$APP/Contents/MacOS/aria" >"$LOG" 2>&1 &
APP_PID=$!
deadline=$((SECONDS + TIMEOUT))
until grep -q "$READY_LINE" "$LOG" 2>/dev/null; do
  if grep -Eq 'panicked|no reactor running' "$LOG"; then echo "panic on startup" >&2; cat "$LOG" >&2; exit 1; fi
  kill -0 "$APP_PID" 2>/dev/null || { echo "process exited early" >&2; cat "$LOG" >&2; exit 1; }
  [ "$SECONDS" -lt "$deadline" ] || { echo "no ready line after ${TIMEOUT}s" >&2; cat "$LOG" >&2; exit 1; }
  sleep 1
done
echo "   ready line seen"
pkill -f "$APP/Contents/MacOS/aria" 2>/dev/null || true
wait "$APP_PID" 2>/dev/null || true
APP_PID=""
rm -rf "$TMPHOME"
echo "CANARY PASSED v${VERSION}"
