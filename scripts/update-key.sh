#!/usr/bin/env bash
# Create the key that signs FoxLayers releases for automatic updates. Run it once, ever.
#
#   scripts/update-key.sh [secret-key-file]     (default ~/.foxgit-release/update.key)
#
# Needs minisign (macOS: brew install minisign · Ubuntu: sudo apt install minisign).
# - packaging/update-key.pub  public key: commit it. build.rs compiles it into FoxLayers, which then
#                             installs only updates whose SHA256SUMS.txt is signed by this key.
# - the secret key            keep it private and backed up; never commit it. The release
#                             workflow signs with the copy in the UPDATE_SIGNING_KEY secret.
# Losing the secret key means versions with this public key can't update automatically any
# more (they fall back to the download page), so back it up.
set -euo pipefail
cd "$(dirname "$0")/.."

SECRET=${1:-$HOME/.foxgit-release/update.key}
command -v minisign >/dev/null || {
  echo "Install minisign first: brew install minisign (macOS) or sudo apt install minisign" >&2
  exit 1
}
if [[ -e packaging/update-key.pub ]]; then
  echo "packaging/update-key.pub already exists. Keep using that key — a new one would stop" >&2
  echo "installed versions from updating automatically." >&2
  exit 1
fi
if [[ -e "$SECRET" ]]; then
  echo "$SECRET already exists." >&2
  exit 1
fi

mkdir -p "$(dirname "$SECRET")"
chmod 700 "$(dirname "$SECRET")"
# -W: no password on the key file; the copy in GitHub Secrets is what CI signs with.
minisign -G -W -p packaging/update-key.pub -s "$SECRET"
chmod 600 "$SECRET"

cat <<EOF

Done.
  Public key: packaging/update-key.pub   → commit it
  Secret key: $SECRET   → back it up somewhere safe (password manager)

Add the secret key to the repository so releases get signed:
  gh secret set UPDATE_SIGNING_KEY < "$SECRET"
EOF
