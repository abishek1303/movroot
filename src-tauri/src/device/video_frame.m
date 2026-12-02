#import <AVFoundation/AVFoundation.h>
#import <ImageIO/ImageIO.h>

// Decode a local, private copy. Keep at most one decoder active, including
// after a timeout, so slow inputs cannot pile up decoder work.
size_t movroot_video_frame(const char *path, uint8_t *output, size_t capacity) {
    @autoreleasepool {
        static dispatch_semaphore_t decoder;
        static dispatch_once_t initialized;
        dispatch_once(&initialized, ^{ decoder = dispatch_semaphore_create(1); });
        NSString *filename = [[NSFileManager defaultManager]
            stringWithFileSystemRepresentation:path length:strlen(path)];
        if (!filename || dispatch_semaphore_wait(decoder, DISPATCH_TIME_NOW) != 0) {
            return 0;
        }
        dispatch_semaphore_t ready = dispatch_semaphore_create(0);
        __block NSData *jpeg = nil;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            @autoreleasepool {
                AVURLAsset *asset = [AVURLAsset URLAssetWithURL:[NSURL fileURLWithPath:filename]
                    options:@{AVURLAssetReferenceRestrictionsKey: @(AVAssetReferenceRestrictionForbidAll)}];
                AVAssetTrack *track = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
                CGSize size = track.naturalSize;
                CMTime duration = asset.duration;
                if (track && size.width > 0 && size.height > 0 &&
                    size.width <= 4096 && size.height <= 4096 &&
                    CMTIME_IS_NUMERIC(duration) && CMTimeCompare(duration, kCMTimeZero) > 0) {
                    AVAssetImageGenerator *generator = [[AVAssetImageGenerator alloc] initWithAsset:asset];
                    generator.appliesPreferredTrackTransform = YES;
                    generator.maximumSize = CGSizeMake(960, 960);
                    generator.requestedTimeToleranceBefore = CMTimeMake(1, 2);
                    generator.requestedTimeToleranceAfter = CMTimeMake(1, 2);
                    CMTime midpoint = CMTimeMultiplyByFloat64(duration, 0.5);
                    CGImageRef image = [generator copyCGImageAtTime:midpoint actualTime:NULL error:NULL];
                    if (image) {
                        NSMutableData *buffer = [NSMutableData data];
                        CGImageDestinationRef target = CGImageDestinationCreateWithData(
                            (__bridge CFMutableDataRef)buffer, CFSTR("public.jpeg"), 1, NULL);
                        if (target) {
                            CGImageDestinationAddImage(target, image, (__bridge CFDictionaryRef)
                                @{(__bridge NSString *)kCGImageDestinationLossyCompressionQuality: @0.85});
                            if (CGImageDestinationFinalize(target) && buffer.length <= capacity) {
                                jpeg = buffer;
                            }
                            CFRelease(target);
                        }
                        CGImageRelease(image);
                    }
                }
                dispatch_semaphore_signal(decoder);
                dispatch_semaphore_signal(ready);
            }
        });
        if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 3 * NSEC_PER_SEC)) != 0 ||
            jpeg.length == 0) {
            return 0;
        }
        [jpeg getBytes:output length:jpeg.length];
        return jpeg.length;
    }
}
