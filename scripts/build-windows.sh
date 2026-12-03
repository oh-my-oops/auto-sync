#!/usr/bin/env bash
# Cross-compile the AutoSync installer for Windows (x64) on Linux with cargo-xwin.
# NSIS installer (needed by in-app updates); makensis runs in a container
# (scripts/tools/makensis). The installer opens the firewall ports (windows/hooks.nsh).
# Needs: rustup target x86_64-pc-windows-msvc, cargo install cargo-xwin, clang/lld, podman.
# Usage: scripts/build-windows.sh [OUT-setup.exe]   (default dist/AutoSync-windows-x64-setup.exe)
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-dist/AutoSync-windows-x64-setup.exe}"
export PATH="$PWD/scripts/tools:$PATH:$HOME/.cargo/bin"
command -v cargo-xwin >/dev/null || { echo "Missing cargo-xwin: cargo install --locked cargo-xwin" >&2; exit 1; }

(cd ui && bun install --frozen-lockfile)
(cd src-tauri && bunx @tauri-apps/cli@2 build --runner cargo-xwin --target x86_64-pc-windows-msvc --bundles nsis)
VER=$(jq -r .version src-tauri/tauri.conf.json)
mkdir -p "$(dirname "$OUT")"
cp "src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/AutoSync_$VER"_x64-setup.exe "$OUT"
echo "Built $OUT ($(du -h "$OUT" | cut -f1))"
