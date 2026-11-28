#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Accelerate/Accelerate.h>

@interface XXCapture : NSObject <SCStreamOutput, SCStreamDelegate> {
    NSMutableData *pixels;
    dispatch_queue_t writer;
    CMSampleBufferRef latest;
    BOOL scheduled;
}
@end

@implementation XXCapture
- (instancetype)init {
    if ((self = [super init])) writer = dispatch_queue_create("xx.capture.writer", DISPATCH_QUEUE_SERIAL);
    return self;
}
- (void)dealloc {
    if (latest) CFRelease(latest);
    dispatch_release(writer);
    [pixels release];
    [super dealloc];
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    fprintf(stderr, "%s\n", error.localizedDescription.UTF8String);
    exit(1);
}
- (vImage_Buffer)convertSample:(CMSampleBufferRef)sample {
    CVPixelBufferRef buffer = CMSampleBufferGetImageBuffer(sample);
    if (!buffer || CVPixelBufferLockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return (vImage_Buffer){0};
    size_t w = CVPixelBufferGetWidth(buffer), h = CVPixelBufferGetHeight(buffer);
    if (!pixels) pixels = [[NSMutableData alloc] initWithLength:w*h*3];
    else if (pixels.length != w*h*3) pixels.length = w*h*3;
    vImage_Buffer src = { CVPixelBufferGetBaseAddress(buffer), h, w, CVPixelBufferGetBytesPerRow(buffer) };
    vImage_Buffer dst = { pixels.mutableBytes, h, w, w*3 };
    vImage_Error err = vImageConvert_BGRA8888toRGB888(&src, &dst, kvImageNoFlags);
    CVPixelBufferUnlockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly);
    if (err) { fprintf(stderr, "pixel conversion failed\n"); exit(1); }
    return dst;
}
- (void)drain {
    while (YES) {
        CMSampleBufferRef sample;
        @synchronized(self) {
            sample = latest;
            latest = NULL;
            if (!sample) { scheduled = NO; return; }
        }
        @autoreleasepool {
            vImage_Buffer rgb = [self convertSample:sample];
            CFRelease(sample);
            if (rgb.data) {
                fprintf(stdout, "P6\n%zu %zu\n255\n", (size_t)rgb.width, (size_t)rgb.height);
                size_t bytes = rgb.rowBytes * rgb.height;
                if (fwrite(rgb.data, 1, bytes, stdout) != bytes || fflush(stdout)) exit(1);
            }
        }
    }
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (!CMSampleBufferIsValid(sample)) return;
    NSArray *attachments = (NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, NO);
    NSNumber *status = attachments.firstObject[SCStreamFrameInfoStatus];
    if (!status || status.integerValue != SCFrameStatusComplete) return;
    // A stalled reader can hold one frame being written and one latest sample.
    @synchronized(self) {
        if (latest) CFRelease(latest);
        latest = (CMSampleBufferRef)CFRetain(sample);
        if (scheduled) return;
        scheduled = YES;
    }
    dispatch_async(writer, ^{ [self drain]; });
}
@end

static void handleShareableContent(SCShareableContent *content, NSError *error, unsigned int wid, int fps, int edge) {
    if (error) { fprintf(stderr, "%s\n", error.localizedDescription.UTF8String); exit(1); }
    NSMutableArray *list = wid == 0 ? [NSMutableArray array] : nil;
    SCWindow *target = nil;
    for (SCWindow *window in content.windows) {
        if (wid != 0) {
            if (window.windowID == wid) { target = window; break; }
            continue;
        }
        if (window.windowLayer != 0 || window.frame.size.width < 16 || window.frame.size.height < 16) continue;
        NSString *app = window.owningApplication.applicationName ?: @"Window";
        NSString *title = window.title.length ? [NSString stringWithFormat:@"%@  ·  %@", app, window.title] : app;
        [list addObject:@{@"ID": @(window.windowID).stringValue, @"Title":title}];
    }
    if (wid == 0) {
        NSData *json = [NSJSONSerialization dataWithJSONObject:list options:0 error:nil];
        fwrite(json.bytes, 1, json.length, stdout);
        exit(0);
    }
    if (!target) { fprintf(stderr, "The selected window is no longer visible.\n"); exit(1); }
    SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:target];
    CGSize size = filter.contentRect.size;
    if (size.width <= 0 || size.height <= 0) { fprintf(stderr, "Empty window.\n"); exit(1); }
    double scale = MIN(filter.pointPixelScale, edge / MAX(size.width, size.height));
    SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];
    config.width = MAX(1, floor(size.width*scale));
    config.height = MAX(1, floor(size.height*scale));
    config.ignoreShadowsSingleWindow = YES;
    config.ignoreGlobalClipSingleWindow = YES;
    config.showsCursor = NO;
    config.pixelFormat = kCVPixelFormatType_32BGRA;
    config.minimumFrameInterval = CMTimeMake(1, fps);
    config.queueDepth = 3;
    // The capture helper owns this stream and output for its entire lifetime.
    XXCapture *output = [[XXCapture alloc] init];
    SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:output];
    NSError *addError = nil;
    if (![stream addStreamOutput:output type:SCStreamOutputTypeScreen sampleHandlerQueue:dispatch_queue_create("xx.pixels", DISPATCH_QUEUE_SERIAL) error:&addError]) {
        fprintf(stderr,"%s\n",addError.localizedDescription.UTF8String); exit(1);
    }
    [stream startCaptureWithCompletionHandler:^(NSError *err) {
        if (err) { fprintf(stderr,"%s\n",err.localizedDescription.UTF8String); exit(1); }
    }];
}

static int runCaptureApplication(unsigned int wid, int fps, int edge) {
    // The terminal helper has no NSApplicationMain to connect it to WindowServer.
    NSApplication *app = [NSApplication sharedApplication];
    [app setActivationPolicy:NSApplicationActivationPolicyProhibited];
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
        // ScreenCaptureKit can deliver this reply on an XPC queue.
        dispatch_async(dispatch_get_main_queue(), ^{
            handleShareableContent(content, error, wid, fps, edge);
        });
    }];
    [app run];
    return 0;
}

int nativeCapture(unsigned int wid, int fps, int edge) {
    @autoreleasepool {
        if (!CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess()) {
            fprintf(stderr, "Allow Screen Recording for this terminal in System Settings, then reopen the terminal.\n");
            return 1;
        }
        return runCaptureApplication(wid, fps, edge);
    }
}
