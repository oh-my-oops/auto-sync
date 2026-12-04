#!/usr/bin/env bash
# Phát hành AutoSync (theo kiểu scripts/release.sh của vgo):
#   test → tăng version → commit + tag → build Linux (.deb/.rpm/.AppImage), Windows (bộ cài
#   -setup.exe), macOS (.app.zip + .app.tar.gz, build trên Mac qua SSH), Android (.apk)
#   → ký các gói cập nhật + latest.json (cập nhật OTA trong app) → push → GitHub Release
#   → kho chung https://pkg.ohmyoops.org (pacman + apt + dnf, scripts/publish-pkgs.sh).
#
#   scripts/release.sh [patch|minor|major|vX.Y.Z] [--dry-run] [--tag-only] [--no-apk] [--no-mac] [--no-win] [--no-pkg] [-y]
#   scripts/release.sh --from-tag vX.Y.Z [--dry-run] [--no-apk] [--no-mac] [--no-win] [--no-pkg]
#
#   patch (mặc định) 0.1.0 → 0.1.1 · minor → 0.2.0 · major → 1.0.0 · hoặc ghi rõ vX.Y.Z
#   --dry-run  chỉ build + kiểm từ cây làm việc hiện tại; không commit, tag, push, đăng gì
#   --tag-only chỉ tăng version, commit, tag rồi push (vài giây); CI test + build + đăng
#   --from-tag test + build + đăng Release + kho gói cho tag vX.Y.Z đã có, HEAD phải đứng
#              đúng ở tag đó. Workflow .github/workflows/release.yml chạy cái này khi có tag v* mới.
#   --no-apk   không build APK Android
#   --no-mac   không build bản macOS (Mac tắt / không SSH được)
#   --no-win   không build bản Windows
#   --no-pkg   không đưa gói Linux lên kho pkg.ohmyoops.org
#   -y         không hỏi xác nhận
#
# Cách phát hành thường ngày: `scripts/release.sh patch --tag-only` trên máy mình, runner
# tự host (label home) thấy tag thì build mọi bản (Mac phải bật để SSH vào được) + đăng.
#
# Ghi chú phát hành: nếu CHANGELOG.md có mục "## vX.Y.Z" thì dùng làm nội dung release,
# không có thì GitHub tự sinh từ danh sách commit.
set -euo pipefail

REPO=oh-my-oops/auto-sync
# Máy Mac để build bản macOS: MAC_HOST=user@host, đặt trong ~/.config/autosync/release.env.
[[ -f ~/.config/autosync/release.env ]] && . ~/.config/autosync/release.env
MAC_HOST=${MAC_HOST:-}
CONF=src-tauri/tauri.conf.json

RED='\033[0;31m' GREEN='\033[0;32m' YELLOW='\033[1;33m' CYAN='\033[0;36m' NC='\033[0m'
info() { echo -e "${CYAN}▸${NC} $*"; }
ok()   { echo -e "${GREEN}✓${NC} $*"; }
warn() { echo -e "${YELLOW}!${NC} $*"; }
fail() {
  echo -e "${RED}✗${NC} $*" >&2
  # In CI the job log is all anyone sees: show the end of the build log too.
  if (( ${FROM_TAG:-0} )) && [[ -f ${LOG:-} ]]; then tail -n 80 "$LOG" >&2; fi
  exit 1
}

BUMP=patch DRY=0 NO_APK=0 NO_MAC=0 NO_WIN=0 NO_PKG=0 YES=0 TAG_ONLY=0 FROM_TAG=0
for a in "$@"; do
  case "$a" in
    patch|minor|major|v[0-9]*.[0-9]*.[0-9]*) BUMP=$a ;;
    --dry-run) DRY=1 ;;
    --tag-only) TAG_ONLY=1 ;;
    --from-tag) FROM_TAG=1 YES=1 ;;
    --no-apk) NO_APK=1 ;;
    --no-mac) NO_MAC=1 ;;
    --no-win) NO_WIN=1 ;;
    --no-pkg) NO_PKG=1 ;;
    -y)       YES=1 ;;
    *) fail "Tham số lạ: $a (xem đầu file scripts/release.sh)" ;;
  esac
done

(( TAG_ONLY && FROM_TAG )) && fail "--tag-only và --from-tag không đi chung được"
(( TAG_ONLY && DRY )) && fail "--tag-only và --dry-run không đi chung được"
if (( FROM_TAG )) && [[ $BUMP != v* ]]; then fail "--from-tag cần tag dạng vX.Y.Z"; fi

cd "$(git rev-parse --show-toplevel)"
export PATH="$PATH:$HOME/.cargo/bin"

# ── Kiểm tra trước ───────────────────────────────────────────────────
for c in git cargo bun jq; do
  command -v "$c" >/dev/null || fail "Thiếu lệnh: $c"
done
# Khoá ký bản cập nhật OTA: khoá công khai nằm trong tauri.conf.json, app đã cài chỉ nhận
# bản ký bằng khoá này. Mất khoá thì các máy phải tự cài lại bản mới bằng tay.
UPD_KEY=~/.config/autosync/updater.key
# --tag-only builds nothing here: the runner checks its own tools when it runs --from-tag.
if (( ! TAG_ONLY )); then
  [[ -f $UPD_KEY ]] || fail "Thiếu khoá ký bản cập nhật $UPD_KEY (không tạo khoá mới: app đã cài sẽ từ chối bản ký bằng khoá khác)"
  (( NO_WIN )) || command -v cargo-xwin >/dev/null ||
    fail "Thiếu cargo-xwin để build bản Windows (cargo install --locked cargo-xwin), hoặc chạy với --no-win"
  (( NO_APK )) || [[ -f ~/.config/autosync/release.jks ]] ||
    fail "Thiếu khoá ký APK ~/.config/autosync/release.jks (bản cài sẵn trên máy sẽ không cập nhật được nếu đổi khoá), hoặc chạy với --no-apk"
  (( NO_MAC )) || [[ -n $MAC_HOST ]] ||
    fail "Chưa đặt MAC_HOST=user@host trong ~/.config/autosync/release.env, hoặc chạy với --no-mac"
  NO_MAC_HINT="hoặc chạy với --no-mac"
  # CI never skips the Mac on its own: a release without the macOS build would break OTA there.
  if (( FROM_TAG )); then NO_MAC_HINT="bật Mac lên rồi chạy lại job (Re-run jobs) trên GitHub Actions"; fi
  (( NO_MAC )) || ssh -o BatchMode=yes -o ConnectTimeout=10 "$MAC_HOST" true 2>/dev/null ||
    fail "Không SSH được vào Mac ($MAC_HOST), $NO_MAC_HINT"
  if (( ! NO_PKG )); then
    command -v makepkg >/dev/null || fail "Thiếu makepkg để dựng gói Arch, hoặc chạy với --no-pkg"
    command -v podman >/dev/null || command -v docker >/dev/null ||
      fail "Cần podman hoặc docker để cài thử gói từng distro, hoặc chạy với --no-pkg"
    OMO=${OMO_PACKAGING:-$HOME/Projects/vgo/packaging}
    gpg --list-secret-keys "$(cat "$OMO/repo/signing-key.fpr" 2>/dev/null)" >/dev/null 2>&1 ||
      fail "Không có khoá GPG ký kho (hoặc không thấy $OMO), hoặc chạy với --no-pkg"
    (( DRY )) || [[ -r ~/.config/oh-my-oops/r2.env ]] || fail "Thiếu ~/.config/oh-my-oops/r2.env (khoá R2), hoặc chạy với --no-pkg"
  fi
fi
if (( FROM_TAG )); then
  # CI checks out the tag itself (detached HEAD): build exactly that commit.
  [[ $(git rev-parse HEAD) == $(git rev-parse -q --verify "$BUMP^{commit}") ]] ||
    fail "HEAD không đứng ở tag $BUMP"
  if (( ! DRY )); then
    command -v gh >/dev/null || fail "Thiếu gh (GitHub CLI)"
    gh auth status >/dev/null 2>&1 || fail "gh chưa đăng nhập (CI: đặt GH_TOKEN)"
  fi
elif (( ! DRY )); then
  if (( ! TAG_ONLY )); then
    command -v gh >/dev/null || fail "Thiếu gh (GitHub CLI)"
    gh auth status >/dev/null 2>&1 || fail "gh chưa đăng nhập: gh auth login"
  fi
  [[ $(git rev-parse --abbrev-ref HEAD) == main ]] || fail "Phải đứng ở nhánh main"
  if [[ -n $(git status --porcelain --untracked-files=no) ]]; then
    git status --short --untracked-files=no
    fail "Còn thay đổi chưa commit (file ở trên). Commit hoặc stash trước."
  fi
  git fetch -q origin main
  git merge-base --is-ancestor origin/main HEAD || fail "main đang thiếu commit của origin/main: git pull trước"
fi

# ── Tính version ─────────────────────────────────────────────────────
APP_VER=$(jq -r .version "$CONF")
LATEST_TAG=$(git tag -l 'v*' --sort=-v:refname | head -1)
if (( FROM_TAG )); then
  NUM=${BUMP#v}
  [[ $APP_VER == "$NUM" ]] || fail "Tag $BUMP nhưng $CONF ghi version $APP_VER (tag phải do --tag-only tạo)"
  LATEST_TAG=$BUMP
elif [[ -z $LATEST_TAG && $BUMP == patch ]]; then
  NUM=$APP_VER   # bản phát hành đầu tiên: giữ version hiện tại
else
  BASE=$(printf '%s\n%s\n' "${LATEST_TAG#v}" "$APP_VER" | grep . | sort -V | tail -1)
  IFS=. read -r MA MI PA <<<"$BASE"
  case "$BUMP" in
    patch) NUM="$MA.$MI.$((PA + 1))" ;;
    minor) NUM="$MA.$((MI + 1)).0" ;;
    major) NUM="$((MA + 1)).0.0" ;;
    v*)    NUM=${BUMP#v} ;;
  esac
fi
NEW=v$NUM
if (( ! DRY && ! FROM_TAG )); then
  git rev-parse -q --verify "refs/tags/$NEW" >/dev/null && fail "Tag $NEW đã có"
  [[ -z $(git ls-remote --tags origin "refs/tags/$NEW") ]] || fail "Tag $NEW đã có trên origin"
fi
# Android versionCode do Tauri tự tính từ version: major*1000000 + minor*1000 + patch.
IFS=. read -r VMA VMI VPA <<<"$NUM"
CODE=$((VMA * 1000000 + VMI * 1000 + VPA))

echo
echo -e "  ${CYAN}Kế hoạch phát hành${NC}$( ((DRY)) && echo ' (chạy thử, không đăng gì)')"
echo    "  ─────────────────────────────────────"
echo -e "  Version:  ${LATEST_TAG:-chưa có tag} (app $APP_VER) → ${GREEN}$NEW${NC}  (Android versionCode $CODE)"
echo    "  GitHub:   https://github.com/$REPO/releases/tag/$NEW"
if (( TAG_ONLY )); then
echo    "  Build:    CI (runner home) test + build + đăng sau khi push tag"
else
echo    "  Linux:    .deb .rpm .AppImage"
echo    "  Windows:  $( ((NO_WIN)) && echo bỏ qua || echo -setup.exe)"
echo    "  macOS:    $( ((NO_MAC)) && echo bỏ qua || echo ".app.zip + .app.tar.gz (build trên $MAC_HOST)")"
echo    "  OTA:      latest.json (các máy đã cài tự thấy bản mới)"
echo    "  Android:  $( ((NO_APK)) && echo bỏ qua || echo .apk)"
echo    "  Kho gói:  $( ((NO_PKG)) && echo bỏ qua || echo "pkg.ohmyoops.org (arch, ubuntu24.04/26.04, debian13, fedora45)")"
fi
echo    "  ─────────────────────────────────────"
if (( ! YES )); then
  read -rp "Làm tiếp? (y/N) " r
  [[ $r =~ ^[Yy]$ ]] || exit 0
fi

# ── Test (--tag-only leaves it to CI) ────────────────────────────────
if (( ! TAG_ONLY )); then
  info "Chạy scripts/test.sh…"
  LOG=/tmp/autosync-release-test.log
  scripts/test.sh >"$LOG" 2>&1 || fail "Test lỗi, xem $LOG"
  ok "Test qua"
fi

# ── Tăng version, commit, tag (huỷ lại nếu bước sau lỗi trước khi push) ──
PUSHED=0 TAGGED=0 COMMITTED=0
rollback() {
  (( TAGGED && ! PUSHED )) || return 0
  warn "Có lỗi trước khi push: xoá tag $NEW$( ((COMMITTED)) && echo ' và bỏ commit phát hành') (thay đổi version vẫn giữ trong cây làm việc)."
  git tag -d "$NEW" >/dev/null 2>&1 || true
  (( COMMITTED )) && git reset -q --soft HEAD~1 || true
}
trap rollback EXIT

if (( ! DRY && ! FROM_TAG )); then
  if [[ $NUM != "$APP_VER" ]]; then
    python3 - "$NUM" <<'PY'
import json, re, sys
v = sys.argv[1]
def sub(path, pat, rep, count=1):
    s = open(path).read()
    s2, n = re.subn(pat, rep, s, count=count, flags=re.M)
    assert n == count, f"{path}: không tìm thấy chỗ ghi version"
    open(path, "w").write(s2)
sub("src-tauri/tauri.conf.json", r'^(  "version": )"[^"]*"', rf'\g<1>"{v}"')
sub("src-tauri/Cargo.toml", r'^(version = )"[^"]*"', rf'\g<1>"{v}"')
sub("src-tauri/Cargo.lock", r'(name = "autosync-app"\nversion = )"[^"]*"', rf'\g<1>"{v}"')
sub("ui/package.json", r'^(  "version": )"[^"]*"', rf'\g<1>"{v}"')
PY
    git add src-tauri/tauri.conf.json src-tauri/Cargo.toml src-tauri/Cargo.lock ui/package.json
    git commit -q -m "Release $NEW"
    COMMITTED=1
  fi
  git tag -a "$NEW" -m "AutoSync $NEW"
  TAGGED=1
  ok "Tag $NEW$( ((COMMITTED)) && echo ' + commit đổi version') (chưa push)"
fi

if (( TAG_ONLY )); then
  info "Push main + tag $NEW…"
  git push -q origin main
  git push -q origin "$NEW"
  PUSHED=1
  trap - EXIT
  echo
  ok "Đã push tag $NEW — CI test + build + đăng Release (Mac phải bật):"
  echo "  https://github.com/$REPO/actions/workflows/release.yml"
  exit 0
fi

# ── Build ────────────────────────────────────────────────────────────
OUT=dist/$NEW
rm -rf "$OUT" && mkdir -p "$OUT"
ASSETS=()
LOG=$OUT/build.log

info "Build Linux (.deb .rpm .AppImage)…"
(cd ui && bun install --frozen-lockfile) >>"$LOG" 2>&1 || fail "bun install lỗi, xem $LOG"
(cd src-tauri && bunx @tauri-apps/cli@2 build --bundles deb,rpm,appimage) >>"$LOG" 2>&1 ||
  fail "Build Linux lỗi, xem $LOG"
B=src-tauri/target/release/bundle
for f in "$B"/deb/*_"$NUM"_*.deb "$B"/rpm/*-"$NUM"-*.rpm "$B"/appimage/*_"$NUM"_*.AppImage; do
  [[ -f $f ]] || fail "Không thấy gói Linux $f"
  ext=${f##*.}
  dst=$OUT/AutoSync-$NEW-linux-x86_64.$ext
  cp "$f" "$dst" && ASSETS+=("$dst")
done
ok "Linux: ${#ASSETS[@]} gói"

if (( ! NO_WIN )); then
  info "Build Windows (cargo-xwin)…"
  scripts/build-windows.sh "$OUT/AutoSync-$NEW-windows-x64-setup.exe" >>"$LOG" 2>&1 || fail "Build Windows lỗi, xem $LOG"
  ASSETS+=("$OUT/AutoSync-$NEW-windows-x64-setup.exe")
  ok "Windows: AutoSync-$NEW-windows-x64-setup.exe"
fi

if (( ! NO_MAC )); then
  info "Build macOS trên $MAC_HOST (vài phút)…"
  scripts/build-macos.sh --zip "$OUT/AutoSync-$NEW-macos-arm64.zip" "$MAC_HOST" >>"$LOG" 2>&1 ||
    fail "Build macOS lỗi, xem $LOG"
  ASSETS+=("$OUT/AutoSync-$NEW-macos-arm64.zip" "$OUT/AutoSync-$NEW-macos-arm64.app.tar.gz")
  ok "macOS: AutoSync-$NEW-macos-arm64.zip + .app.tar.gz"
fi

if (( ! NO_APK )); then
  info "Build APK Android (vài phút)…"
  scripts/build-android.sh --no-install >>"$LOG" 2>&1 || fail "Build APK lỗi, xem $LOG"
  BT=$(ls -d "${ANDROID_HOME:-$HOME/Android/Sdk}"/build-tools/* | sort -V | tail -1)
  WANT=$( ((DRY)) && echo "$APP_VER" || echo "$NUM")
  BADGING=$("$BT/aapt2" dump badging dist-android/AutoSync-arm64.apk 2>/dev/null)
  [[ $BADGING == *"versionName='$WANT'"* ]] || fail "APK vừa build không phải bản $WANT"
  cp dist-android/AutoSync-arm64.apk "$OUT/AutoSync-$NEW-android-arm64.apk"
  ASSETS+=("$OUT/AutoSync-$NEW-android-arm64.apk")
  ok "Android: AutoSync-$NEW-android-arm64.apk"
fi

# ── Cập nhật OTA: ký từng gói, ghi latest.json ───────────────────────
# Khoá tìm theo {os}-{arch}-{kiểu gói}: Linux chỉ có AppImage (cài từ kho gói thì
# pacman/apt/dnf cập nhật), Windows bộ cài NSIS, macOS .app.tar.gz; Android là của app.
NOTES=$OUT/notes.md
: >"$NOTES"
if [[ -f CHANGELOG.md ]]; then
  awk -v h="## $NEW" 'index($0, h) == 1 {on = 1; next} on && /^## v/ {exit} on' CHANGELOG.md >"$NOTES"
fi
info "Ký gói cập nhật + latest.json…"
URL=https://github.com/$REPO/releases/download/$NEW
mkdir -p "$OUT/sig"
jq -n --arg v "$NUM" --rawfile notes "$NOTES" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  '{version: $v, notes: ($notes | sub("^\\s+"; "") | sub("\\s+$"; "")), pub_date: $date, platforms: {}}' >"$OUT/latest.json"
add_platform() { # key file
  [[ -f $2 ]] || return 0
  bunx @tauri-apps/cli@2 signer sign -f "$UPD_KEY" -p "" "$2" >>"$LOG" 2>&1 || fail "Ký $2 lỗi, xem $LOG"
  mv "$2.sig" "$OUT/sig/"
  jq --arg k "$1" --arg url "$URL/$(basename "$2")" --rawfile sig "$OUT/sig/$(basename "$2").sig" \
    '.platforms[$k] = {url: $url, signature: $sig}' "$OUT/latest.json" >"$OUT/latest.json.tmp"
  mv "$OUT/latest.json.tmp" "$OUT/latest.json"
}
add_platform linux-x86_64-appimage "$OUT/AutoSync-$NEW-linux-x86_64.AppImage"
add_platform windows-x86_64-nsis "$OUT/AutoSync-$NEW-windows-x64-setup.exe"
add_platform darwin-aarch64-app "$OUT/AutoSync-$NEW-macos-arm64.app.tar.gz"
add_platform android-aarch64 "$OUT/AutoSync-$NEW-android-arm64.apk"
ok "latest.json: $(jq -r '.platforms | keys | join(", ")' "$OUT/latest.json")"
(cd "$OUT" && sha256sum AutoSync-* >SHA256SUMS)
ASSETS+=("$OUT/latest.json" "$OUT/SHA256SUMS")

if (( ! NO_PKG )); then
  info "Dựng gói distro + cài thử trong container…"
  scripts/publish-pkgs.sh "$NEW" --dry-run >>"$LOG" 2>&1 || fail "Gói distro lỗi, xem $LOG"
  ok "Gói distro cài thử được"
fi

if (( DRY )); then
  trap - EXIT
  echo
  ok "Chạy thử xong, không đăng gì. File ở $OUT:"
  ls -lh "$OUT" | tail -n +2
  exit 0
fi

# ── Push + GitHub Release ────────────────────────────────────────────
if (( ! FROM_TAG )); then
  info "Push main + tag $NEW…"
  git push -q origin main
  git push -q origin "$NEW"
  PUSHED=1
fi
trap - EXIT

NOTE_ARGS=(--generate-notes)
[[ -s $NOTES ]] && NOTE_ARGS=(--notes-file "$NOTES")
gh release create "$NEW" "${ASSETS[@]}" --repo "$REPO" --title "AutoSync $NEW" "${NOTE_ARGS[@]}"
ok "GitHub Release $NEW"

if (( ! NO_PKG )); then
  info "Đưa gói lên kho pkg.ohmyoops.org…"
  scripts/publish-pkgs.sh "$NEW" >>"$LOG" 2>&1 || fail "Đẩy kho lỗi, xem $LOG (GitHub Release đã xong)"
  ok "Kho https://pkg.ohmyoops.org có auto-sync $NUM"
fi

echo
echo -e "  ${GREEN}Phát hành $NEW xong${NC}"
echo    "  Release:  https://github.com/$REPO/releases/tag/$NEW"
