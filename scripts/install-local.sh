#!/usr/bin/env bash
# Update master, build SOCode and install it in /Applications.
#   scripts/install-local.sh
# Switches the checkout to master, fast-forwards it from origin, builds the
# release app with scripts/build.sh (installed app data, the local signing
# identity, like the app already installed) and replaces
# /Applications/SOCode.app with it. Stops before touching anything when the
# checkout has uncommitted changes. A running SOCode keeps the old version
# until it is restarted.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$(uname -s)" != Darwin ]; then
  echo 'This installs the macOS app; run it on macOS.' >&2
  exit 1
fi
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo 'The checkout has uncommitted changes; commit or stash them first.' >&2
  git status --short --untracked-files=no >&2
  exit 1
fi

echo '==> Switching to master and pulling'
git switch master
git pull --ff-only origin master
git log --oneline -1

echo '==> Building'
bash scripts/build.sh

target="${CARGO_TARGET_DIR:-crates/socode-gpui/target}"
if [ -n "${CARGO_BUILD_TARGET:-}" ]; then
  target="$target/$CARGO_BUILD_TARGET"
fi
app_name="${SOCODE_APP_NAME:-SOCode}"
built="$target/release/$app_name.app"
if [ ! -d "$built" ]; then
  echo "The build did not produce $built." >&2
  exit 1
fi
codesign --verify --deep --strict "$built"

echo "==> Installing into /Applications/$app_name.app"
dest="/Applications/$app_name.app"
staged="/Applications/.$app_name.app.installing"
old="/Applications/.$app_name.app.old"
rm -rf "$staged" "$old"
# Copy beside the old bundle first, then swap, so a failed copy leaves the
# installed app as it was.
ditto "$built" "$staged"
if [ -d "$dest" ]; then
  mv "$dest" "$old"
fi
mv "$staged" "$dest"
rm -rf "$old"

version="$(defaults read "$dest/Contents/Info.plist" CFBundleShortVersionString)"
echo "==> Installed $app_name $version ($(git rev-parse --short HEAD)). Restart SOCode to use it."
