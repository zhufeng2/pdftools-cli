"""Lightweight zero-Python-dep C++ OCR backend powered by RapidOcrNcnn-json (Vulkan GPU/CPU) or RapidOCR-json (PP-OCRv4 ONNX)."""
from __future__ import annotations

import atexit
import base64
from collections import deque
import concurrent.futures
import ctypes
from dataclasses import dataclass
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import threading
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.models import LineBox

RoiTuple = tuple[float, float, float, float]


@dataclass(frozen=True, slots=True)
class RapidOcrTier:
    """Hardware-scaled concurrency profile for RapidOCR-json / RapidOcrNcnn-json."""

    name: str
    workers: int
    threads_per_worker: int
    probe_batch_size: int
    gpu_concurrency: int = 4


RAPIDOCR_TIERS: dict[str, RapidOcrTier] = {
    "eco": RapidOcrTier(name="eco", workers=2, threads_per_worker=2, probe_batch_size=4, gpu_concurrency=2),
    "balanced": RapidOcrTier(name="balanced", workers=4, threads_per_worker=2, probe_batch_size=4, gpu_concurrency=4),
    "performance": RapidOcrTier(name="performance", workers=4, threads_per_worker=4, probe_batch_size=4, gpu_concurrency=8),
    "turbo": RapidOcrTier(name="turbo", workers=8, threads_per_worker=3, probe_batch_size=6, gpu_concurrency=8),
}


def _detect_memory_gb() -> tuple[float, float]:
    """Return (total_gb, available_gb) with zero external dependencies."""
    if sys.platform == "win32":
        class _MemoryStatusEx(ctypes.Structure):
            _fields_ = [
                ("dwLength", ctypes.c_ulong),
                ("dwMemoryLoad", ctypes.c_ulong),
                ("ullTotalPhys", ctypes.c_ulonglong),
                ("ullAvailPhys", ctypes.c_ulonglong),
                ("ullTotalPageFile", ctypes.c_ulonglong),
                ("ullAvailPageFile", ctypes.c_ulonglong),
                ("ullTotalVirtual", ctypes.c_ulonglong),
                ("ullAvailVirtual", ctypes.c_ulonglong),
                ("sullAvailExtendedVirtual", ctypes.c_ulonglong),
            ]

        try:
            stat = _MemoryStatusEx()
            stat.dwLength = ctypes.sizeof(_MemoryStatusEx)
            if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(stat)):  # type: ignore[attr-defined]
                gb = float(1024 ** 3)
                return stat.ullTotalPhys / gb, stat.ullAvailPhys / gb
        except Exception:
            pass
    elif sys.platform.startswith("linux"):
        try:
            info: dict[str, int] = {}
            for line in Path("/proc/meminfo").read_text(encoding="utf-8", errors="ignore").splitlines():
                parts = line.split()
                if len(parts) >= 2 and parts[0] in ("MemTotal:", "MemAvailable:"):
                    info[parts[0]] = int(parts[1])
            if "MemTotal:" in info and "MemAvailable:" in info:
                return info["MemTotal:"] / (1024.0 * 1024.0), info["MemAvailable:"] / (1024.0 * 1024.0)
        except Exception:
            pass
    return 8.0, 4.0


def select_rapidocr_tier(
    *,
    tier: str | None = None,
    cpus: int | None = None,
    avail_ram_gb: float | None = None,
) -> RapidOcrTier:
    """Select an OCR concurrency tier explicitly (arg / PDFTOOLS_OCR_TIER) or from host CPU & RAM."""
    req = (tier if tier is not None else os.environ.get("PDFTOOLS_OCR_TIER", "")).strip().lower()
    if req and req != "auto":
        chosen = RAPIDOCR_TIERS.get(req)
        if chosen is None:
            valid = ", ".join(RAPIDOCR_TIERS.keys())
            raise ValueError(f"Unsupported PDFTOOLS_OCR_TIER '{req}'. Choose from: auto, {valid}")
        return chosen

    eff_cpus = max(1, int(cpus if cpus is not None else (os.cpu_count() or 4)))
    eff_ram = float(avail_ram_gb if avail_ram_gb is not None else _detect_memory_gb()[1])

    if eff_cpus <= 4 or eff_ram < 2.0:
        base = RAPIDOCR_TIERS["eco"]
    elif eff_cpus <= 8 or eff_ram < 4.0:
        base = RAPIDOCR_TIERS["balanced"]
    elif eff_cpus >= 24 and eff_ram >= 8.0:
        base = RAPIDOCR_TIERS["turbo"]
    else:
        base = RAPIDOCR_TIERS["performance"]

    # Budget ~350 MB/worker and leave at least 60% of currently free RAM untouched
    max_by_ram = max(1, int((eff_ram * 0.40) / 0.35))
    safe_workers = max(1, min(base.workers, max_by_ram))
    if safe_workers == base.workers:
        return base
    return RapidOcrTier(
        name=base.name,
        workers=safe_workers,
        threads_per_worker=max(1, min(4, eff_cpus // safe_workers)),
        probe_batch_size=base.probe_batch_size,
        gpu_concurrency=base.gpu_concurrency,
    )

DEFAULT_CACHE_DIR = Path.home() / ".cache" / "pdftools-cli" / "rapidocr-json"
DEFAULT_DET_MODEL = "ch_PP-OCRv4_det_infer.onnx"
DEFAULT_CLS_MODEL = "ch_ppocr_mobile_v2.0_cls_infer.onnx"
DEFAULT_REC_MODEL = "rec_ch_PP-OCRv4_infer.onnx"
DEFAULT_KEYS_FILE = "dict_chinese.txt"

NCNN_DEFAULT_DET_MODEL = "ch_PP-OCRv3_det"
NCNN_DEFAULT_CLS_MODEL = "cls-sim-op"
NCNN_DEFAULT_REC_MODEL = "ch_PP-OCRv3_rec"
NCNN_DEFAULT_KEYS_FILE = "paddleocr_keys.txt"

_GPU_INIT_RE = re.compile(r"\bgpu=(-?\d+)\b")
_CONC_INIT_RE = re.compile(r"\bconcurrency=(\d+)\b")


def _resolve_gpu_concurrency(tier: RapidOcrTier | None = None) -> int:
    """Resolve max in-process GPU/CRNN concurrency (1..16) from env override or hardware tier."""
    raw = os.environ.get("PDFTOOLS_OCR_GPU_CONCURRENCY", "").strip()
    if raw.isdigit():
        return max(1, min(16, int(raw)))
    if tier is not None:
        return max(1, min(16, int(tier.gpu_concurrency)))
    return 4


def select_gpu_concurrency_for_pages(
    item_count: int,
    *,
    max_concurrency: int,
    fast: bool = False,
) -> int:
    """Choose optimal GPU concurrency for a request batch based on actual page/ROI count."""
    cap = max(1, int(max_concurrency))
    n = max(0, int(item_count))
    if n <= 0:
        return 1
    if n == 1:
        target = 2 if fast else 4
    elif n == 2:
        target = 4 if fast else 8
    elif n == 3:
        target = 4 if fast else 6
    else:
        target = 8
    return max(1, min(cap, target))


def _detect_engine_kind(exe_path: Path) -> str:
    """Return 'ncnn' for RapidOcrNcnn-json / NCNN model packs, else 'onnx'."""
    if exe_path.name.lower().startswith("rapidocrncnn"):
        return "ncnn"
    models_dir = exe_path.parent / "models"
    if models_dir.is_dir():
        has_param = any(models_dir.glob("*.param"))
        has_bin = any(models_dir.glob("*.bin"))
        has_onnx = any(models_dir.glob("*.onnx"))
        if has_param and has_bin and not has_onnx:
            return "ncnn"
    return "onnx"


def _resolve_requested_gpu(engine_kind: str) -> int:
    """Resolve requested Vulkan GPU index from PDFTOOLS_OCR_GPU (NCNN engine only)."""
    if engine_kind != "ncnn":
        return -1
    raw = os.environ.get("PDFTOOLS_OCR_GPU", "auto").strip().lower()
    if raw in ("off", "cpu", "-1", "none", "false", "0-cpu"):
        return -1
    if raw in ("", "auto", "on", "true", "vulkan", "gpu"):
        return 0
    if raw.isdigit():
        return int(raw)
    return 0


def _resolve_init_timeout() -> float:
    """Resolve worker initialization timeout seconds from PDFTOOLS_OCR_INIT_TIMEOUT."""
    raw = os.environ.get("PDFTOOLS_OCR_INIT_TIMEOUT", "").strip()
    if raw:
        try:
            return max(0.1, float(raw))
        except ValueError:
            pass
    return 20.0


def find_rapidocr_json_exe(cache_dir: Path | None = None) -> Path | None:
    """Locate RapidOcrNcnn-json or RapidOCR-json executable from env var, cache dir, or PATH."""
    env_exe = os.environ.get("PDFTOOLS_RAPIDOCR_EXE", "").strip()
    if env_exe:
        cand = Path(env_exe).expanduser()
        if cand.is_file():
            return cand.resolve()

    pref = os.environ.get("PDFTOOLS_OCR_ENGINE", "").strip().lower()
    is_win = sys.platform == "win32"
    if pref == "ncnn":
        direct_names: tuple[str, ...] = ("RapidOcrNcnn-json.exe",) if is_win else ("RapidOcrNcnn-json",)
    elif pref == "onnx":
        direct_names = ("RapidOCR-json.exe",) if is_win else ("RapidOCR-json",)
    elif is_win:
        direct_names = ("RapidOcrNcnn-json.exe", "RapidOCR-json.exe")
    else:
        direct_names = ("RapidOcrNcnn-json", "RapidOCR-json")

    root = (cache_dir or DEFAULT_CACHE_DIR).expanduser()
    if root.is_dir():
        for name in direct_names:
            cand = root / name
            if cand.is_file():
                return cand.resolve()
        for name in direct_names:
            matches = sorted(root.glob(f"*/{name}"))
            if matches and matches[0].is_file():
                return matches[0].resolve()

    for name in direct_names:
        found = shutil.which(name)
        if found:
            return Path(found).resolve()
    return None


def _resolve_model_paths(exe_path: Path) -> tuple[Path, str, str, str, str]:
    """Locate models directory and NCNN or ONNX model filenames next to OCR executable."""
    models_dir = exe_path.parent / "models"
    if not models_dir.is_dir():
        raise FileNotFoundError(f"RapidOCR-json models directory not found at {models_dir}")

    if _detect_engine_kind(exe_path) == "ncnn":
        det = NCNN_DEFAULT_DET_MODEL
        cls = NCNN_DEFAULT_CLS_MODEL
        rec = NCNN_DEFAULT_REC_MODEL
        keys = (
            NCNN_DEFAULT_KEYS_FILE
            if (models_dir / NCNN_DEFAULT_KEYS_FILE).is_file()
            else "ppocr_keys_v1.txt"
        )
        for base in (det, cls, rec):
            for ext in (".param", ".bin"):
                fpath = models_dir / f"{base}{ext}"
                if not fpath.is_file():
                    raise FileNotFoundError(f"Required RapidOcrNcnn-json model file missing: {fpath}")
        keys_path = models_dir / keys
        if not keys_path.is_file():
            raise FileNotFoundError(f"Required RapidOcrNcnn-json keys file missing: {keys_path}")
        return models_dir, det, cls, rec, keys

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
        raw_score = item.get("score")
        conf = 0.95 if raw_score is None else float(raw_score)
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
    """Single persistent RapidOcrNcnn-json / RapidOCR-json stdin/stdout JSON pipe worker."""

    def __init__(self, cmd: list[str], *, fallback_cmd: list[str] | None = None) -> None:
        self._cmd = list(cmd)
        self._fallback_cmd = list(fallback_cmd) if fallback_cmd else None
        self._proc: subprocess.Popen[str] | None = None
        self.gpu_active: bool = False
        self.gpu_index: int = -1
        self.supports_batch: bool = False
        self.supports_dyn_concurrency: bool = False
        self.concurrency: int = 1
        self._start()

    def _launch_once(
        self,
        cmd: list[str],
        *,
        init_timeout: float | None = None,
    ) -> tuple[subprocess.Popen[str], int, bool, int, bool]:
        creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0) if sys.platform == "win32" else 0
        eff_timeout = _resolve_init_timeout() if init_timeout is None else max(0.1, float(init_timeout))
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            creationflags=creationflags,
        )
        assert proc.stdout is not None
        stderr_tail: deque[str] = deque(maxlen=32)

        def _drain_stderr() -> None:
            if proc.stderr is None:
                return
            try:
                for err_line in proc.stderr:
                    stripped_err = err_line.strip()
                    if stripped_err:
                        stderr_tail.append(stripped_err)
            except Exception:
                pass

        stderr_thread = threading.Thread(target=_drain_stderr, daemon=True)
        stderr_thread.start()

        timed_out = threading.Event()
        state_lock = threading.Lock()
        init_done = False

        def _on_timeout() -> None:
            with state_lock:
                if init_done:
                    return
                timed_out.set()
            try:
                proc.kill()
            except Exception:
                pass

        timer = threading.Timer(eff_timeout, _on_timeout)
        timer.daemon = True
        timer.start()

        init_lines: list[str] = []
        gpu_idx = -1
        supports_batch = False
        supports_dyn_conc = False
        concurrency = 1
        try:
            while True:
                line = proc.stdout.readline()
                if not line:
                    try:
                        if proc.poll() is None:
                            proc.terminate()
                        proc.wait(timeout=1.0)
                    except Exception:
                        try:
                            proc.kill()
                        except Exception:
                            pass
                    stderr_thread.join(timeout=1.0)
                    err_out = " | ".join(stderr_tail)
                    reason = (
                        f"RapidOCR-json timed out after {eff_timeout:.1f}s during initialization"
                        if timed_out.is_set()
                        else "RapidOCR-json exited before initialization"
                    )
                    raise RuntimeError(f"{reason}: {' | '.join(init_lines)} {err_out}".strip())
                stripped = line.strip()
                init_lines.append(stripped)
                m = _GPU_INIT_RE.search(stripped)
                if m:
                    gpu_idx = int(m.group(1))
                cm = _CONC_INIT_RE.search(stripped)
                if cm:
                    concurrency = max(1, int(cm.group(1)))
                if "batch=1" in stripped:
                    supports_batch = True
                if "dyn_conc=1" in stripped:
                    supports_dyn_conc = True
                if "OCR init completed." in line:
                    with state_lock:
                        if not timed_out.is_set():
                            init_done = True
                            break
        finally:
            timer.cancel()
        return proc, gpu_idx, supports_batch, concurrency, supports_dyn_conc

    def _start(self) -> None:
        try:
            launched = self._launch_once(self._cmd)
        except RuntimeError:
            if self._fallback_cmd is None or self._fallback_cmd == self._cmd:
                raise
            fb_cmd = list(self._fallback_cmd)
            self._fallback_cmd = None
            launched = self._launch_once(fb_cmd)
            self._cmd = fb_cmd
        if len(launched) == 2:
            proc, gpu_idx = launched  # type: ignore[misc]
            supports_batch, concurrency, supports_dyn_conc = False, 1, False
        elif len(launched) == 4:
            proc, gpu_idx, supports_batch, concurrency = launched  # type: ignore[misc]
            supports_dyn_conc = False
        else:
            proc, gpu_idx, supports_batch, concurrency, supports_dyn_conc = launched
        self._proc = proc
        self.gpu_index = gpu_idx
        self.gpu_active = gpu_idx >= 0
        self.supports_batch = supports_batch
        self.supports_dyn_concurrency = supports_dyn_conc
        self.concurrency = concurrency

    def recognize_base64(self, img_b64: str, *, concurrency: int | None = None) -> list[dict[str, Any]]:
        if self._proc is None or self._proc.poll() is not None:
            self._start()
        assert self._proc is not None and self._proc.stdin is not None and self._proc.stdout is not None
        req: dict[str, Any] = {"image_base64": img_b64}
        if concurrency is not None and self.supports_dyn_concurrency:
            req["concurrency"] = max(1, int(concurrency))
        payload = json.dumps(req, separators=(",", ":")) + "\n"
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

    def recognize_batch_base64(
        self,
        img_b64_list: Sequence[str],
        *,
        concurrency: int | None = None,
    ) -> list[list[dict[str, Any]]]:
        if not img_b64_list:
            return []
        if len(img_b64_list) == 1:
            return [self.recognize_base64(img_b64_list[0], concurrency=concurrency)]
        if self._proc is None or self._proc.poll() is not None:
            self._start()
        assert self._proc is not None and self._proc.stdin is not None and self._proc.stdout is not None
        req: dict[str, Any] = {"batch": [{"image_base64": b} for b in img_b64_list]}
        if concurrency is not None and self.supports_dyn_concurrency:
            req["concurrency"] = max(1, int(concurrency))
        payload = json.dumps(req, separators=(",", ":")) + "\n"
        self._proc.stdin.write(payload)
        self._proc.stdin.flush()
        raw_line = self._proc.stdout.readline()
        if not raw_line:
            raise RuntimeError("RapidOCR-json worker terminated unexpectedly during batch recognition")
        obj = json.loads(raw_line)
        code = int(obj.get("code", 0) or 0)
        batch_out = obj.get("batch")
        if code != 100 or not isinstance(batch_out, list) or len(batch_out) != len(img_b64_list):
            raise RuntimeError(f"RapidOCR-json batch error (code={code}): {str(obj)[:200]}")
        results: list[list[dict[str, Any]]] = []
        for entry in batch_out:
            ecode = int(entry.get("code", 0) or 0)
            if ecode == 100 and isinstance(entry.get("data"), list):
                results.append(entry["data"])
            elif ecode == 101:
                results.append([])
            else:
                raise RuntimeError(f"RapidOCR-json batch item error (code={ecode}): {entry.get('data')}")
        return results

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
        tier: str | None = None,
    ) -> None:
        self._explicit_exe = Path(exe_path).expanduser().resolve() if exe_path else None
        self._cache_dir = cache_dir
        self._max_workers = max_workers
        self._requested_tier = tier
        self._resolved_tier: RapidOcrTier | None = None
        self._pool_lock = threading.Lock()
        self._workers: list[_RapidJsonWorker] = []
        self._worker_queue: queue.Queue[_RapidJsonWorker] = queue.Queue()
        self._atexit_registered = False

    @property
    def active_tier(self) -> RapidOcrTier:
        if self._resolved_tier is None:
            self._resolved_tier = select_rapidocr_tier(tier=self._requested_tier)
        return self._resolved_tier

    @property
    def probe_batch_size(self) -> int:
        return self.active_tier.probe_batch_size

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
        engine_kind = _detect_engine_kind(exe) if exe is not None else "onnx"
        req_gpu = _resolve_requested_gpu(engine_kind) if exe is not None else -1
        if not avail:
            mode = None
        elif engine_kind == "ncnn":
            mode = "rapidocr_ncnn:ppocrv3_vulkan" if req_gpu >= 0 else "rapidocr_ncnn:ppocrv3_cpu"
        else:
            mode = "rapidocr_json:ppocrv4_mobile"
        cpus = os.cpu_count() or 4
        _, avail_ram_gb = _detect_memory_gb()
        tier = select_rapidocr_tier(tier=self._requested_tier, cpus=cpus, avail_ram_gb=avail_ram_gb)
        return {
            "name": self.name,
            "available": avail,
            "engine": engine_kind,
            "mode": mode,
            "gpu_requested": req_gpu,
            "gpu_concurrency": _resolve_gpu_concurrency(tier) if (engine_kind == "ncnn" and req_gpu >= 0) else 1,
            "exe_path": str(exe) if exe is not None else None,
            "tier": tier.name,
            "workers": 1 if (engine_kind == "ncnn" and req_gpu >= 0 and self._max_workers is None) else tier.workers,
            "threads_per_worker": tier.threads_per_worker,
            "probe_batch_size": tier.probe_batch_size,
            "cpu_count": cpus,
            "available_ram_gb": round(avail_ram_gb, 1),
        }

    def _build_worker_cmd(self, exe: Path, threads_per_worker: int, *, gpu_index: int = -1) -> list[str]:
        models_dir, det, cls, rec, keys = _resolve_model_paths(exe)
        cmd = [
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
        ]
        if _detect_engine_kind(exe) == "ncnn":
            cmd.append(f"--GPU={gpu_index}")
            conc = _resolve_gpu_concurrency(self.active_tier) if gpu_index >= 0 else 1
            cmd.append(f"--concurrency={conc}")
        cmd.append("--ensureAscii=0")
        return cmd

    def _ensure_workers(self, desired_count: int) -> None:
        exe = self._resolve_exe()
        if exe is None:
            raise RuntimeError(
                "RapidOCR executable not found. Place RapidOcrNcnn-json.exe or RapidOCR-json.exe + models under "
                f"{DEFAULT_CACHE_DIR} or set PDFTOOLS_RAPIDOCR_EXE."
            )
        engine_kind = _detect_engine_kind(exe)
        req_gpu = _resolve_requested_gpu(engine_kind)
        cpus = os.cpu_count() or 4
        tier = self.active_tier
        env_workers_raw = os.environ.get("PDFTOOLS_OCR_WORKERS", "").strip()
        env_workers = int(env_workers_raw) if env_workers_raw.isdigit() and int(env_workers_raw) >= 1 else None
        explicit_cap = self._max_workers or env_workers
        cap = explicit_cap or tier.workers
        target = max(1, min(cap, desired_count))
        threads_per_worker = (
            tier.threads_per_worker
            if explicit_cap is None
            else max(1, min(4, cpus // cap))
        )

        with self._pool_lock:
            if not self._atexit_registered:
                atexit.register(self.close)
                self._atexit_registered = True

            if engine_kind == "ncnn" and req_gpu >= 0 and explicit_cap is None:
                cpu_cmd = self._build_worker_cmd(exe, threads_per_worker, gpu_index=-1)
                if not self._workers:
                    gpu_cmd = self._build_worker_cmd(exe, threads_per_worker, gpu_index=req_gpu)
                    first = _RapidJsonWorker(gpu_cmd, fallback_cmd=cpu_cmd)
                    self._workers.append(first)
                    self._worker_queue.put(first)
                if self._workers[0].gpu_active:
                    return
                missing = target - len(self._workers)
                if missing <= 0:
                    return
                if missing == 1:
                    w = _RapidJsonWorker(cpu_cmd)
                    self._workers.append(w)
                    self._worker_queue.put(w)
                else:
                    with concurrent.futures.ThreadPoolExecutor(max_workers=missing) as boot_pool:
                        new_workers = list(boot_pool.map(lambda _: _RapidJsonWorker(cpu_cmd), range(missing)))
                    for w in new_workers:
                        self._workers.append(w)
                        self._worker_queue.put(w)
                return

            missing = target - len(self._workers)
            if missing <= 0:
                return
            cmd = self._build_worker_cmd(exe, threads_per_worker, gpu_index=req_gpu)
            fb_cmd = (
                self._build_worker_cmd(exe, threads_per_worker, gpu_index=-1)
                if (engine_kind == "ncnn" and req_gpu >= 0)
                else None
            )
            if missing == 1:
                w = _RapidJsonWorker(cmd, fallback_cmd=fb_cmd)
                self._workers.append(w)
                self._worker_queue.put(w)
            else:
                with concurrent.futures.ThreadPoolExecutor(max_workers=missing) as boot_pool:
                    new_workers = list(
                        boot_pool.map(lambda _: _RapidJsonWorker(cmd, fallback_cmd=fb_cmd), range(missing))
                    )
                for w in new_workers:
                    self._workers.append(w)
                    self._worker_queue.put(w)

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
        *,
        concurrency: int | None = None,
    ) -> tuple[int, list[LineBox]]:
        worker = self._worker_queue.get()
        try:
            if concurrency is not None and getattr(worker, "supports_dyn_concurrency", False):
                data = worker.recognize_base64(img_b64, concurrency=concurrency)
            else:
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

        eff_conc: int | None = None
        if active_workers == 1 and getattr(self._workers[0], "supports_dyn_concurrency", False):
            max_conc = max(1, int(getattr(self._workers[0], "concurrency", _resolve_gpu_concurrency(self.active_tier))))
            eff_conc = select_gpu_concurrency_for_pages(len(work_items), max_concurrency=max_conc, fast=fast)

        if len(work_items) == 1:
            for item in work_items:
                p, boxes = self._recognize_item(*item, concurrency=eff_conc)
                result[p].extend(boxes)
        elif active_workers == 1 and getattr(self._workers[0], "supports_batch", False):
            worker = self._worker_queue.get()
            try:
                if eff_conc is not None:
                    batch_data = worker.recognize_batch_base64([item[1] for item in work_items], concurrency=eff_conc)
                else:
                    batch_data = worker.recognize_batch_base64([item[1] for item in work_items])
            finally:
                self._worker_queue.put(worker)
            for (p, _b64, w, h, roi_bounds), data in zip(work_items, batch_data):
                result[p].extend(
                    _rapidjson_data_to_line_boxes(
                        data,
                        page_num=p,
                        img_w=w,
                        img_h=h,
                        roi_bounds=roi_bounds,
                    )
                )
        elif active_workers == 1:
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
