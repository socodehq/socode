// Ported from serve-sim 0.1.47 Sources/SimCameraInjector/SimCamSwizzles.h
// (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
// licensed under the Apache License, Version 2.0. Modified for SOCode:
// environment variables renamed (SOCODE_CAMERA_*), log prefix, queue labels
// and the fake device's names changed; +defaultDeviceWithMediaType: swizzled
// (SimCamSwizzles.m). See crates/socode-sim-guest/README.md.

#pragma once

void SimCamInstallSwizzles(void);
