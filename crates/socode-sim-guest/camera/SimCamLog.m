// Ported from serve-sim 0.1.47 Sources/SimCameraInjector/SimCamLog.m
// (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
// licensed under the Apache License, Version 2.0. Modified for SOCode:
// environment variables renamed (SOCODE_CAMERA_*), log prefix, queue labels
// and the fake device's names changed; +defaultDeviceWithMediaType: swizzled
// (SimCamSwizzles.m). See crates/socode-sim-guest/README.md.

#import "SimCamLog.h"

void simcam_log(NSString *fmt, ...) {
    va_list args; va_start(args, fmt);
    NSString *msg = [[NSString alloc] initWithFormat:fmt arguments:args];
    va_end(args);
    fprintf(stderr, "[socode-camera] %s\n", msg.UTF8String);
    NSLog(@"[socode-camera] %@", msg);
}
