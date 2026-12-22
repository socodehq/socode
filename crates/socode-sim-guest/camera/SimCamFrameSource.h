// Ported from serve-sim 0.1.47 Sources/SimCameraInjector/SimCamFrameSource.h
// (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
// licensed under the Apache License, Version 2.0. Modified for SOCode:
// environment variables renamed (SOCODE_CAMERA_*), log prefix, queue labels
// and the fake device's names changed; +defaultDeviceWithMediaType: swizzled
// (SimCamSwizzles.m). See crates/socode-sim-guest/README.md.

#pragma once

#import <AVFoundation/AVFoundation.h>

@interface SimCamRegistry : NSObject
+ (instancetype)shared;

- (void)addOutput:(AVCaptureVideoDataOutput *)out
         delegate:(id<AVCaptureVideoDataOutputSampleBufferDelegate>)delegate
            queue:(dispatch_queue_t)queue;
- (void)removeOutput:(AVCaptureVideoDataOutput *)out;
- (void)addPreviewLayer:(AVCaptureVideoPreviewLayer *)layer;
- (void)reapplyMirrorToLayers;

- (CVPixelBufferRef)currentPixelBuffer CF_RETURNS_RETAINED;

- (NSData *)currentSnapshotJPEGAtQuality:(CGFloat)q;

- (void)startPumpingIfNeeded;
- (void)stopPumping;
@end

void SimCamFrameSourceLoadImage(void);
void SimCamFrameSourceOpenShmIfRequested(void);

BOOL SimCamFrameSourceIsShmAttached(void);
