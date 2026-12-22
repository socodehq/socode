# socode-sim-guest

Programs SOCode runs inside the iOS Simulator (task.md, "Round 2 → R3").
They are built for `aarch64-apple-ios-sim` by `scripts/build-sim-guest.sh`,
stripped, ad-hoc signed and committed as pinned assets under
`crates/socode-emulator/assets/sim-guest/` with a `SHA256SUMS` file. The app
embeds them (`crates/socode-emulator/src/ios/guest/assets.rs`, whose test
checks every hash) and writes them to `<temp>/socode-sim-guest/<hash>/` (or
`SOCODE_SIM_GUEST_DIR`) when first needed. The normal app build never
compiles this crate.

| Asset | Source | Started by |
| --- | --- | --- |
| `socode-sim-ax` | `src/bin/socode-sim-ax.rs`, `src/ax.rs` (Rust) | `simctl spawn <udid> socode-sim-ax status \| get <key> \| set <key> <value>` |
| `socode-sim-duo` | `src/bin/socode-sim-duo.rs`, `src/duo.rs` (Rust) | `simctl spawn <udid> socode-sim-duo`, one command per stdin line, `OK`/`ERROR` |
| `libsocode-sim-camera.dylib` | `camera/*.m` (Objective-C) | `simctl launch` with `SIMCTL_CHILD_DYLD_INSERT_LIBRARIES` and `SIMCTL_CHILD_SOCODE_CAMERA_SHM` |

## Why a workspace of its own

`Cargo.toml` declares an empty `[workspace]`, and the app's workspace
(`crates/socode-gpui/Cargo.toml`) does not list this crate, so `cargo build`
for the app never sees it and nothing in it is built for the Mac by
accident. It has no dependencies; `Cargo.lock` is committed and the script
builds with `--locked`. Its target folder is `target/sim-guest`.

Host-side tests of the protocols:

```sh
CARGO_TARGET_DIR=target/sim-guest cargo test --manifest-path crates/socode-sim-guest/Cargo.toml
```

## Why the camera injector stays in Objective-C

The task's rule is Rust unless Rust truly cannot. The two programs are Rust:
they call C symbols through `dlsym` and a handful of Objective-C messages
(the Duo service defines one small delegate class at run time). The camera
injector is different in kind: serve-sim's 2,800 lines subclass
`AVCaptureDevice`, `AVCaptureDeviceFormat`, `AVCaptureConnection`,
`AVCapturePhoto`, `AVCaptureResolvedPhotoSettings` and five CoreMotion
classes, override dozens of their properties (several returning structs such
as `CMTime`, `CGPoint` and `CMVideoDimensions`), swizzle about sixty
AVFoundation, CoreMotion, UIKit and Foundation methods with typed blocks and
weak references, and lean on ARC throughout. In Rust each of those becomes a
hand-written runtime class or method with an unchecked type encoding, with
no compiler checking any of it against the SDK headers; a mistake is
undefined behaviour inside the user's app. Keeping serve-sim's tested
Objective-C, compiled by the script with the simulator SDK's clang, is the
safer choice, and the decision ("prebuilt, pinned assets") already keeps it
out of the app build. The shared-memory and IOSurface protocol it reads is
mirrored in Rust on the host (`crates/socode-emulator/src/ios/guest/camera_shm.rs`).

## Licence

The sources port serve-sim 0.1.47 (https://github.com/EvanBacon/serve-sim),
Copyright 2026 Evan Bacon, Apache-2.0: `sim-ax-settings.m` (Rust rewrite),
`SimDuoHID/main.m` (Rust rewrite) and `SimCameraInjector/*` (Objective-C,
modified: `SOCODE_CAMERA_*` environment variables instead of `SIMCAM_*`, log
prefix `[socode-camera]`, queue labels, the fake device's names, and a
swizzle of `+[AVCaptureDevice defaultDeviceWithMediaType:]`, which iOS 27 no
longer routes through the method serve-sim swizzles). Each file names its
source. NOTICE and `docs/native/LICENSE-SERVE-SIM-APACHE` carry the notice.
