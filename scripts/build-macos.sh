#!/usr/bin/env bash
# Build AutoSync.app on the Mac over SSH and install it in /Applications.
# The UI is built here (the Mac has no bun); the Mac needs Rust + cargo-tauri.
# Usage: scripts/build-macos.sh [user@host]          build + install on the Mac
#        scripts/build-macos.sh --zip OUT.zip [host]  build, zip the .app here, no install;
#            also OUT.app.tar.gz (OUT without .zip), the payload of in-app updates
# The host defaults to MAC_HOST, read from ~/.config/autosync/release.env if set there.
set -euo pipefail
cd "$(dirname "$0")/.."
ZIP=
if [ "${1:-}" = "--zip" ]; then ZIP="$2"; shift 2; fi
[ -f ~/.config/autosync/release.env ] && . ~/.config/autosync/release.env
HOST="${1:-${MAC_HOST:-}}"
[ -n "$HOST" ] || { echo "No Mac host: pass user@host or set MAC_HOST in ~/.config/autosync/release.env" >&2; exit 1; }
REMOTE='~/autosync-build'

(cd ui && bun install --frozen-lockfile && bun run build)
rsync -az --delete \
  --exclude target --exclude node_modules --exclude 'src-tauri/gen/android' --exclude .git --exclude dist-android \
  ./ "$HOST:autosync-build/"

ssh "$HOST" bash -s <<REMOTE_SCRIPT
set -euo pipefail
export PATH=\$HOME/.cargo/bin:/opt/homebrew/bin:\$PATH
cd $REMOTE/src-tauri
CARGO_TARGET_DIR=../target cargo tauri build --bundles app --config '{"build":{"beforeBuildCommand":""}}'
APP=../target/release/bundle/macos/AutoSync.app
if [ -n "$ZIP" ]; then
  rm -f ../AutoSync-macos.zip
  ditto -c -k --keepParent "\$APP" ../AutoSync-macos.zip
  # In-app updates (tauri-plugin-updater) take a .tar.gz of the .app.
  # No AppleDouble ._ files or xattrs: the updater would unpack them next to the app.
  COPYFILE_DISABLE=1 tar --no-mac-metadata --no-xattrs -czf ../AutoSync-macos.app.tar.gz -C "\$(dirname "\$APP")" AutoSync.app
  rm -rf ../target/release/build ../target/release/deps ../target/release/incremental
  exit 0
fi
osascript -e 'quit app "AutoSync"' 2>/dev/null || true
rm -rf /Applications/AutoSync.app
cp -R "\$APP" /Applications/
# Self-built, unsigned: clear the quarantine flag so Gatekeeper lets it open.
xattr -dr com.apple.quarantine /Applications/AutoSync.app 2>/dev/null || true
# Free disk space: keep only the final app.
rm -rf ../target/release/build ../target/release/deps ../target/release/incremental
echo "Installed /Applications/AutoSync.app"
open /Applications/AutoSync.app
REMOTE_SCRIPT
if [ -n "$ZIP" ]; then
  mkdir -p "$(dirname "$ZIP")"
  scp -q "$HOST:autosync-build/AutoSync-macos.zip" "$ZIP"
  scp -q "$HOST:autosync-build/AutoSync-macos.app.tar.gz" "$(dirname "$ZIP")/$(basename "$ZIP" .zip).app.tar.gz"
  echo "Built $ZIP ($(du -h "$ZIP" | cut -f1))"
fi
