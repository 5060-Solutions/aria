#!/usr/bin/env bash
# Run against the same sources, private kit and release profile as the installer.
# An empty test filter succeeds in Cargo, so also check the number that ran.
set -euo pipefail
cd "$(dirname "$0")/../src-tauri"
target="${1:?expected a Windows target triple}"
case "$target" in
  *-pc-windows-msvc) ;;
  *) echo "Expected a Windows MSVC target" >&2; exit 2 ;;
esac
log="$(mktemp)"
trap 'rm -f "$log"' EXIT
cargo test --color never --locked --lib --release --target "$target" --features ai-summaries \
  desktop_context::windows_tests::background_checks_start_no_processes -- --exact | tee "$log"
grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log" || {
  echo "The Windows background process test did not run successfully." >&2
  exit 1
}
