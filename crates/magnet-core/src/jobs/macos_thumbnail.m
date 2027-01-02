#import <Foundation/Foundation.h>
#import <AVFoundation/AVFoundation.h>
#import <ImageIO/ImageIO.h>
#import <CoreGraphics/CoreGraphics.h>
#include <stdint.h>
#include <math.h>
#import <dispatch/dispatch.h>

// The caller supplies room for a 256 x 256 RGBA image.
typedef struct {
    uint32_t width, height, source_width, source_height;
} MagnetThumbnailSize;

// AVFoundation can wait indefinitely on damaged media or an offline drive.
// The callback may arrive after the timeout, so it must not touch caller memory.
static CGImageRef thumbnail_frame(AVAssetImageGenerator *generator, CMTime time, BOOL *timedOut) {
    dispatch_semaphore_t ready = dispatch_semaphore_create(0);
    NSObject *lock = [NSObject new];
    __block CGImageRef frame = NULL;
    __block BOOL expired = NO;
    [generator generateCGImagesAsynchronouslyForTimes:@[[NSValue valueWithCMTime:time]]
        completionHandler:^(CMTime requested, CGImageRef image, CMTime actual,
                            AVAssetImageGeneratorResult result, NSError *error) {
            @synchronized (lock) {
                if (!expired && image && result == AVAssetImageGeneratorSucceeded) {
                    frame = CGImageRetain(image);
                }
            }
            dispatch_semaphore_signal(ready);
        }];
    if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 8 * NSEC_PER_SEC))) {
        @synchronized (lock) {
            expired = YES;
            if (frame) { CGImageRelease(frame); frame = NULL; }
        }
        *timedOut = YES;
        [generator cancelAllCGImageGeneration];
        return NULL;
    }
    return frame;
}

int magnet_macos_trash(const uint8_t *path, size_t length) {
    @autoreleasepool {
        @try {
            NSURL *url = CFBridgingRelease(CFURLCreateFromFileSystemRepresentation(
                kCFAllocatorDefault, path, length, false));
            if (!url) return 0;
            return [[NSFileManager defaultManager] trashItemAtURL:url resultingItemURL:NULL error:NULL] ? 1 : 0;
        } @catch (NSException *exception) {
            return 0;
        }
    }
}

int magnet_macos_thumbnail(const uint8_t *path, size_t length, int video,
                           uint8_t *pixels, MagnetThumbnailSize *size) {
    @autoreleasepool {
        @try {
            NSURL *url = CFBridgingRelease(CFURLCreateFromFileSystemRepresentation(
                kCFAllocatorDefault, path, length, false));
            if (!url) return 0;
            CGImageRef image = NULL;
            uint32_t sw = 0, sh = 0;
            if (video) {
                AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:nil];
                AVAssetImageGenerator *generator = [[AVAssetImageGenerator alloc] initWithAsset:asset];
                generator.appliesPreferredTrackTransform = YES;
                generator.maximumSize = CGSizeMake(256, 256);
                generator.requestedTimeToleranceBefore = kCMTimePositiveInfinity;
                generator.requestedTimeToleranceAfter = kCMTimePositiveInfinity;
                BOOL timedOut = NO;
                image = thumbnail_frame(generator, CMTimeMakeWithSeconds(1, 600), &timedOut);
                if (timedOut) return -1;
                if (!image) {
                    image = thumbnail_frame(generator, kCMTimeZero, &timedOut);
                    if (timedOut) return -1;
                }
                AVAssetTrack *track = [[asset tracksWithMediaType:AVMediaTypeVideo] firstObject];
                if (track) {
                    CGRect bounds = CGRectApplyAffineTransform(
                        CGRectMake(0, 0, track.naturalSize.width, track.naturalSize.height), track.preferredTransform);
                    sw = (uint32_t)fabs(bounds.size.width);
                    sh = (uint32_t)fabs(bounds.size.height);
                }
            } else {
                CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
                if (!source) return 0;
                NSDictionary *properties = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source, 0, NULL));
                sw = [properties[(__bridge NSString *)kCGImagePropertyPixelWidth] unsignedIntValue];
                sh = [properties[(__bridge NSString *)kCGImagePropertyPixelHeight] unsignedIntValue];
                NSDictionary *options = @{
                    (__bridge NSString *)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
                    (__bridge NSString *)kCGImageSourceCreateThumbnailWithTransform: @YES,
                    (__bridge NSString *)kCGImageSourceThumbnailMaxPixelSize: @256
                };
                image = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
                CFRelease(source);
            }
            if (!image) return 0;
            size_t w = CGImageGetWidth(image), h = CGImageGetHeight(image);
            if (!w || !h || w > 256 || h > 256) {
                CGImageRelease(image);
                return 0;
            }
            CGColorSpaceRef color = CGColorSpaceCreateDeviceRGB();
            CGContextRef context = CGBitmapContextCreate(pixels, w, h, 8, w * 4, color,
                kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
            CGColorSpaceRelease(color);
            if (!context) {
                CGImageRelease(image);
                return 0;
            }
            CGContextDrawImage(context, CGRectMake(0, 0, w, h), image);
            CGContextRelease(context);
            CGImageRelease(image);
            size->width = (uint32_t)w;
            size->height = (uint32_t)h;
            size->source_width = sw ? sw : (uint32_t)w;
            size->source_height = sh ? sh : (uint32_t)h;
            return 1;
        } @catch (NSException *exception) {
            return 0;
        }
    }
}
