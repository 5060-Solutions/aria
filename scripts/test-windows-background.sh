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

# Git Bash puts its unrelated /usr/bin/link.exe ahead of Visual Studio.
# Prefer the linker next to the compiler selected by msvc-dev-cmd, for
# both Cargo's host build scripts and the Windows test executable.
cl="$(command -v cl.exe)" || {
  echo "Expected an active Visual Studio developer environment." >&2
  exit 3
}
msvc_bin="$(dirname "$cl")"
if [[ ! -x "$msvc_bin/link.exe" ]]; then
  echo "No MSVC linker beside cl.exe." >&2
  exit 3
fi
export PATH="$msvc_bin:$PATH"

log="$(mktemp)"
trap 'rm -f "$log"' EXIT
cargo test --color never --locked --lib --release --target "$target" --features ai-summaries \
  desktop_context::windows_tests::background_checks_start_no_processes -- --exact | tee "$log"
grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log" || {
  echo "The Windows background process test did not run successfully." >&2
  exit 1
}
