#!/bin/sh
# Install or update FoxGit on macOS or Linux with one command:
#
#   curl -fsSL https://github.com/<owner>/<repo>/releases/latest/download/install.sh | sh
#
# macOS: FoxGit.app goes to /Applications (or ~/Applications if that isn't writable). Files
# downloaded this way aren't quarantined, so there is no "unidentified developer" prompt.
# Linux (x86-64): ~/.local/bin + an app menu entry, no root needed.
# The download is checked against the release's SHA256SUMS.txt.
#
# Options (environment variables):
#   FOXGIT_VERSION=0.2.0       install this version instead of the latest release
#   FOXGIT_APP_DIR=~/Apps      macOS: put FoxGit.app here
#   FOXGIT_DOWNLOAD_URL=…      take the files from a mirror (a folder with the release files)
#   FOXGIT_NO_LAUNCH=1         don't open FoxGit afterwards
set -eu

# The release workflow fills this in; FOXGIT_REPO=owner/name overrides it.
REPO=${FOXGIT_REPO:-__FOXGIT_REPO__}

say() { printf '%s\n' "$*"; }
die() {
  printf 'FoxGit install: %s\n' "$*" >&2
  exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

if have curl; then
  get() { curl -fsSL "$1"; }
  download() { curl -fL --progress-bar -o "$2" "$1"; }
elif have wget; then
  get() { wget -qO- "$1"; }
  download() { wget -qO "$2" "$1"; }
else
  die "needs curl or wget"
fi

if [ -n "${FOXGIT_DOWNLOAD_URL:-}" ]; then
  BASE=${FOXGIT_DOWNLOAD_URL%/}
  [ -n "${FOXGIT_VERSION:-}" ] || die "set FOXGIT_VERSION when using FOXGIT_DOWNLOAD_URL"
  VERSION=${FOXGIT_VERSION#v}
else
  case $REPO in
    */*) ;;
    *) die "set FOXGIT_REPO=owner/name" ;;
  esac
  if [ -n "${FOXGIT_VERSION:-}" ]; then
    TAG=v${FOXGIT_VERSION#v}
  else
    JSON=$(get "https://api.github.com/repos/$REPO/releases/latest") ||
      die "can't find a published release of $REPO on GitHub"
    TAG=$(printf '%s\n' "$JSON" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$TAG" ] || die "can't read the latest release of $REPO"
  fi
  VERSION=${TAG#v}
  BASE=https://github.com/$REPO/releases/download/$TAG
fi

TMP=$(mktemp -d "${TMPDIR:-/tmp}/foxgit.XXXXXX")
MNT=
cleanup() {
  if [ -n "$MNT" ]; then hdiutil detach "$MNT" -quiet 2>/dev/null || true; fi
  rm -rf "$TMP"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# fetch NAME → $TMP/NAME, checked against SHA256SUMS.txt
fetch() {
  say "Downloading $1"
  download "$BASE/$1" "$TMP/$1" || die "download failed: $BASE/$1"
  get "$BASE/SHA256SUMS.txt" >"$TMP/SHA256SUMS.txt" 2>/dev/null ||
    die "can't download SHA256SUMS.txt to check the file"
  want=$(awk -v f="$1" '{ n = $2; sub(/^\*/, "", n) } n == f { print $1; exit }' "$TMP/SHA256SUMS.txt")
  [ -n "$want" ] || die "$1 is not listed in SHA256SUMS.txt"
  if have sha256sum; then
    got=$(sha256sum "$TMP/$1" | cut -d' ' -f1)
  else
    got=$(shasum -a 256 "$TMP/$1" | cut -d' ' -f1)
  fi
  [ "$want" = "$got" ] || die "checksum mismatch for $1 — not installing it"
}

case $(uname -s) in
  Darwin)
    fetch "FoxGit-$VERSION-macos.dmg"
    MNT=$TMP/mnt
    mkdir "$MNT"
    hdiutil attach -nobrowse -readonly -noautoopen -mountpoint "$MNT" \
      "$TMP/FoxGit-$VERSION-macos.dmg" >/dev/null || die "can't open the .dmg"
    [ -d "$MNT/FoxGit.app" ] || die "FoxGit.app is missing from the .dmg"

    if [ -n "${FOXGIT_APP_DIR:-}" ]; then
      DEST=$FOXGIT_APP_DIR
    elif [ -w /Applications ]; then
      DEST=/Applications
    else
      DEST=$HOME/Applications
    fi
    mkdir -p "$DEST"
    RUNNING=0
    if pgrep -x foxgit >/dev/null 2>&1; then RUNNING=1; fi
    # Copy next to the old app first, then swap, so a failed copy leaves the old one intact.
    rm -rf "$DEST/.FoxGit.app.new"
    ditto "$MNT/FoxGit.app" "$DEST/.FoxGit.app.new"
    rm -rf "$DEST/FoxGit.app"
    mv "$DEST/.FoxGit.app.new" "$DEST/FoxGit.app"
    xattr -dr com.apple.quarantine "$DEST/FoxGit.app" 2>/dev/null || true
    say "FoxGit $VERSION installed in $DEST/FoxGit.app"

    if ! xcode-select -p >/dev/null 2>&1 && [ "$(command -v git || true)" = /usr/bin/git ]; then
      say "FoxGit needs Git: run  xcode-select --install  (or  brew install git)"
    fi
    if [ $RUNNING = 1 ]; then
      say "FoxGit is open — quit it and open it again to use $VERSION."
    elif [ -z "${FOXGIT_NO_LAUNCH:-}" ]; then
      open "$DEST/FoxGit.app" 2>/dev/null || true
    fi
    ;;
  Linux)
    case $(uname -m) in
      x86_64 | amd64) ;;
      *) die "only x86-64 Linux builds are published (this is $(uname -m))" ;;
    esac
    NAME=FoxGit-$VERSION-linux-x64
    fetch "$NAME.tar.gz"
    tar -xzf "$TMP/$NAME.tar.gz" -C "$TMP"
    sh "$TMP/$NAME/install.sh"
    have git || say "FoxGit needs Git: install it with your package manager (e.g. sudo apt install git)"
    ;;
  *)
    die "this script is for macOS and Linux — on Windows use install.ps1 or the Setup .exe"
    ;;
esac
