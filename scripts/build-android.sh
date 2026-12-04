#!/usr/bin/env bash
# Build a signed release APK (arm64) and install it on every device adb sees.
# The signing key lives outside the repo: ~/.config/autosync/release.jks
# Usage: scripts/build-android.sh [--no-install]
set -euo pipefail
cd "$(dirname "$0")/.."

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
# Same JDK as the shell rc sets (Android Studio's JBR); CI jobs do not read ~/.bashrc.
export JAVA_HOME="${JAVA_HOME:-/opt/android-studio/jbr}"
# NDK r28+ links with 16 KB pages (needed on Android 15+ devices).
export NDK_HOME="${NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
BT="$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)"

KEYDIR=~/.config/autosync
KS=$KEYDIR/release.jks
if [ ! -f "$KS" ]; then
  mkdir -p "$KEYDIR" && chmod 700 "$KEYDIR"
  head -c 18 /dev/urandom | base64 | tr -d '/+=' > "$KEYDIR/keystore.pass"
  chmod 600 "$KEYDIR/keystore.pass"
  keytool -genkeypair -keystore "$KS" -storepass "$(cat "$KEYDIR/keystore.pass")" \
    -alias autosync -keyalg EC -groupname secp256r1 -validity 10000 -dname "CN=AutoSync" >/dev/null
  echo "Created signing key $KS (back it up: updates need the same key)"
fi
PASS="$(cat "$KEYDIR/keystore.pass")"

(cd ui && bun install --frozen-lockfile)
(cd src-tauri && bunx @tauri-apps/cli@2 android build --apk --target aarch64)

OUT=src-tauri/gen/android/app/build/outputs/apk/universal/release
UNSIGNED=$OUT/app-universal-release-unsigned.apk
APK=dist-android/AutoSync-arm64.apk
mkdir -p dist-android
"$BT/zipalign" -P 16 -f 4 "$UNSIGNED" "$APK.aligned"
"$BT/apksigner" sign --ks "$KS" --ks-pass "pass:$PASS" --ks-key-alias autosync --out "$APK" "$APK.aligned"
rm -f "$APK.aligned" "$APK.idsig"
echo "Signed $APK ($(du -h "$APK" | cut -f1))"
[ "${1:-}" = "--no-install" ] && exit 0

for s in $(adb devices | awk 'NR>1 && $2=="device" {print $1}'); do
  echo "== $s ($(adb -s "$s" shell getprop ro.product.model | tr -d '\r'))"
  if ! adb -s "$s" install -r "$APK" 2>/tmp/autosync-install.err; then
    if grep -q UPDATE_INCOMPATIBLE /tmp/autosync-install.err; then
      echo "   signed with another key (debug build): reinstalling, pairings on this device are reset"
      adb -s "$s" uninstall tech.autosync.app >/dev/null
      adb -s "$s" install "$APK"
    else
      cat /tmp/autosync-install.err; exit 1
    fi
  fi
  # Android 17+: allow LAN access up front (the app also asks on first start).
  adb -s "$s" shell pm grant tech.autosync.app android.permission.ACCESS_LOCAL_NETWORK 2>/dev/null || true
  adb -s "$s" shell am start -n tech.autosync.app/.MainActivity >/dev/null
done
