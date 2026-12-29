"""Windows 10/11 native OS OCR backend (Windows.Media.Ocr via in-process WinRT or built-in PowerShell 5.1)."""
from __future__ import annotations

import asyncio
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.models import LineBox

# Clean spurious spaces Windows.Media.Ocr inserts between adjacent CJK characters.
_CJK_INTER_SPACE_RE = re.compile(r"(?<=[\u4e00-\u9fff\u3000-\u303f\uff00-\uffef])\s+(?=[\u4e00-\u9fff\u3000-\u303f\uff00-\uffef])")
_CJK_DIGIT_SPACE_RE = re.compile(r"(?<=第)\s+(?=\d)|(?<=\d)\s+(?=[章节篇卷部])")

_POWERSHELL_BATCH_SCRIPT = r"""
param(
    [Parameter(Mandatory = $true)]
    [string]$ManifestPath
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Storage.FileAccessMode, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.IRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Globalization.Language, Windows.Globalization, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Media.Ocr, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult, Windows.Media.Ocr, ContentType = WindowsRuntime]

$awaiterMethod = [System.WindowsRuntimeSystemExtensions].GetMember('GetAwaiter', 'Method', 'Public,Static') |
    Where-Object { $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } |
    Select-Object -First 1

function Invoke-WinRtAsync {
    param([object]$AsyncOp, [Type]$ResultType)
    $gm = $awaiterMethod.MakeGenericMethod($ResultType)
    $awaiter = $gm.Invoke($null, @($AsyncOp))
    return $awaiter.GetResult()
}

$manifest = Get-Content -LiteralPath $ManifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
$ocrEngine = $null
if ($manifest.languages) {
    foreach ($tag in $manifest.languages) {
        try {
            $lang = [Windows.Globalization.Language]::new([string]$tag)
            if ([Windows.Media.Ocr.OcrEngine]::IsLanguageSupported($lang)) {
                $ocrEngine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($lang)
                if ($null -ne $ocrEngine) { break }
            }
        } catch {}
    }
}
if ($null -eq $ocrEngine) {
    $ocrEngine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
}
if ($null -eq $ocrEngine) {
    $avail = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
    if ($avail -and $avail.Count -gt 0) {
        $ocrEngine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($avail[0])
    }
}
if ($null -eq $ocrEngine) {
    throw "No Windows.Media.Ocr language pack is installed. Install an OCR language pack in Windows Settings."
}

$pagesOut = @{}
foreach ($item in $manifest.pages) {
    $sf = Invoke-WinRtAsync ([Windows.Storage.StorageFile]::GetFileFromPathAsync([string]$item.path)) ([Windows.Storage.StorageFile])
    $stream = Invoke-WinRtAsync ($sf.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
    try {
        $decoder = Invoke-WinRtAsync ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $bitmap = Invoke-WinRtAsync ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
        $res = Invoke-WinRtAsync ($ocrEngine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
        $linesOut = @()
        foreach ($line in $res.Lines) {
            $wordsOut = @()
            foreach ($w in $line.Words) {
                $r = $w.BoundingRect
                $wordsOut += @{
                    t = [string]$w.Text
                    x = [double]$r.X
                    y = [double]$r.Y
                    w = [double]$r.Width
                    h = [double]$r.Height
                }
            }
            $linesOut += @{
                text = [string]$line.Text
                words = $wordsOut
            }
        }
        $pagesOut[[string]$item.page] = $linesOut
    } finally {
        if ($stream -is [System.IDisposable]) { $stream.Dispose() }
    }
}

$payload = @{ pages = $pagesOut }
Write-Output ($payload | ConvertTo-Json -Compress -Depth 7)
"""


def _clean_winrt_text(text: str) -> str:
    """Remove spurious inter-character spaces WinRT OCR inserts in CJK lines."""
    s = " ".join(text.strip().split())
    if not s:
        return ""
    s = _CJK_INTER_SPACE_RE.sub("", s)
    s = _CJK_DIGIT_SPACE_RE.sub("", s)
    s = re.sub(r"(第[\d零一二三四五六七八九十百千]+[章节篇卷部])(?=[\u4e00-\u9fffA-Za-z])", r"\1 ", s)
    return s.strip()


def _words_to_line_boxes(
    lines_data: Sequence[dict[str, Any]],
    *,
    page_num: int,
    img_w: float,
    img_h: float,
    actual_y_max: float = 1.0,
    roi_bounds: tuple[float, float, float, float] | None = None,
) -> list[LineBox]:
    """Convert WinRT OcrLine/OcrWord rects into normalized LineBoxes, splitting wide column gutters."""
    boxes: list[LineBox] = []
    safe_w = max(1.0, float(img_w))
    safe_h = max(1.0, float(img_h))
    if roi_bounds is not None:
        ax0, ay0, aw, ah = roi_bounds
    else:
        ax0, ay0, aw, ah = 0.0, 0.0, 1.0, actual_y_max

    for line in lines_data:
        words = list(line.get("words") or [])
        if not words:
            continue
        words.sort(key=lambda w: float(w["x"]))

        heights = sorted(max(1.0, float(w["h"])) for w in words)
        med_h = heights[len(heights) // 2]
        # Split into separate boxes when a wide horizontal gutter separates columns or right-aligned page numbers
        gutter_thresh = max(safe_w * 0.035, med_h * 2.4)

        segments: list[list[dict[str, Any]]] = [[words[0]]]
        for word in words[1:]:
            prev = segments[-1][-1]
            prev_right = float(prev["x"]) + float(prev["w"])
            gap = float(word["x"]) - prev_right
            if gap > gutter_thresh:
                segments.append([word])
            else:
                segments[-1].append(word)

        tight_digit_gap = max(1.5, med_h * 0.42)
        for seg in segments:
            parts: list[str] = []
            prev_word: dict[str, Any] | None = None
            for w in seg:
                tok = str(w["t"]).strip()
                if not tok:
                    continue
                if prev_word is None:
                    parts.append(tok)
                else:
                    w_gap = float(w["x"]) - (float(prev_word["x"]) + float(prev_word["w"]))
                    prev_tok = parts[-1]
                    # Glue split numeric tokens (e.g. '4' + '65' -> '465', '1.' + '2' -> '1.2') when kerning-tight
                    is_tight_num = w_gap <= tight_digit_gap and (
                        (prev_tok[-1].isdigit() and tok[0].isdigit())
                        or (prev_tok[-1].isdigit() and tok[0] in ".．")
                        or (prev_tok[-1] in ".．" and tok[0].isdigit())
                    )
                    if is_tight_num:
                        parts[-1] = prev_tok + tok
                    else:
                        parts.append(tok)
                prev_word = w
            raw_text = " ".join(parts)
            cleaned = _clean_winrt_text(raw_text)
            if not cleaned:
                continue
            min_x = min(float(w["x"]) for w in seg)
            min_y = min(float(w["y"]) for w in seg)
            max_x = max(float(w["x"]) + float(w["w"]) for w in seg)
            max_y = max(float(w["y"]) + float(w["h"]) for w in seg)
            x0 = max(0.0, min(1.0, ax0 + (min_x / safe_w) * aw))
            x1 = max(x0, min(1.0, ax0 + (max_x / safe_w) * aw))
            y0 = max(0.0, min(1.0, ay0 + (min_y / safe_h) * ah))
            y1 = max(y0, min(1.0, ay0 + (max_y / safe_h) * ah))
            boxes.append(
                LineBox(
                    text=cleaned,
                    x=x0,
                    y=y0,
                    w=max(0.0, x1 - x0),
                    h=max(0.0, y1 - y0),
                    page=page_num,
                    confidence=0.95,
                )
            )

    boxes.sort(key=lambda b: (round(b.y, 3), b.x))
    return boxes


def _compute_render_matrix(
    page: pymupdf.Page,
    *,
    dpi: float,
    min_dim: float,
    max_dim: float,
) -> pymupdf.Matrix:
    rect = page.rect
    base_w = max(1.0, float(rect.width))
    base_h = max(1.0, float(rect.height))
    scale = dpi / 72.0
    largest = max(base_w * scale, base_h * scale)
    if largest < min_dim:
        scale *= min_dim / largest
    elif largest > max_dim:
        scale *= max_dim / largest
    return pymupdf.Matrix(scale, scale)


def _find_powershell5() -> str | None:
    if sys.platform != "win32":
        return None
    sys_root = os.environ.get("SystemRoot", r"C:\Windows")
    canonical = Path(sys_root) / "System32" / "WindowsPowerShell" / "v1.0" / "powershell.exe"
    if canonical.is_file():
        return str(canonical)
    return shutil.which("powershell.exe") or shutil.which("powershell")


def _has_module(dotted_name: str) -> bool:
    """Safely check if a dotted module exists without raising ModuleNotFoundError on missing parent."""
    parts = dotted_name.split(".")
    for i in range(1, len(parts) + 1):
        sub = ".".join(parts[:i])
        try:
            if importlib.util.find_spec(sub) is None:
                return False
        except (ModuleNotFoundError, ValueError):
            return False
    return True


_WINRT_REQUIRED_SUBMODULES = (
    "windows.globalization",
    "windows.graphics.imaging",
    "windows.media.ocr",
    "windows.storage.streams",
)


def _detect_winrt_python_flavor() -> str | None:
    """Return 'winrt' or 'winsdk' only when all required Windows.Media.Ocr namespaces are installed."""
    for flavor in ("winrt", "winsdk"):
        if all(_has_module(f"{flavor}.{sub}") for sub in _WINRT_REQUIRED_SUBMODULES):
            return flavor
    return None


class WindowsWinRtOcrBackend:
    """Zero-model-download Windows 10/11 OS native OCR via Windows.Media.Ocr."""

    name = "windows_winrt"

    def __init__(self, *, prefer_powershell: bool = False) -> None:
        self._prefer_powershell = prefer_powershell

    def is_available(self) -> bool:
        if sys.platform != "win32":
            return False
        if not self._prefer_powershell and _detect_winrt_python_flavor() is not None:
            return True
        return _find_powershell5() is not None

    def describe(self) -> dict[str, Any]:
        flavor = _detect_winrt_python_flavor()
        ps = _find_powershell5()
        mode = None
        if sys.platform == "win32":
            if not self._prefer_powershell and flavor:
                mode = f"in_process:{flavor}"
            elif ps:
                mode = "powershell5_batch"
        return {
            "name": self.name,
            "available": mode is not None,
            "mode": mode,
            "in_process_binding": flavor,
            "powershell_available": ps is not None,
        }

    def _load_winrt_modules(self, flavor: str) -> tuple[Any, Any, Any, Any]:
        if flavor == "winrt":
            from winrt.windows.globalization import Language  # type: ignore[import-not-found]
            from winrt.windows.graphics.imaging import (  # type: ignore[import-not-found]
                BitmapAlphaMode,
                BitmapPixelFormat,
                SoftwareBitmap,
            )
            from winrt.windows.media.ocr import OcrEngine  # type: ignore[import-not-found]
            from winrt.windows.storage.streams import DataWriter  # type: ignore[import-not-found]
        else:
            from winsdk.windows.globalization import Language  # type: ignore[import-not-found]
            from winsdk.windows.graphics.imaging import (  # type: ignore[import-not-found]
                BitmapAlphaMode,
                BitmapPixelFormat,
                SoftwareBitmap,
            )
            from winsdk.windows.media.ocr import OcrEngine  # type: ignore[import-not-found]
            from winsdk.windows.storage.streams import DataWriter  # type: ignore[import-not-found]
        return OcrEngine, Language, (SoftwareBitmap, BitmapPixelFormat, BitmapAlphaMode), DataWriter

    def _create_winrt_engine(self, ocr_cls: Any, lang_cls: Any, languages: Sequence[str] | None) -> Any:
        candidates = list(languages) if languages else ["zh-Hans-CN", "zh-Hans", "en-US"]
        for tag in candidates:
            try:
                lang = lang_cls(tag)
                if ocr_cls.is_language_supported(lang):
                    eng = ocr_cls.try_create_from_language(lang)
                    if eng is not None:
                        return eng
            except Exception:
                continue
        eng = ocr_cls.try_create_from_user_profile_languages()
        if eng is not None:
            return eng
        avail = list(getattr(ocr_cls, "available_recognizer_languages", []) or [])
        if avail:
            eng = ocr_cls.try_create_from_language(avail[0])
            if eng is not None:
                return eng
        raise RuntimeError(
            "Windows.Media.Ocr has no usable language pack installed. "
            "Install an OCR language pack in Windows Settings -> Time & language -> Language & region."
        )

    def _ocr_in_process(
        self,
        flavor: str,
        rendered: list[tuple[int, bytes, int, int, Any]],
        *,
        languages: Sequence[str] | None = None,
    ) -> dict[int, list[LineBox]]:
        ocr_cls, lang_cls, (bmp_cls, fmt_enum, alpha_enum), writer_cls = self._load_winrt_modules(flavor)
        # Windows.Media.Ocr.OcrEngine allows only ONE RecognizeAsync call per instance at a time
        # (concurrent calls on a shared engine raise WinError -2147467260). Allocate one independent
        # engine per concurrent worker slot.
        pool_size = max(1, min(4, len(rendered)))
        engines = [self._create_winrt_engine(ocr_cls, lang_cls, languages) for _ in range(pool_size)]

        rgba_fmt = getattr(fmt_enum, "RGBA8", getattr(fmt_enum, "rgba8", None))
        bgra_fmt = getattr(fmt_enum, "BGRA8", getattr(fmt_enum, "bgra8", None))
        straight_alpha = getattr(alpha_enum, "STRAIGHT", getattr(alpha_enum, "straight", None))

        async def _run_batch() -> dict[int, list[LineBox]]:
            engine_pool: asyncio.Queue[Any] = asyncio.Queue()
            for eng in engines:
                engine_pool.put_nowait(eng)

            async def _one(page_num: int, rgba_bytes: bytes, w: int, h: int, bounds_spec: Any) -> tuple[int, list[LineBox]]:
                eng = await engine_pool.get()
                try:
                    writer = writer_cls()
                    writer.write_bytes(rgba_bytes)
                    buf = writer.detach_buffer()
                    sbmp = bmp_cls.create_copy_from_buffer(buf, rgba_fmt, w, h, straight_alpha)
                    if bgra_fmt is not None and bgra_fmt != rgba_fmt:
                        sbmp = bmp_cls.convert(sbmp, bgra_fmt)
                    res = await eng.recognize_async(sbmp)
                finally:
                    engine_pool.put_nowait(eng)
                lines_data: list[dict[str, Any]] = []
                for line in res.lines:
                    words_out = []
                    for word in line.words:
                        r = word.bounding_rect
                        words_out.append(
                            {
                                "t": str(word.text),
                                "x": float(r.x),
                                "y": float(r.y),
                                "w": float(r.width),
                                "h": float(r.height),
                            }
                        )
                    lines_data.append({"text": str(line.text), "words": words_out})
                if isinstance(bounds_spec, tuple):
                    boxes = _words_to_line_boxes(
                        lines_data,
                        page_num=page_num,
                        img_w=w,
                        img_h=h,
                        roi_bounds=bounds_spec,
                    )
                else:
                    boxes = _words_to_line_boxes(
                        lines_data,
                        page_num=page_num,
                        img_w=w,
                        img_h=h,
                        actual_y_max=float(bounds_spec),
                    )
                return page_num, boxes

            pairs = await asyncio.gather(*(_one(*item) for item in rendered))
            merged: dict[int, list[LineBox]] = {}
            for p_num, p_boxes in pairs:
                merged.setdefault(p_num, []).extend(p_boxes)
            for p_boxes in merged.values():
                p_boxes.sort(key=lambda b: (round(b.y, 3), b.x))
            return merged

        try:
            asyncio.get_running_loop()
            has_running_loop = True
        except RuntimeError:
            has_running_loop = False

        if not has_running_loop:
            return asyncio.run(_run_batch())

        # Run in a dedicated worker thread if called inside an existing event loop (e.g. FastAPI)
        import concurrent.futures

        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            return pool.submit(asyncio.run, _run_batch()).result()

    def _ocr_powershell_batch(
        self,
        pdf_path: str | Path,
        unique_pages: list[int],
        *,
        dpi: float,
        min_dim: float,
        max_dim: float,
        roi_list: list[tuple[float, float, float, float]],
        languages: Sequence[str] | None = None,
    ) -> dict[int, list[LineBox]]:
        ps_exe = _find_powershell5()
        if not ps_exe:
            raise RuntimeError("Windows PowerShell 5.1 not found for Windows.Media.Ocr fallback")

        with tempfile.TemporaryDirectory(prefix="pdftools_winocr_") as tmp_dir:
            tmp_root = Path(tmp_dir)
            item_meta: dict[str, tuple[int, int, int, tuple[float, float, float, float]]] = {}
            manifest_pages: list[dict[str, Any]] = []

            with pymupdf.open(str(pdf_path)) as doc:
                total = len(doc)
                for p in unique_pages:
                    if p > total:
                        continue
                    page = doc[p - 1]
                    rect = page.rect
                    mat = _compute_render_matrix(page, dpi=dpi, min_dim=min_dim, max_dim=max_dim)
                    full_irect = (rect * mat).irect
                    full_w = max(1.0, float(full_irect.width))
                    full_h = max(1.0, float(full_irect.height))
                    for r_idx, (rx0, ry0, rx1, ry1) in enumerate(roi_list):
                        is_full = rx0 <= 0.001 and ry0 <= 0.001 and rx1 >= 0.999 and ry1 >= 0.999
                        clip = (
                            None
                            if is_full
                            else pymupdf.Rect(
                                rect.x0 + rect.width * rx0,
                                rect.y0 + rect.height * ry0,
                                rect.x0 + rect.width * rx1,
                                rect.y0 + rect.height * ry1,
                            )
                        )
                        pix = page.get_pixmap(matrix=mat, clip=clip, alpha=False)
                        key = f"{p}_{r_idx}"
                        img_path = tmp_root / f"page_{key}.png"
                        pix.save(str(img_path))
                        if clip is not None:
                            c_irect = (clip * mat).irect
                            bounds = (
                                max(0.0, (c_irect.x0 - full_irect.x0) / full_w),
                                max(0.0, (c_irect.y0 - full_irect.y0) / full_h),
                                min(1.0, pix.width / full_w),
                                min(1.0, pix.height / full_h),
                            )
                        else:
                            bounds = (0.0, 0.0, 1.0, 1.0)
                        item_meta[key] = (p, pix.width, pix.height, bounds)
                        manifest_pages.append({"page": key, "path": str(img_path)})

            if not manifest_pages:
                return {}

            manifest_path = tmp_root / "manifest.json"
            manifest_path.write_text(
                json.dumps(
                    {
                        "languages": list(languages) if languages else ["zh-Hans-CN", "zh-Hans", "en-US"],
                        "pages": manifest_pages,
                    },
                    ensure_ascii=False,
                ),
                encoding="utf-8",
            )
            script_path = tmp_root / "winrt_ocr.ps1"
            script_path.write_text(_POWERSHELL_BATCH_SCRIPT, encoding="utf-8")

            cmd = [
                ps_exe,
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                str(script_path),
                "-ManifestPath",
                str(manifest_path),
            ]
            proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", check=False)
            if proc.returncode != 0:
                raise RuntimeError(
                    f"Windows.Media.Ocr PowerShell batch failed (exit {proc.returncode}): {proc.stderr.strip()}"
                )

            payload = json.loads(proc.stdout)
            raw_pages = payload.get("pages", {})
            result: dict[int, list[LineBox]] = {}
            for key, (p, w, h, bounds) in item_meta.items():
                lines_data = raw_pages.get(key, raw_pages.get(str(p), []))
                result.setdefault(p, []).extend(
                    _words_to_line_boxes(
                        lines_data,
                        page_num=p,
                        img_w=w,
                        img_h=h,
                        roi_bounds=bounds,
                    )
                )
            for p_boxes in result.values():
                p_boxes.sort(key=lambda b: (round(b.y, 3), b.x))
            return result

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

        dpi = 140.0 if fast else 220.0
        min_dim = 1400.0 if fast else 2000.0
        max_dim = 2000.0 if fast else 2800.0
        if rois:
            roi_list = [
                (
                    max(0.0, min(1.0, float(x0))),
                    max(0.0, min(1.0, float(y0))),
                    max(0.0, min(1.0, float(x1))),
                    max(0.0, min(1.0, float(y1))),
                )
                for x0, y0, x1, y1 in rois
                if float(x1) > float(x0) and float(y1) > float(y0)
            ] or [(0.0, 0.0, 1.0, 1.0)]
        else:
            y_cap = 1.0 if y_max is None else max(0.05, min(1.0, float(y_max)))
            roi_list = [(0.0, 0.0, 1.0, y_cap)]

        flavor = None if self._prefer_powershell else _detect_winrt_python_flavor()
        if flavor is not None:
            rendered: list[tuple[int, bytes, int, int, Any]] = []
            with pymupdf.open(str(pdf_path)) as doc:
                total = len(doc)
                for p in unique_pages:
                    if p > total:
                        continue
                    page = doc[p - 1]
                    rect = page.rect
                    mat = _compute_render_matrix(page, dpi=dpi, min_dim=min_dim, max_dim=max_dim)
                    full_irect = (rect * mat).irect
                    full_w = max(1.0, float(full_irect.width))
                    full_h = max(1.0, float(full_irect.height))
                    for rx0, ry0, rx1, ry1 in roi_list:
                        is_full = rx0 <= 0.001 and ry0 <= 0.001 and rx1 >= 0.999 and ry1 >= 0.999
                        clip = (
                            None
                            if is_full
                            else pymupdf.Rect(
                                rect.x0 + rect.width * rx0,
                                rect.y0 + rect.height * ry0,
                                rect.x0 + rect.width * rx1,
                                rect.y0 + rect.height * ry1,
                            )
                        )
                        rgb_pix = page.get_pixmap(matrix=mat, clip=clip, alpha=False)
                        rgba_pix = pymupdf.Pixmap(rgb_pix, 1)
                        if clip is not None:
                            c_irect = (clip * mat).irect
                            if rois is None:
                                bounds: Any = min(1.0, rgba_pix.height / full_h)
                            else:
                                bounds = (
                                    max(0.0, (c_irect.x0 - full_irect.x0) / full_w),
                                    max(0.0, (c_irect.y0 - full_irect.y0) / full_h),
                                    min(1.0, rgba_pix.width / full_w),
                                    min(1.0, rgba_pix.height / full_h),
                                )
                        else:
                            bounds = 1.0 if rois is None else (0.0, 0.0, 1.0, 1.0)
                        rendered.append((p, bytes(rgba_pix.samples), rgba_pix.width, rgba_pix.height, bounds))
            if not rendered:
                return {}
            return self._ocr_in_process(flavor, rendered, languages=languages)

        return self._ocr_powershell_batch(
            pdf_path,
            unique_pages,
            dpi=dpi,
            min_dim=min_dim,
            max_dim=max_dim,
            roi_list=roi_list,
            languages=languages,
        )
