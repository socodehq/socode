// Ported from serve-sim 0.1.47 Sources/SimCameraInjector/SimCameraInjector.m
// (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
// licensed under the Apache License, Version 2.0. Modified for SOCode:
// environment variables renamed (SOCODE_CAMERA_*), log prefix, queue labels
// and the fake device's names changed; +defaultDeviceWithMediaType: swizzled
// (SimCamSwizzles.m). See crates/socode-sim-guest/README.md.

#import <UIKit/UIKit.h>
#include <unistd.h>

#import "SimCamFakes.h"
#import "SimCamFrameSource.h"
#import "SimCamLog.h"
#import "SimCamSwizzles.h"

__attribute__((constructor))
static void SimCamInit(void) {
    @autoreleasepool {
        simcam_log(@"loaded into pid %d", getpid());
        SimCamReadMirrorModeFromEnv();
        SimCamFrameSourceOpenShmIfRequested();
        if (!SimCamFrameSourceIsShmAttached()) SimCamFrameSourceLoadImage();
        SimCamInstallSwizzles();
        simcam_log(@"swizzles installed");
    }
}
