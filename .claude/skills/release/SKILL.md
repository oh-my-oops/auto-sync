---
name: release
description: Cut an AutoSync release — write the CHANGELOG section, then run scripts/release.sh (tests, version bump, tag, Linux .deb/.rpm/.AppImage, Windows -setup.exe, macOS .app.zip + .app.tar.gz built on the Mac over SSH, Android .apk, signed latest.json for in-app updates, GitHub Release) and verify the result. Use when the user asks to "release", "cắt release", "phát hành AutoSync", or invokes /release.
---

# Release AutoSync

`scripts/release.sh` does the mechanical work. This skill adds what a script cannot: the
release notes, the go/no-go check with the user, and the verification afterwards.

## Inputs

`patch` (default), `minor`, `major`, or an explicit `vX.Y.Z`. The base version is the higher
of the latest `v*` tag and `version` in `src-tauri/tauri.conf.json`. With no tag yet, `patch`
releases the current version as is.

## 1. Pre-flight (stop on any failure, show the fix)

Run in parallel:

- `git rev-parse --abbrev-ref HEAD` → must be `main`.
- `git status --short --untracked-files=no` → must be empty. Work in progress is the user's;
  never commit or stash it on their behalf — ask.
- `gh auth status`.
- `. ~/.config/autosync/release.env && ssh -o BatchMode=yes "$MAC_HOST" true` → the Mac must
  answer, else offer `--no-mac`. `MAC_HOST=user@host` lives only in that local file, never in git.
- `~/.config/autosync/release.jks` exists. Never change the signing key: installed apps only
  update when the APK is signed with the same key. Never print `keystore.pass`.
- `~/.config/autosync/updater.key` exists (in-app updates). Its public key is in
  `src-tauri/tauri.conf.json`; never generate a new one and never print the private key.
- Windows installer: `podman` works (makensis runs in a container, `scripts/tools/makensis`).
- Package repo (skip with `--no-pkg`): GPG key "oh-my-oops packages" on this machine,
  `~/.config/oh-my-oops/r2.env` readable (never print it), `~/Projects/vgo/packaging` present.
- On the CachyOS PC, turn crash logging on before any cargo build (PPM memory
  "cachyos-hard-crash-2026-11-27-crash-logging").

## 2. Plan + confirm

Compute the target version, list `git log <last tag or first commit>..HEAD --oneline`, and
show a one-line plan (`v0.1.0 → v0.1.1 (patch): GitHub Release, Linux + Windows + macOS + APK`).
Wait for the user's yes before touching any file. Publishing is outward-facing.

## 3. CHANGELOG

Prepend to `CHANGELOG.md`:

```markdown
## vX.Y.Z [YYYY-MM-DD]

<1–2 sentences, Vietnamese, plain words: what users get>

### Thêm
### Sửa
### Khác
```

Read the diffs (`git show <sha>`), not just commit subjects. Write for users, not devs.
Commit it alone: `git commit -m "CHANGELOG vX.Y.Z" CHANGELOG.md`.

## 4. Dry run, then the real run

```sh
scripts/release.sh vX.Y.Z --dry-run -y    # builds everything into dist/vX.Y.Z, publishes nothing
scripts/release.sh vX.Y.Z -y              # the real release
```

Run both in the background (the whole build takes ~15 min) wrapped in
`systemd-run --user --scope -p MemoryMax=12G`. Build output goes to `dist/vX.Y.Z/build.log`.
If the real run fails before pushing, the script removes the tag and undoes the release
commit by itself; fix and rerun.

## 5. Verify (every time)

- `gh release view vX.Y.Z --repo oh-my-oops/auto-sync --json assets,body` → assets
  `AutoSync-vX.Y.Z-linux-x86_64.{deb,rpm,AppImage}`, `-windows-x64-setup.exe`,
  `-macos-arm64.zip`, `-macos-arm64.app.tar.gz`, `-android-arm64.apk`, `latest.json`,
  `SHA256SUMS`; body is the CHANGELOG section.
- `curl -sL https://github.com/oh-my-oops/auto-sync/releases/latest/download/latest.json | jq '.version, (.platforms | keys)'`
  → the new version and `android-aarch64, darwin-aarch64-app, linux-x86_64-appimage, windows-x86_64-nsis`.
- The script already checked the APK's `versionName`, installed every distro package in a
  container, and checked that the apt index on pkg.ohmyoops.org lists the new version.

## Final report

Short: tag, release URL, asset list with sizes, and how to install:
- Linux: from https://pkg.ohmyoops.org (`pacman -Syu` / `apt upgrade` / `dnf upgrade` once the
  repo is added), or the `.deb` / `.rpm` / `.AppImage` from the release page.
- Windows: run the `-setup.exe` (it opens the firewall ports itself).
- Already installed (a version with in-app updates): Cài đặt → Cập nhật, or the banner.
- macOS: unzip, move to Applications, then `xattr -dr com.apple.quarantine /Applications/AutoSync.app`
  (the app is not signed by Apple).
- Android: install the `.apk` (same signing key, so it updates in place).

Offer one follow-up at most (e.g. install the new build on the test devices).

## Never

- Never commit `dist/`, `dist-android/` or APKs to git.
- Never run without the user's yes, and never with `--no-verify` or a forced push.
