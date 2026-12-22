#!/bin/bash
# Rebuilds the programs SOCode runs inside the iOS Simulator and pins them as
# assets (task.md "Round 2 → R3"):
#
#   socode-sim-ax                 accessibility settings (Rust)
#   socode-sim-duo                iPhone Duo hinge and buttons (Rust)
#   libsocode-sim-camera.dylib    camera fixture injection (Objective-C)
#
# The app build never runs this: the results are committed under
# crates/socode-emulator/assets/sim-guest/ with a SHA256SUMS file, which a
# socode-emulator test checks against the embedded bytes. Run it after
# changing crates/socode-sim-guest/ and commit the assets it writes.
#
# Needs Xcode (the iphonesimulator SDK) and the Rust target
# `aarch64-apple-ios-sim` (`rustup target add aarch64-apple-ios-sim`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
GUEST="$ROOT/crates/socode-sim-guest"
OUT="$ROOT/crates/socode-emulator/assets/sim-guest"
TARGET=aarch64-apple-ios-sim
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/sim-guest}"
MIN_IOS=15.0

if ! rustup target list --installed | grep -qx "$TARGET"; then
  printf "Missing Rust target %s: rustup target add %s\n" "$TARGET" "$TARGET" >&2
  exit 1
fi
SDK="$(xcrun --sdk iphonesimulator --show-sdk-path)"
export IPHONESIMULATOR_DEPLOYMENT_TARGET="$MIN_IOS"

# Reproducible paths in the binaries (no home folder or checkout path).
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$ROOT=/socode --remap-path-prefix=$HOME=/home"

cargo build --release --locked \
  --manifest-path "$GUEST/Cargo.toml" \
  --target "$TARGET" \
  -j "$(sysctl -n hw.ncpu)"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp "$CARGO_TARGET_DIR/$TARGET/release/socode-sim-ax" "$STAGE/"
cp "$CARGO_TARGET_DIR/$TARGET/release/socode-sim-duo" "$STAGE/"

# The camera injector swizzles and subclasses AVFoundation classes, which
# stays in Objective-C (crates/socode-sim-guest/README.md says why).
xcrun --sdk iphonesimulator clang \
  -arch arm64 \
  -mios-simulator-version-min="$MIN_IOS" \
  -isysroot "$SDK" \
  -Os \
  -dynamiclib \
  -fobjc-arc -fmodules -fobjc-weak \
  -ffile-prefix-map="$ROOT"=/socode \
  -framework Foundation \
  -framework UIKit \
  -framework AVFoundation \
  -framework CoreImage \
  -framework CoreMedia \
  -framework CoreMotion \
  -framework CoreVideo \
  -framework CoreGraphics \
  -framework IOSurface \
  -framework QuartzCore \
  -install_name "@rpath/libsocode-sim-camera.dylib" \
  -o "$STAGE/libsocode-sim-camera.dylib" \
  "$GUEST"/camera/*.m

for file in "$STAGE"/*; do
  # Strip local symbols (keep the dylib's exports), then ad-hoc sign: the
  # simulator runs only signed arm64 code, and strip voids the signature.
  if [[ "$file" == *.dylib ]]; then
    xcrun strip -x "$file"
  else
    xcrun strip "$file"
  fi
  codesign --force --sign - --timestamp=none "$file"
done

mkdir -p "$OUT"
cp "$STAGE"/socode-sim-ax "$STAGE"/socode-sim-duo "$STAGE"/libsocode-sim-camera.dylib "$OUT/"
(
  cd "$OUT"
  shasum -a 256 socode-sim-ax socode-sim-duo libsocode-sim-camera.dylib > SHA256SUMS
)
cat "$OUT/SHA256SUMS"
printf "%s\n" "Update the SHA-256 constants in crates/socode-emulator/src/ios/guest/assets.rs if they changed."
