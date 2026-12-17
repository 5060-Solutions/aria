#!/bin/sh
# Run SIP loopback and desktop tests without access to physical devices.
# Cargo's target runner wraps only test binaries, never the shipped app.
set -eu
cd "$(dirname "$0")/../src-tauri"
exec ../scripts/without-media-devices-macos.sh cargo test --locked --features ai-summaries "$@"
