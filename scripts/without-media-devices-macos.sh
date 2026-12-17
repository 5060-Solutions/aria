#!/bin/sh
# Run Cargo test binaries without access to physical input/output.
set -eu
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
export ARIA_TEST_NO_MEDIA_DEVICES=1
if [ "${1:-}" = --whole-command ]; then
    # Include fixture preparation and external decoders in the sandbox.
    # macOS disallows applying a second sandbox to a child.
    shift
    unset CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER CARGO_TARGET_X86_64_APPLE_DARWIN_RUNNER
    /usr/bin/sandbox-exec -f "$tmp/no-devices.sb" "$@"
    exit
fi
export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER="$runner"
export CARGO_TARGET_X86_64_APPLE_DARWIN_RUNNER="$runner"
"$@"
