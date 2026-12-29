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

static CGImageRef renderPageRoiToCGImage(
    CGPDFDocumentRef doc,
    size_t pageNum,
    double dpi,
    double minDim,
    double maxDim,
    double rx0,
    double ry0,
    double rx1,
    double ry1,
    double *outAx0,
    double *outAy0,
    double *outAw,
    double *outAh
) {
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

    size_t fullW = (size_t)fmax(1.0, round(pageW * scale));
    size_t fullH = (size_t)fmax(1.0, round(pageH * scale));

    double cx0 = fmax(0.0, fmin(1.0, rx0));
    double cy0 = fmax(0.0, fmin(1.0, ry0));
    double cx1 = fmax(cx0, fmin(1.0, rx1));
    double cy1 = fmax(cy0, fmin(1.0, ry1));

    size_t px0 = (size_t)floor(cx0 * (double)fullW);
    size_t py0 = (size_t)floor(cy0 * (double)fullH);
    size_t px1 = (size_t)ceil(cx1 * (double)fullW);
    size_t py1 = (size_t)ceil(cy1 * (double)fullH);
    if (px1 > fullW) px1 = fullW;
    if (py1 > fullH) py1 = fullH;
    if (px1 <= px0) px1 = (px0 < fullW) ? (px0 + 1) : fullW;
    if (py1 <= py0) py1 = (py0 < fullH) ? (py0 + 1) : fullH;
    if (px0 >= px1) px0 = px1 - 1;
    if (py0 >= py1) py0 = py1 - 1;

    size_t roiW = px1 - px0;
    size_t roiH = py1 - py0;
    double blX0 = (double)px0;
    double blY0 = (double)(fullH - py1);

    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGContextRef ctx = CGBitmapContextCreate(
        NULL,
        roiW,
        roiH,
        8,
        roiW * 4,
        cs,
        kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little
    );
    CGColorSpaceRelease(cs);
    if (!ctx) {
        return NULL;
    }

    CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
    CGContextFillRect(ctx, CGRectMake(0, 0, (CGFloat)roiW, (CGFloat)roiH));
    CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);

    // Render directly into the ROI sub-bitmap (avoid allocating/rasterizing cropped-out pixels).
    CGContextTranslateCTM(ctx, -(CGFloat)blX0, -(CGFloat)blY0);
    CGContextScaleCTM(ctx, (CGFloat)fullW / pageW, (CGFloat)fullH / pageH);
    CGAffineTransform transform = CGPDFPageGetDrawingTransform(
        page,
        kCGPDFCropBox,
        CGRectMake(0, 0, pageW, pageH),
        0,
        true
    );
    CGContextConcatCTM(ctx, transform);
    CGContextDrawPDFPage(ctx, page);

    CGImageRef roiImg = CGBitmapContextCreateImage(ctx);
    CGContextRelease(ctx);
    if (!roiImg) {
        return NULL;
    }

    if (outAx0) *outAx0 = (double)px0 / (double)fullW;
    if (outAy0) *outAy0 = (double)py0 / (double)fullH;
    if (outAw) *outAw = (double)roiW / (double)fullW;
    if (outAh) *outAh = (double)roiH / (double)fullH;
    return roiImg;
}

static NSArray<NSDictionary *> *recognizeImage(
    CGImageRef image,
    BOOL fast,
    double ax0,
    double ay0,
    double aw,
    double ah,
    NSArray<NSString *> *languages,
    NSError **outError
) {
    VNRecognizeTextRequest *request = [[VNRecognizeTextRequest alloc] init];
    // VNRequestTextRecognitionLevelFast supports Latin/digits (en-US) at ~25-60ms/page.
    // Use Fast when every requested language is supported by Fast; otherwise Accurate.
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
    request.minimumTextHeight = (fast && allInFast) ? 0.008f : 0.005f;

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
        double x = ax0 + bb.origin.x * aw;
        double w = bb.size.width * aw;
        double yTop = ay0 + (1.0 - (bb.origin.y + bb.size.height)) * ah;
        double h = bb.size.height * ah;
        if (x < 0.0) x = 0.0;
        if (yTop < 0.0) yTop = 0.0;
        if (x + w > 1.0) w = fmax(0.0, 1.0 - x);
        if (yTop + h > 1.0) h = fmax(0.0, 1.0 - yTop);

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
            fprintf(stderr, "Usage: apple_vision_ocr <pdf_path> <fast|accurate> <roi_spec> <page1> [page2 ...]\n");
            return 2;
        }

        NSString *pdfPath = [NSString stringWithUTF8String:argv[1]];
        BOOL fast = (strcmp(argv[2], "fast") == 0);
        NSString *roiSpec = [NSString stringWithUTF8String:argv[3]];

        // Parse roi_spec: either legacy scalar yMax ("0.55") or semicolon-separated "x0,y0,x1,y1" list
        NSMutableArray<NSArray<NSNumber *> *> *rois = [NSMutableArray array];
        if ([roiSpec containsString:@","]) {
            NSArray<NSString *> *chunks = [roiSpec componentsSeparatedByString:@";"];
            for (NSString *chunk in chunks) {
                NSArray<NSString *> *vals = [chunk componentsSeparatedByString:@","];
                if (vals.count == 4) {
                    double x0 = [vals[0] doubleValue];
                    double y0 = [vals[1] doubleValue];
                    double x1 = [vals[2] doubleValue];
                    double y1 = [vals[3] doubleValue];
                    if (x1 > x0 && y1 > y0) {
                        [rois addObject:@[@(x0), @(y0), @(x1), @(y1)]];
                    }
                }
            }
        } else {
            double yMax = [roiSpec doubleValue];
            if (yMax <= 0.0 || yMax > 1.0) {
                yMax = 1.0;
            }
            [rois addObject:@[@(0.0), @(0.0), @(1.0), @(yMax)]];
        }
        if (rois.count == 0) {
            [rois addObject:@[@(0.0), @(0.0), @(1.0), @(1.0)]];
        }

        double dpi = fast ? 140.0 : 240.0;
        double minDim = fast ? 1400.0 : 2400.0;
        double maxDim = fast ? 2000.0 : 3200.0;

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
        NSMutableArray<NSMutableArray *> *slotResults = [NSMutableArray arrayWithCapacity:n];
        for (NSUInteger i = 0; i < n; i++) {
            [slotResults addObject:[NSMutableArray array]];
        }

        dispatch_queue_t queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
        dispatch_group_t group = dispatch_group_create();
        dispatch_semaphore_t sem = dispatch_semaphore_create(6);
        __block NSString *firstErrorMsg = nil;
        NSLock *errLock = [[NSLock alloc] init];

        for (NSUInteger i = 0; i < n; i++) {
            size_t pageNum = (size_t)[pageNums[i] unsignedLongValue];
            for (NSArray<NSNumber *> *roi in rois) {
                double rx0 = [roi[0] doubleValue];
                double ry0 = [roi[1] doubleValue];
                double rx1 = [roi[2] doubleValue];
                double ry1 = [roi[3] doubleValue];
                double ax0 = 0.0, ay0 = 0.0, aw = 1.0, ah = 1.0;
                CGImageRef img = renderPageRoiToCGImage(
                    doc, pageNum, dpi, minDim, maxDim,
                    rx0, ry0, rx1, ry1,
                    &ax0, &ay0, &aw, &ah
                );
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
                        NSArray<NSDictionary *> *lines = recognizeImage(img, fast, ax0, ay0, aw, ah, languages, &err);
                        CGImageRelease(img);
                        if (err) {
                            [errLock lock];
                            if (!firstErrorMsg) {
                                firstErrorMsg = err.localizedDescription;
                            }
                            [errLock unlock];
                        } else {
                            [errLock lock];
                            [slotResults[i] addObjectsFromArray:lines];
                            [errLock unlock];
                        }
                        dispatch_semaphore_signal(sem);
                    }
                });
            }
            if (firstErrorMsg) {
                break;
            }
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
        rois: Sequence[tuple[float, float, float, float]] | None = None,
    ) -> dict[int, list[LineBox]]:
        unique_pages = sorted({int(p) for p in pages if int(p) >= 1})
        if not unique_pages:
            return {}

        binary = self.ensure_binary()
        mode = "fast" if fast else "accurate"
        if rois:
            roi_parts = [
                f"{max(0.0, min(1.0, float(x0))):.4f},{max(0.0, min(1.0, float(y0))):.4f},"
                f"{max(0.0, min(1.0, float(x1))):.4f},{max(0.0, min(1.0, float(y1))):.4f}"
                for x0, y0, x1, y1 in rois
                if float(x1) > float(x0) and float(y1) > float(y0)
            ]
            roi_spec = ";".join(roi_parts) if roi_parts else "1.0000"
        else:
            y_cap = 1.0 if y_max is None else max(0.05, min(1.0, float(y_max)))
            roi_spec = f"{y_cap:.4f}"

        cmd = [str(binary), str(Path(pdf_path).resolve()), mode, roi_spec] + [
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
