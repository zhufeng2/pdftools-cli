#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <Vision/Vision.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static char *dup_nsstring(NSString *s) {
    if (!s) {
        return NULL;
    }
    const char *utf8 = [s UTF8String];
    if (!utf8) {
        return NULL;
    }
    return strdup(utf8);
}

char *pdftools_macos_vision_ocr_rgba(
    const uint8_t *rgba,
    size_t width,
    size_t height,
    int fast,
    char **err_out
) {
    if (err_out) {
        *err_out = NULL;
    }
    if (!rgba || width == 0 || height == 0) {
        if (err_out) {
            *err_out = strdup("Apple Vision OCR: invalid RGBA image buffer");
        }
        return NULL;
    }
    if (width > SIZE_MAX / 4 || (width * 4) > SIZE_MAX / height) {
        if (err_out) {
            *err_out = strdup("Apple Vision OCR: RGBA buffer size overflow");
        }
        return NULL;
    }

    @autoreleasepool {
        size_t bytesPerRow = width * 4;
        size_t totalBytes = bytesPerRow * height;
        NSData *pixelData = [NSData dataWithBytes:rgba length:totalBytes];
        if (!pixelData) {
            if (err_out) {
                *err_out = strdup("Apple Vision OCR: failed to copy pixel buffer");
            }
            return NULL;
        }

        CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)pixelData);
        if (!provider) {
            if (err_out) {
                *err_out = strdup("Apple Vision OCR: CGDataProviderCreateWithCFData failed");
            }
            return NULL;
        }

        CGColorSpaceRef colorSpace = CGColorSpaceCreateDeviceRGB();
        if (!colorSpace) {
            CGDataProviderRelease(provider);
            if (err_out) {
                *err_out = strdup("Apple Vision OCR: CGColorSpaceCreateDeviceRGB failed");
            }
            return NULL;
        }

        CGImageRef cgImage = CGImageCreate(
            width,
            height,
            8,
            32,
            bytesPerRow,
            colorSpace,
            kCGBitmapByteOrderDefault | kCGImageAlphaNoneSkipLast,
            provider,
            NULL,
            false,
            kCGRenderingIntentDefault
        );
        CGColorSpaceRelease(colorSpace);
        CGDataProviderRelease(provider);

        if (!cgImage) {
            if (err_out) {
                *err_out = strdup("Apple Vision OCR: CGImageCreate failed");
            }
            return NULL;
        }

        VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] init];
        request.recognitionLevel = fast
            ? VNRequestTextRecognitionLevelFast
            : VNRequestTextRecognitionLevelAccurate;
        request.usesLanguageCorrection = YES;
        request.recognitionLanguages = @[ @"zh-Hans", @"zh-Hant", @"en-US" ];

        NSError *error = nil;
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:cgImage options:@{}];
        BOOL ok = [handler performRequests:@[ request ] error:&error];
        CGImageRelease(cgImage);

        if (!ok) {
            if (err_out) {
                *err_out = dup_nsstring(error ? error.localizedDescription : @"VNImageRequestHandler failed");
            }
            return NULL;
        }

        NSMutableArray *items = [NSMutableArray array];
        for (VNRecognizedTextObservation *obs in request.results) {
            VNRecognizedText *top = [[obs topCandidates:1] firstObject];
            if (!top || top.string.length == 0) {
                continue;
            }
            CGRect bb = obs.boundingBox;
            double x = fmax(0.0, fmin(1.0, bb.origin.x));
            double w = fmax(0.0, fmin(1.0 - x, bb.size.width));
            double h = fmax(0.0, fmin(1.0, bb.size.height));
            double y = fmax(0.0, fmin(1.0, 1.0 - bb.origin.y - bb.size.height));
            [items addObject:@{
                @"text" : top.string,
                @"x" : @(x),
                @"y" : @(y),
                @"w" : @(w),
                @"h" : @(h),
                @"confidence" : @(top.confidence),
            }];
        }

        NSError *jsonErr = nil;
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:items options:0 error:&jsonErr];
        if (!jsonData) {
            if (err_out) {
                *err_out = dup_nsstring(jsonErr ? jsonErr.localizedDescription : @"JSON serialization failed");
            }
            return NULL;
        }

        char *outBuf = (char *)malloc(jsonData.length + 1);
        if (!outBuf) {
            if (err_out) {
                *err_out = strdup("Apple Vision OCR: out of memory");
            }
            return NULL;
        }
        memcpy(outBuf, jsonData.bytes, jsonData.length);
        outBuf[jsonData.length] = '\0';
        return outBuf;
    }
}

void pdftools_macos_vision_free(char *ptr) {
    if (ptr) {
        free(ptr);
    }
}
