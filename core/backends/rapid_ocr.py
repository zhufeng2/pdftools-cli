"""Lightweight zero-Python-dep C++ OCR backend powered by RapidOCR-json (PP-OCRv4 Mobile ONNX)."""
from __future__ import annotations

import atexit
import base64
import concurrent.futures
import json
import os
import queue
import shutil
import subprocess
import sys
import threading
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.models import LineBox

RoiTuple = tuple[float, float, float, float]

DEFAULT_CACHE_DIR = Path.home() / ".cache" / "pdftools-cli" / "rapidocr-json"
DEFAULT_DET_MODEL = "ch_PP-OCRv4_det_infer.onnx"
DEFAULT_CLS_MODEL = "ch_ppocr_mobile_v2.0_cls_infer.onnx"
DEFAULT_REC_MODEL = "rec_ch_PP-OCRv4_infer.onnx"
DEFAULT_KEYS_FILE = "dict_chinese.txt"


def find_rapidocr_json_exe(cache_dir: Path | None = None) -> Path | None:
    """Locate RapidOCR-json executable from env var, local cache dir, or PATH."""
    env_exe = os.environ.get("PDFTOOLS_RAPIDOCR_EXE", "").strip()
    if env_exe:
        cand = Path(env_exe).expanduser()
        if cand.is_file():
            return cand.resolve()

    root = (cache_dir or DEFAULT_CACHE_DIR).expanduser()
    if root.is_dir():
        direct_names = ("RapidOCR-json.exe", "RapidOCR-json")
        for name in direct_names:
            cand = root / name
            if cand.is_file():
                return cand.resolve()
        for name in direct_names:
            matches = sorted(root.glob(f"*/{name}"))
            if matches and matches[0].is_file():
                return matches[0].resolve()

    for name in ("RapidOCR-json.exe", "RapidOCR-json"):
        found = shutil.which(name)
        if found:
            return Path(found).resolve()
    return None


def _resolve_model_paths(exe_path: Path) -> tuple[Path, str, str, str, str]:
    """Locate models directory and PP-OCRv4 model filenames next to RapidOCR-json executable."""
    models_dir = exe_path.parent / "models"
    if not models_dir.is_dir():
        raise FileNotFoundError(f"RapidOCR-json models directory not found at {models_dir}")

    det = DEFAULT_DET_MODEL if (models_dir / DEFAULT_DET_MODEL).is_file() else "ch_PP-OCRv3_det_infer.onnx"
    rec = (
        DEFAULT_REC_MODEL
        if (models_dir / DEFAULT_REC_MODEL).is_file()
        else (
            "ch_PP-OCRv4_rec_infer.onnx"
            if (models_dir / "ch_PP-OCRv4_rec_infer.onnx").is_file()
            else "ch_PP-OCRv3_rec_infer.onnx"
        )
    )
    cls = DEFAULT_CLS_MODEL
    keys = DEFAULT_KEYS_FILE if (models_dir / DEFAULT_KEYS_FILE).is_file() else "ppocr_keys_v1.txt"

    for fname in (det, rec, cls, keys):
        if not (models_dir / fname).is_file():
            raise FileNotFoundError(f"Required RapidOCR-json model file missing: {models_dir / fname}")
    return models_dir, det, cls, rec, keys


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


def _rapidjson_data_to_line_boxes(
    data: Sequence[dict[str, Any]] | None,
    *,
    page_num: int,
    img_w: float,
    img_h: float,
    roi_bounds: RoiTuple = (0.0, 0.0, 1.0, 1.0),
) -> list[LineBox]:
    """Convert RapidOCR-json stdout `data` items into normalized top-left [0, 1] LineBoxes."""
    if not data or not isinstance(data, list):
        return []
    safe_w = max(1.0, float(img_w))
    safe_h = max(1.0, float(img_h))
    ax0, ay0, aw, ah = roi_bounds

    out: list[LineBox] = []
    for item in data:
        if not isinstance(item, dict):
            continue
        text = " ".join(str(item.get("text") or "").strip().split())
        if not text:
            continue
        box = item.get("box")
        if not box or not isinstance(box, list):
            continue
        xs = [float(pt[0]) for pt in box]
        ys = [float(pt[1]) for pt in box]
        min_x, max_x = min(xs), max(xs)
        min_y, max_y = min(ys), max(ys)

        x0 = max(0.0, min(1.0, ax0 + (min_x / safe_w) * aw))
        x1 = max(x0, min(1.0, ax0 + (max_x / safe_w) * aw))
        y0 = max(0.0, min(1.0, ay0 + (min_y / safe_h) * ah))
        y1 = max(y0, min(1.0, ay0 + (max_y / safe_h) * ah))
        conf = float(item.get("score", 0.95) or 0.95)
        out.append(
            LineBox(
                text=text,
                x=x0,
                y=y0,
                w=max(0.0, x1 - x0),
                h=max(0.0, y1 - y0),
                page=page_num,
                confidence=conf,
            )
        )

    out.sort(key=lambda b: (round(b.y, 3), b.x))
    return out


class _RapidJsonWorker:
    """Single persistent RapidOCR-json.exe stdin/stdout JSON pipe worker."""

    def __init__(self, cmd: list[str]) -> None:
        self._cmd = cmd
        self._proc: subprocess.Popen[str] | None = None
        self._start()

    def _start(self) -> None:
        creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0) if sys.platform == "win32" else 0
        proc = subprocess.Popen(
            self._cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            creationflags=creationflags,
        )
        assert proc.stdout is not None
        init_lines: list[str] = []
        while True:
            line = proc.stdout.readline()
            if not line:
                err_out = proc.stderr.read().strip() if proc.stderr else ""
                proc.terminate()
                raise RuntimeError(
                    f"RapidOCR-json exited before initialization: {' | '.join(init_lines)} {err_out}".strip()
                )
            init_lines.append(line.strip())
            if "OCR init completed." in line:
                break
        self._proc = proc

    def recognize_base64(self, img_b64: str) -> list[dict[str, Any]]:
        if self._proc is None or self._proc.poll() is not None:
            self._start()
        assert self._proc is not None and self._proc.stdin is not None and self._proc.stdout is not None
        payload = json.dumps({"image_base64": img_b64}, separators=(",", ":")) + "\n"
        self._proc.stdin.write(payload)
        self._proc.stdin.flush()
        raw_line = self._proc.stdout.readline()
        if not raw_line:
            raise RuntimeError("RapidOCR-json worker terminated unexpectedly during recognition")
        obj = json.loads(raw_line)
        code = int(obj.get("code", 0) or 0)
        if code == 100 and isinstance(obj.get("data"), list):
            return obj["data"]
        if code == 101:
            # No text detected on this image/ROI
            return []
        raise RuntimeError(f"RapidOCR-json error (code={code}): {obj.get('data')}")

    def close(self) -> None:
        proc = self._proc
        self._proc = None
        if proc is None:
            return
        try:
            if proc.stdin:
                proc.stdin.close()
        except Exception:
            pass
        try:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=3)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass


class RapidOcrBackend:
    """Zero-Python-dep standalone C++ RapidOCR-json backend (PP-OCRv4 Mobile ONNX, ~31.5 MB total)."""

    name = "rapidocr"

    def __init__(
        self,
        *,
        exe_path: str | Path | None = None,
        cache_dir: Path | None = None,
        max_workers: int | None = None,
    ) -> None:
        self._explicit_exe = Path(exe_path).expanduser().resolve() if exe_path else None
        self._cache_dir = cache_dir
        self._max_workers = max_workers
        self._pool_lock = threading.Lock()
        self._workers: list[_RapidJsonWorker] = []
        self._worker_queue: queue.Queue[_RapidJsonWorker] = queue.Queue()
        self._atexit_registered = False

    def _resolve_exe(self) -> Path | None:
        if self._explicit_exe is not None:
            return self._explicit_exe if self._explicit_exe.is_file() else None
        return find_rapidocr_json_exe(self._cache_dir)

    def is_available(self) -> bool:
        exe = self._resolve_exe()
        if exe is None:
            return False
        try:
            _resolve_model_paths(exe)
            return True
        except FileNotFoundError:
            return False

    def describe(self) -> dict[str, Any]:
        exe = self._resolve_exe()
        avail = self.is_available()
        return {
            "name": self.name,
            "available": avail,
            "mode": "rapidocr_json:ppocrv4_mobile" if avail else None,
            "exe_path": str(exe) if exe is not None else None,
        }

    def _build_worker_cmd(self, exe: Path, threads_per_worker: int) -> list[str]:
        models_dir, det, cls, rec, keys = _resolve_model_paths(exe)
        return [
            str(exe),
            f"--models={models_dir}",
            f"--det={det}",
            f"--cls={cls}",
            f"--rec={rec}",
            f"--keys={keys}",
            "--doAngle=0",
            "--mostAngle=0",
            "--maxSideLen=1280",
            "--boxScoreThresh=0.35",
            "--boxThresh=0.3",
            f"--numThread={threads_per_worker}",
            "--ensureAscii=0",
        ]

    def _ensure_workers(self, desired_count: int) -> None:
        exe = self._resolve_exe()
        if exe is None:
            raise RuntimeError(
                "RapidOCR-json executable not found. Place RapidOCR-json.exe + PP-OCRv4 models under "
                f"{DEFAULT_CACHE_DIR} or set PDFTOOLS_RAPIDOCR_EXE."
            )
        cpus = os.cpu_count() or 4
        cap = self._max_workers or min(4, max(1, cpus // 4))
        target = max(1, min(cap, desired_count))
        threads_per_worker = max(1, min(6, cpus // cap))

        with self._pool_lock:
            missing = target - len(self._workers)
            if missing <= 0:
                return
            cmd = self._build_worker_cmd(exe, threads_per_worker)
            if missing == 1:
                w = _RapidJsonWorker(cmd)
                self._workers.append(w)
                self._worker_queue.put(w)
            else:
                with concurrent.futures.ThreadPoolExecutor(max_workers=missing) as boot_pool:
                    new_workers = list(boot_pool.map(lambda _: _RapidJsonWorker(cmd), range(missing)))
                for w in new_workers:
                    self._workers.append(w)
                    self._worker_queue.put(w)
            if not self._atexit_registered:
                atexit.register(self.close)
                self._atexit_registered = True

    def close(self) -> None:
        with self._pool_lock:
            workers = list(self._workers)
            self._workers.clear()
        while not self._worker_queue.empty():
            try:
                self._worker_queue.get_nowait()
            except queue.Empty:
                break
        for w in workers:
            w.close()

    def _recognize_item(
        self,
        page_num: int,
        img_b64: str,
        w: int,
        h: int,
        roi_bounds: RoiTuple,
    ) -> tuple[int, list[LineBox]]:
        worker = self._worker_queue.get()
        try:
            data = worker.recognize_base64(img_b64)
        finally:
            self._worker_queue.put(worker)
        return page_num, _rapidjson_data_to_line_boxes(
            data,
            page_num=page_num,
            img_w=w,
            img_h=h,
            roi_bounds=roi_bounds,
        )

    def ocr_pages(
        self,
        pdf_path: str | Path,
        pages: Sequence[int],
        *,
        fast: bool = False,
        languages: Sequence[str] | None = None,
        y_max: float | None = None,
        rois: Sequence[RoiTuple] | None = None,
    ) -> dict[int, list[LineBox]]:
        del languages  # PP-OCRv4 mobile natively supports multilingual CJK + Latin + digits
        unique_pages = sorted({int(p) for p in pages if int(p) >= 1})
        if not unique_pages:
            return {}

        # Fast probe / ROI strip mode renders compact bitmaps (~80-350ms/ROI); accurate TOC mode uses high res
        dpi = 96.0 if fast else 180.0
        min_dim = 720.0 if fast else 1600.0
        max_dim = 1100.0 if fast else 2200.0
        jpg_quality = 82 if fast else 92

        norm_rois: list[RoiTuple]
        if rois:
            norm_rois = [
                (
                    max(0.0, min(1.0, float(rx0))),
                    max(0.0, min(1.0, float(ry0))),
                    max(0.0, min(1.0, float(rx1))),
                    max(0.0, min(1.0, float(ry1))),
                )
                for rx0, ry0, rx1, ry1 in rois
                if float(rx1) > float(rx0) and float(ry1) > float(ry0)
            ]
            if not norm_rois:
                norm_rois = [(0.0, 0.0, 1.0, 1.0)]
        else:
            y_cap = 1.0 if y_max is None else max(0.05, min(1.0, float(y_max)))
            norm_rois = [(0.0, 0.0, 1.0, y_cap)]

        # Render in-memory JPEG bytes -> base64 (zero temp files, zero OpenCV/NumPy deps)
        work_items: list[tuple[int, str, int, int, RoiTuple]] = []
        with pymupdf.open(str(pdf_path)) as doc:
            total = len(doc)
            for p in unique_pages:
                if p > total:
                    continue
                page = doc[p - 1]
                rect = page.rect
                pw = max(1.0, float(rect.width))
                ph = max(1.0, float(rect.height))
                mat = _compute_render_matrix(page, dpi=dpi, min_dim=min_dim, max_dim=max_dim)
                full_w = max(1.0, pw * float(mat.a))
                full_h = max(1.0, ph * float(mat.d))

                for rx0, ry0, rx1, ry1 in norm_rois:
                    is_full = rx0 <= 0.001 and ry0 <= 0.001 and rx1 >= 0.999 and ry1 >= 0.999
                    clip = (
                        None
                        if is_full
                        else pymupdf.Rect(
                            rect.x0 + pw * rx0,
                            rect.y0 + ph * ry0,
                            rect.x0 + pw * rx1,
                            rect.y0 + ph * ry1,
                        )
                    )
                    pix = page.get_pixmap(matrix=mat, clip=clip, colorspace=pymupdf.csRGB, alpha=False)
                    if pix.width <= 0 or pix.height <= 0:
                        continue
                    img_b64 = base64.b64encode(pix.tobytes("jpg", jpg_quality=jpg_quality)).decode("ascii")
                    if is_full:
                        roi_bounds: RoiTuple = (0.0, 0.0, 1.0, 1.0)
                    else:
                        roi_bounds = (
                            rx0,
                            ry0,
                            min(1.0 - rx0, float(pix.width) / full_w),
                            min(1.0 - ry0, float(pix.height) / full_h),
                        )
                    work_items.append((p, img_b64, pix.width, pix.height, roi_bounds))

        if not work_items:
            return {p: [] for p in unique_pages}

        self._ensure_workers(len(work_items))
        result: dict[int, list[LineBox]] = {p: [] for p in unique_pages}
        active_workers = max(1, len(self._workers))

        if len(work_items) == 1 or active_workers == 1:
            for item in work_items:
                p, boxes = self._recognize_item(*item)
                result[p].extend(boxes)
        else:
            with concurrent.futures.ThreadPoolExecutor(max_workers=min(active_workers, len(work_items))) as pool:
                futs = [pool.submit(self._recognize_item, *item) for item in work_items]
                for fut in futs:
                    p, boxes = fut.result()
                    result[p].extend(boxes)

        for p in result:
            result[p].sort(key=lambda b: (round(b.y, 3), b.x))
        return result
