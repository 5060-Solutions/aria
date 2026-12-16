#!/bin/sh
# Run SIP loopback and desktop tests without access to physical devices.
# Cargo's target runner wraps only test binaries, never the shipped app.
set -eu
cd "$(dirname "$0")/../src-tauri"
if [ "$(uname -s)" != Darwin ] || [ ! -x /usr/bin/sandbox-exec ]; then
    echo 'This test runner requires macOS with sandbox-exec.' >&2
    exit 1
fi

tmp=$(mktemp -d /tmp/aria-test.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/no-devices.sb" <<'POLICY'
(version 1)
(allow default)
(deny device-microphone device-camera)
(deny mach-lookup (global-name "com.apple.audio.coreaudiod") (global-name "com.apple.audio.audiohald"))
POLICY
runner="/usr/bin/sandbox-exec -f $tmp/no-devices.sb"
export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER="$runner"
export CARGO_TARGET_X86_64_APPLE_DARWIN_RUNNER="$runner"
cargo test --locked --features ai-summaries "$@"
