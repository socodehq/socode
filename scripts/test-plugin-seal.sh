#!/usr/bin/env bash
# Tries to get data out of a sealed plugin page in the real Chromium
# (crates/socode-cef/examples/sealed_page.rs). macOS only; needs a development
# bundle (scripts/dev.sh makes one). Exits with 1 on a leak. With
# SEAL_CONTROL=1 the page has no seal, and the leaks show the test sees them.
#   scripts/test-plugin-seal.sh [bundle]
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/cef-path.sh
target="${CARGO_TARGET_DIR:-crates/socode-gpui/target}"
bundle="${1:-$target/native-dev/SOCode Dev.app}"
[ -d "$bundle" ] || { echo "No bundle at $bundle; run scripts/dev.sh once." >&2; exit 2; }
cargo build --manifest-path crates/socode-gpui/Cargo.toml --locked --profile native-dev \
  -p socode-cef --example sealed_page

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# A clone (no disk space on APFS): Chromium's helpers run only from a bundle.
cp -Rc "$bundle" "$work/Seal.app"
macos="$work/Seal.app/Contents/MacOS"
rm -f "$macos"/*
cp "$target/native-dev/examples/sealed_page" "$macos/sealed_page"
codesign --force --sign - "$macos/sealed_page" 2>/dev/null
status=0
# Chromium asks before a page reaches this computer; here that would only hide
# what the seal lets by.
SEAL_PROFILES="$work/profiles" "$macos/sealed_page" --log-net-log="$work/net.json" \
  --disable-features=LocalNetworkAccessChecks \
  --net-log-capture-mode=Everything 2>"$work/stderr" || status=$?
[ "$status" -le 1 ] || tail -20 "$work/stderr" >&2
[ -s "$work/net.json" ] || { echo 'No network log: DNS was not checked.' >&2; exit 2; }
# Names Chromium looked up ("dns_query..." marks a resolver's entry, a
# "hostname" a DNS packet's); other entries name addresses it only refused.
names="$(LC_ALL=C sed -nE \
  -e 's/.*"dns_query_type.*"host":"([^"]*leak\.invalid[^"]*)".*/LEAK dns \1/p' \
  -e 's/.*"hostname":"([^"]*leak\.invalid[^"]*)".*/LEAK dns \1/p' "$work/net.json" | sort -u)"
if [ -n "$names" ]; then echo "$names"; status=1; fi
[ -z "${SEAL_KEEP:-}" ] || cp "$work/net.json" "$SEAL_KEEP"
[ "$status" = 0 ] && echo 'The seal holds.'
exit "$status"
