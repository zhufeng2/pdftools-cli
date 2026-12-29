"""macOS native Apple Vision.framework OCR backend (ANE-accelerated, zero pip deps)."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Sequence

from core.models import LineBox

APPLE_VISION_OBJC_SRC = r"""
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Vision/Vision.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>

static CGImageRef renderPageToCGImage(CGPDFDocumentRef doc, size_t pageNum, double dpi, double minDim, double maxDim, double yMax, double *outActualYMax) {
    CGPDFPageRef page = CGPDFDocumentGetPage(doc, pageNum);
    if (!page) {
        return NULL;
    }

    CGRect cropBox = CGPDFPageGetBoxRect(page, kCGPDFCropBox);
    if (CGRectIsEmpty(cropBox) || cropBox.size.width <= 0 || cropBox.size.height <= 0) {
        cropBox = CGPDFPageGetBoxRect(page, kCGPDFMediaBox);
    }
    int rotation = ((CGPDFPageGetRotationAngle(page) % 360) + 360) % 360;
    CGFloat pageW = (rotation == 90 || rotation == 270) ? cropBox.size.height : cropBox.size.width;
    CGFloat pageH = (rotation == 90 || rotation == 270) ? cropBox.size.width : cropBox.size.height;
    if (pageW <= 0 || pageH <= 0) {
        return NULL;
    }

    double scale = dpi / 72.0;
    double rawW = pageW * scale;
    double rawH = pageH * scale;
    double largest = fmax(rawW, rawH);
    if (largest < minDim) {
        scale *= (minDim / largest);
    } else if (largest > maxDim) {
        scale *= (maxDim / largest);
    }

    size_t width = (size_t)fmax(1.0, round(pageW * scale));
    size_t height = (size_t)fmax(1.0, round(pageH * scale));

    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGContextRef ctx = CGBitmapContextCreate(
        NULL,
        width,
        height,
        8,
        width * 4,
        cs,
        kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little
    );
    CGColorSpaceRelease(cs);
    if (!ctx) {
        return NULL;
    }

    CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
    CGContextFillRect(ctx, CGRectMake(0, 0, (CGFloat)width, (CGFloat)height));
    CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);

    // CGPDFPageGetDrawingTransform refuses to scale UP above 1.0x (72 DPI) when target rect > cropBox.
    // Pre-scale the context from 1:1 page space (pageW x pageH) to target bitmap pixels (width x height),
    // then apply the 1:1 drawing transform so all rotations and cropBox origins map full-bleed at high DPI.
    CGContextScaleCTM(ctx, (CGFloat)width / pageW, (CGFloat)height / pageH);
    CGAffineTransform transform = CGPDFPageGetDrawingTransform(
        page,
        kCGPDFCropBox,
        CGRectMake(0, 0, pageW, pageH),
        0,
        true
    );
    CGContextConcatCTM(ctx, transform);
    CGContextDrawPDFPage(ctx, page);

    CGImageRef fullImg = CGBitmapContextCreateImage(ctx);
    CGContextRelease(ctx);
    if (!fullImg) {
        return NULL;
    }

    if (yMax > 0.0 && yMax < 0.999) {
        size_t cropH = (size_t)fmax(1.0, round((double)height * yMax));
        if (cropH < height) {
            CGRect cropRect = CGRectMake(0, 0, (CGFloat)width, (CGFloat)cropH);
            CGImageRef cropped = CGImageCreateWithImageInRect(fullImg, cropRect);
            CGImageRelease(fullImg);
            if (outActualYMax) {
                *outActualYMax = (double)cropH / (double)height;
            }
            return cropped;
        }
    }

    if (outActualYMax) {
        *outActualYMax = 1.0;
    }
    return fullImg;
}

static NSArray<NSDictionary *> *recognizeImage(CGImageRef image, BOOL fast, double actualYMax, NSArray<NSString *> *languages, NSError **outError) {
    VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] init];
    // Note: VNRequestTextRecognitionLevelFast on macOS only supports Latin scripts (no zh-Hans/zh-Hant).
    // Use Fast only when every requested language is supported by Fast; otherwise use Accurate at low DPI (130)
    // with language correction disabled for fast CJK+Latin ANE scanning.
    request.recognitionLevel = VNRequestTextRecognitionLevelFast;
    NSArray<NSString *> *fastSupported = [request supportedRecognitionLanguagesAndReturnError:nil];
    BOOL allInFast = (fastSupported.count > 0);
    for (NSString *lang in languages) {
        if (![fastSupported containsObject:lang]) {
            allInFast = NO;
            break;
        }
    }
    if (fast && allInFast) {
        request.recognitionLevel = VNRequestTextRecognitionLevelFast;
        request.usesLanguageCorrection = NO;
    } else {
        request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
        request.usesLanguageCorrection = fast ? NO : YES;
    }
    request.minimumTextHeight = 0.005f;

    NSArray<NSString *> *supported = [request supportedRecognitionLanguagesAndReturnError:nil];
    if (supported.count > 0) {
        NSMutableArray<NSString *> *validLangs = [NSMutableArray array];
        for (NSString *lang in languages) {
            if ([supported containsObject:lang]) {
                [validLangs addObject:lang];
            }
        }
        if (validLangs.count > 0) {
            request.recognitionLanguages = validLangs;
        }
    } else {
        request.recognitionLanguages = languages;
    }

    VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
    NSError *err = nil;
    BOOL ok = [handler performRequests:@[request] error:&err];
    if (!ok) {
        if (outError) {
            *outError = err;
        }
        return @[];
    }

    NSMutableArray<NSDictionary *> *lines = [NSMutableArray array];
    for (VNRecognizedTextObservation *obs in request.results) {
        NSArray<VNRecognizedText *> *candidates = [obs topCandidates:1];
        if (candidates.count == 0) {
            continue;
        }
        VNRecognizedText *top = candidates[0];
        NSString *text = [top.string stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
        if (text.length == 0) {
            continue;
        }
        CGRect bb = obs.boundingBox;
        double x = bb.origin.x;
        double w = bb.size.width;
        double yTop = (1.0 - (bb.origin.y + bb.size.height)) * actualYMax;
        double h = bb.size.height * actualYMax;
        if (x < 0.0) x = 0.0;
        if (yTop < 0.0) yTop = 0.0;

        [lines addObject:@{
            @"text": text,
            @"x": @(x),
            @"y": @(yTop),
            @"w": @(w),
            @"h": @(h),
            @"confidence": @(top.confidence)
        }];
    }
    return lines;
}

int main(int argc, const char * argv[]) {
    @autoreleasepool {
        if (argc < 5) {
            fprintf(stderr, "Usage: apple_vision_ocr <pdf_path> <fast|accurate> <y_max> <page1> [page2 ...]\n");
            return 2;
        }

        NSString *pdfPath = [NSString stringWithUTF8String:argv[1]];
        BOOL fast = (strcmp(argv[2], "fast") == 0);
        double yMax = atof(argv[3]);
        if (yMax <= 0.0 || yMax > 1.0) {
            yMax = 1.0;
        }

        double dpi = fast ? 150.0 : 240.0;
        double minDim = fast ? 1600.0 : 2400.0;
        double maxDim = fast ? 2200.0 : 3200.0;

        NSURL *url = [NSURL fileURLWithPath:pdfPath];
        CGPDFDocumentRef doc = CGPDFDocumentCreateWithURL((__bridge CFURLRef)url);
        if (!doc) {
            fprintf(stderr, "Failed to open PDF: %s\n", argv[1]);
            return 1;
        }
        size_t totalPages = CGPDFDocumentGetNumberOfPages(doc);

        NSArray<NSString *> *languages = @[@"zh-Hans", @"zh-Hant", @"en-US"];
        const char *langEnv = getenv("PDFTOOLS_VISION_LANGS");
        if (langEnv && strlen(langEnv) > 0) {
            NSString *raw = [NSString stringWithUTF8String:langEnv];
            NSArray<NSString *> *parts = [raw componentsSeparatedByString:@","];
            NSMutableArray<NSString *> *filtered = [NSMutableArray array];
            for (NSString *p in parts) {
                NSString *trimmed = [p stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceCharacterSet]];
                if (trimmed.length > 0) {
                    [filtered addObject:trimmed];
                }
            }
            if (filtered.count > 0) {
                languages = filtered;
            }
        }

        NSInteger count = argc - 4;
        NSMutableArray<NSNumber *> *pageNums = [NSMutableArray arrayWithCapacity:(NSUInteger)count];
        for (int i = 4; i < argc; i++) {
            long p = atol(argv[i]);
            if (p >= 1 && (size_t)p <= totalPages) {
                [pageNums addObject:@(p)];
            }
        }

        NSUInteger n = pageNums.count;
        NSMutableArray *slotResults = [NSMutableArray arrayWithCapacity:n];
        for (NSUInteger i = 0; i < n; i++) {
            [slotResults addObject:@[]];
        }

        dispatch_queue_t queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
        dispatch_group_t group = dispatch_group_create();
        dispatch_semaphore_t sem = dispatch_semaphore_create(4);
        __block NSString *firstErrorMsg = nil;
        NSLock *errLock = [[NSLock alloc] init];

        for (NSUInteger i = 0; i < n; i++) {
            size_t pageNum = (size_t)[pageNums[i] unsignedLongValue];
            double actualYMax = 1.0;
            CGImageRef img = renderPageToCGImage(doc, pageNum, dpi, minDim, maxDim, yMax, &actualYMax);
            if (!img) {
                [errLock lock];
                if (!firstErrorMsg) {
                    firstErrorMsg = [NSString stringWithFormat:@"Failed to render PDF page %zu", pageNum];
                }
                [errLock unlock];
                break;
            }

            dispatch_semaphore_wait(sem, DISPATCH_TIME_FOREVER);
            dispatch_group_async(group, queue, ^{
                @autoreleasepool {
                    NSError *err = nil;
                    NSArray<NSDictionary *> *lines = recognizeImage(img, fast, actualYMax, languages, &err);
                    CGImageRelease(img);
                    if (err) {
                        [errLock lock];
                        if (!firstErrorMsg) {
                            firstErrorMsg = err.localizedDescription;
                        }
                        [errLock unlock];
                    } else {
                        [errLock lock];
                        slotResults[i] = lines;
                        [errLock unlock];
                    }
                    dispatch_semaphore_signal(sem);
                }
            });
        }

        dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
        CGPDFDocumentRelease(doc);

        if (firstErrorMsg) {
            fprintf(stderr, "Vision OCR error: %s\n", [firstErrorMsg UTF8String]);
            return 1;
        }

        NSMutableDictionary<NSString *, NSArray *> *pagesDict = [NSMutableDictionary dictionaryWithCapacity:n];
        for (NSUInteger i = 0; i < n; i++) {
            NSString *key = [pageNums[i] stringValue];
            pagesDict[key] = slotResults[i];
        }

        NSDictionary *payload = @{@"pages": pagesDict};
        NSError *jsonErr = nil;
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:&jsonErr];
        if (!jsonData) {
            fprintf(stderr, "JSON serialization error: %s\n", [jsonErr.localizedDescription UTF8String]);
            return 1;
        }
        fwrite(jsonData.bytes, 1, jsonData.length, stdout);
        fputc('\n', stdout);
        return 0;
    }
}
"""


def _source_hash() -> str:
    return hashlib.sha256(APPLE_VISION_OBJC_SRC.encode("utf-8")).hexdigest()[:12]


def _is_secure_owned_dir(path: Path) -> bool:
    if path.is_symlink() or not path.is_dir():
        return False
    if hasattr(os, "getuid"):
        st = path.lstat()
        if st.st_uid != os.getuid():
            return False
    return True


def _resolve_cache_dir() -> Path:
    uid_tag = str(os.getuid()) if hasattr(os, "getuid") else "user"
    candidates = [
        Path.home() / ".cache" / "pdftools-cli",
        Path(tempfile.gettempdir()) / f"pdftools_cli_cache_{uid_tag}",
    ]
    for candidate in candidates:
        try:
            if candidate.exists() and not _is_secure_owned_dir(candidate):
                continue
            candidate.mkdir(mode=0o700, parents=True, exist_ok=True)
            os.chmod(candidate, 0o700)
            if not _is_secure_owned_dir(candidate):
                continue
            probe = candidate / f".probe_{os.getpid()}"
            probe.write_text("ok", encoding="utf-8")
            probe.unlink()
            return candidate
        except OSError:
            continue
    raise RuntimeError("No writable private cache directory available for Apple Vision helper binary")


class AppleVisionOcrBackend:
    """macOS local OCR backend backed by compiled Vision.framework Objective-C helper."""

    name = "apple_vision"

    def __init__(self, cache_dir: Path | None = None) -> None:
        self._cache_dir = cache_dir
        self._binary_path: Path | None = None

    def is_available(self) -> bool:
        return sys.platform == "darwin" and shutil.which("clang") is not None

    def ensure_binary(self) -> Path:
        if self._binary_path and self._binary_path.is_file():
            return self._binary_path
        if not self.is_available():
            raise RuntimeError("AppleVisionOcrBackend requires macOS with clang installed")

        cache_dir = self._cache_dir or _resolve_cache_dir()
        cache_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        binary = cache_dir / f"apple_vision_ocr_{_source_hash()}"
        if binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK):
            st = binary.lstat()
            if not hasattr(os, "getuid") or st.st_uid == os.getuid():
                self._binary_path = binary
                return binary

        src_path: Path | None = None
        tmp_bin: Path | None = None
        src_fd: int | None = None
        try:
            src_fd, src_name = tempfile.mkstemp(prefix="apple_vision_", suffix=".m", dir=str(cache_dir))
            src_path = Path(src_name)
            with os.fdopen(src_fd, "w", encoding="utf-8") as fh:
                src_fd = None
                fh.write(APPLE_VISION_OBJC_SRC)

            out_fd, out_name = tempfile.mkstemp(prefix="apple_vision_bin_", dir=str(cache_dir))
            os.close(out_fd)
            tmp_bin = Path(out_name)

            cmd = [
                "clang",
                "-O2",
                "-fobjc-arc",
                "-framework",
                "Foundation",
                "-framework",
                "CoreGraphics",
                "-framework",
                "Vision",
                str(src_path),
                "-o",
                str(tmp_bin),
            ]
            proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
            if proc.returncode != 0:
                raise RuntimeError(
                    f"Failed to compile Apple Vision helper (exit {proc.returncode}): {proc.stderr.strip()}"
                )
            os.chmod(tmp_bin, 0o755)
            os.replace(tmp_bin, binary)
            self._binary_path = binary
            return binary
        finally:
            if src_fd is not None:
                os.close(src_fd)
            if src_path is not None and src_path.exists():
                src_path.unlink()
            if tmp_bin is not None and tmp_bin.exists():
                tmp_bin.unlink()

    def ocr_pages(
        self,
        pdf_path: str | Path,
        pages: Sequence[int],
        *,
        fast: bool = False,
        languages: Sequence[str] | None = None,
        y_max: float | None = None,
    ) -> dict[int, list[LineBox]]:
        unique_pages = sorted({int(p) for p in pages if int(p) >= 1})
        if not unique_pages:
            return {}

        binary = self.ensure_binary()
        mode = "fast" if fast else "accurate"
        y_cap = 1.0 if y_max is None else max(0.05, min(1.0, float(y_max)))
        cmd = [str(binary), str(Path(pdf_path).resolve()), mode, f"{y_cap:.4f}"] + [
            str(p) for p in unique_pages
        ]

        env = os.environ.copy()
        if languages:
            env["PDFTOOLS_VISION_LANGS"] = ",".join(languages)

        proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
        if proc.returncode != 0:
            raise RuntimeError(
                f"Apple Vision OCR failed (exit {proc.returncode}): {proc.stderr.strip()}"
            )

        payload = json.loads(proc.stdout)
        raw_pages = payload.get("pages", {})
        result: dict[int, list[LineBox]] = {}
        for p in unique_pages:
            raw_lines = raw_pages.get(str(p), [])
            boxes: list[LineBox] = []
            for item in raw_lines:
                boxes.append(
                    LineBox(
                        text=str(item["text"]),
                        x=float(item["x"]),
                        y=float(item["y"]),
                        w=float(item["w"]),
                        h=float(item["h"]),
                        page=p,
                        confidence=float(item.get("confidence", 1.0)),
                    )
                )
            boxes.sort(key=lambda b: (round(b.y, 3), b.x))
            result[p] = boxes
        return result
