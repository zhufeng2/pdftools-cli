"""PyMuPDF-powered PDF engine: native text boxes, TOC page detection, atomic/incr write, split, read, audit."""
from __future__ import annotations

import inspect
import os
import re
import tempfile
import time
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.backends.base import OcrBackend
from core.models import LineBox, TocNode
from core.toc_parser import (
    _DOT_LEADER_RE,
    _TOC_HEADER_RE,
    _assemble_visual_lines,
    _extract_trailing_page,
    _filter_page_noise,
    _split_columns,
    compute_page_spans,
    normalize_toc_levels,
    parse_roman,
)

_FILENAME_UNSAFE_RE = re.compile(r'[\\/:*?"<>|\r\n\t]+')
_SECTION_NUM_RE = re.compile(r"^([A-Z]\.\d+(?:\.\d+)*|\d+(?:\.\d+)+|\d+|[A-Z])\b", re.IGNORECASE)
_RIGHT_STRIP_TOKEN_RE = re.compile(r"(?:^|[\s.．·•・…⋯_＿—–\-])(\d{1,4}|[ivxlcdm]{1,6})\s*$", re.IGNORECASE)

RoiTuple = tuple[float, float, float, float]
FULL_PAGE_ROI: RoiTuple = (0.0, 0.0, 1.0, 1.0)


def _norm_roi_key(rois: Sequence[RoiTuple] | None) -> tuple[RoiTuple, ...]:
    if not rois:
        return (FULL_PAGE_ROI,)
    return tuple(
        (
            max(0.0, min(1.0, float(x0))),
            max(0.0, min(1.0, float(y0))),
            max(0.0, min(1.0, float(x1))),
            max(0.0, min(1.0, float(y1))),
        )
        for x0, y0, x1, y1 in rois
    )


def _filter_boxes_to_rois(boxes: Sequence[LineBox], rois: Sequence[RoiTuple]) -> list[LineBox]:
    if not rois or (len(rois) == 1 and rois[0] == FULL_PAGE_ROI):
        return list(boxes)
    out: list[LineBox] = []
    for b in boxes:
        cx = b.x + b.w * 0.5
        cy = b.y + b.h * 0.5
        for x0, y0, x1, y1 in rois:
            if (x0 - 0.02) <= cx <= (x1 + 0.02) and (y0 - 0.02) <= cy <= (y1 + 0.02):
                out.append(b)
                break
    return out


def _backend_supports_rois(ocr_backend: OcrBackend) -> bool:
    try:
        sig = inspect.signature(ocr_backend.ocr_pages)
        return "rois" in sig.parameters
    except (TypeError, ValueError):
        return False


class PageOcrCache:
    """Page-level OCR & native-text cache keyed by (page, accurate, rois) to prevent duplicate OCR."""

    def __init__(self) -> None:
        self._store: dict[tuple[int, bool, tuple[RoiTuple, ...]], list[LineBox]] = {}
        self.ocr_page_ops: int = 0
        self.ocr_unique_pages: set[int] = set()

    def get(
        self,
        page: int,
        *,
        accurate: bool,
        rois: Sequence[RoiTuple] | None = None,
    ) -> list[LineBox] | None:
        key_rois = _norm_roi_key(rois)
        # 1. Exact match or higher quality (accurate satisfies fast)
        for acc_cand in ((True,) if accurate else (True, False)):
            hit = self._store.get((page, acc_cand, key_rois))
            if hit is not None:
                return hit
            # 2. Full-page superset hit satisfies any sub-ROI
            if key_rois != (FULL_PAGE_ROI,):
                full_hit = self._store.get((page, acc_cand, (FULL_PAGE_ROI,)))
                if full_hit is not None:
                    return _filter_boxes_to_rois(full_hit, key_rois)
            # 3. Single top-strip superset hit (e.g. y<=0.55 satisfies y<=0.40)
            if len(key_rois) == 1 and key_rois[0][0] == 0.0 and key_rois[0][1] == 0.0 and key_rois[0][2] == 1.0:
                req_y1 = key_rois[0][3]
                for (p_k, a_k, r_k), val in self._store.items():
                    if p_k == page and a_k == acc_cand and len(r_k) == 1:
                        rx0, ry0, rx1, ry1 = r_k[0]
                        if rx0 == 0.0 and ry0 == 0.0 and rx1 == 1.0 and ry1 >= req_y1:
                            return _filter_boxes_to_rois(val, key_rois)
        return None

    def put(
        self,
        page: int,
        boxes: list[LineBox],
        *,
        accurate: bool,
        rois: Sequence[RoiTuple] | None = None,
        from_ocr: bool = False,
    ) -> None:
        key_rois = _norm_roi_key(rois)
        self._store[(page, accurate, key_rois)] = list(boxes)
        if from_ocr:
            self.ocr_page_ops += 1
            self.ocr_unique_pages.add(page)

    def seed_from_dict(self, boxes_by_page: dict[int, list[LineBox]], *, accurate: bool = False) -> None:
        for p, boxes in boxes_by_page.items():
            self._store.setdefault((int(p), accurate, (FULL_PAGE_ROI,)), list(boxes))


def extract_roman_anchors_from_boxes(toc_boxes: dict[int, list[LineBox]]) -> dict[int, int]:
    """Extract {pdf_page: roman_val} from header/footer Roman numerals on TOC pages."""
    anchors: dict[int, int] = {}
    for p, boxes in toc_boxes.items():
        for b in boxes:
            if b.y < 0.13 or b.y > 0.87:
                for tok in b.text.strip().split():
                    rv = parse_roman(tok)
                    if rv is not None:
                        anchors[p] = rv
    return anchors


def extract_native_page_lines(
    doc: pymupdf.Document,
    pages: Sequence[int],
    *,
    y_max: float | None = None,
) -> dict[int, list[LineBox]]:
    """Extract normalized [0, 1] top-left LineBoxes from a PDF's native text layer."""
    result: dict[int, list[LineBox]] = {}
    total = len(doc)
    y_cap = 1.0 if y_max is None else max(0.05, min(1.0, float(y_max)))

    for p in sorted({int(x) for x in pages if 1 <= int(x) <= total}):
        page = doc[p - 1]
        rect = page.rect
        pw = max(1.0, float(rect.width))
        ph = max(1.0, float(rect.height))
        is_rotated = (page.rotation % 360) != 0
        display_clip = (
            pymupdf.Rect(rect.x0, rect.y0, rect.x1, rect.y0 + ph * y_cap)
            if y_cap < 0.999
            else None
        )
        raw_clip = (display_clip * page.derotation_matrix) if (display_clip is not None and is_rotated) else display_clip
        rot_mat = page.rotation_matrix if is_rotated else None
        raw = page.get_text("dict", clip=raw_clip)
        boxes: list[LineBox] = []

        for block in raw.get("blocks", []):
            if block.get("type") != 0:
                continue
            for line in block.get("lines", []):
                raw_spans = [s for s in line.get("spans", []) if str(s.get("text", "")).strip()]
                if not raw_spans:
                    continue
                span_items: list[tuple[dict[str, Any], pymupdf.Rect]] = []
                for sp in raw_spans:
                    r = pymupdf.Rect(sp["bbox"])
                    if rot_mat is not None:
                        r = r * rot_mat
                    span_items.append((sp, r))
                # Split spans into separate boxes when separated by a wide horizontal gap
                # (preserves detached right-aligned page numbers in digital PDFs).
                groups: list[list[tuple[dict[str, Any], pymupdf.Rect]]] = [[span_items[0]]]
                for item in span_items[1:]:
                    prev_x1 = float(groups[-1][-1][1].x1)
                    cur_x0 = float(item[1].x0)
                    if (cur_x0 - prev_x1) / pw >= 0.035:
                        groups.append([item])
                    else:
                        groups[-1].append(item)

                for grp in groups:
                    text = "".join(str(sp["text"]) for sp, _ in grp).strip()
                    if not text:
                        continue
                    x0 = min(float(r.x0) for _, r in grp)
                    y0 = min(float(r.y0) for _, r in grp)
                    x1 = max(float(r.x1) for _, r in grp)
                    y1 = max(float(r.y1) for _, r in grp)
                    boxes.append(
                        LineBox(
                            text=text,
                            x=max(0.0, (x0 - rect.x0) / pw),
                            y=max(0.0, (y0 - rect.y0) / ph),
                            w=max(0.0, (x1 - x0) / pw),
                            h=max(0.0, (y1 - y0) / ph),
                            page=p,
                            confidence=1.0,
                        )
                    )

        boxes.sort(key=lambda b: (round(b.y, 3), b.x))
        result[p] = boxes
    return result


def has_native_text_layer(doc: pymupdf.Document, sample_pages: Sequence[int] | None = None) -> bool:
    """Return True if the PDF has usable native text (digital PDF vs scanned image PDF)."""
    total = len(doc)
    if total == 0:
        return False
    if sample_pages is None:
        pages = list(range(1, min(25, total) + 1))
    else:
        pages = [p for p in sample_pages if 1 <= p <= total]
    if not pages:
        return False

    non_empty = 0
    for p in pages:
        txt = doc[p - 1].get_text("text").strip()
        if len(re.sub(r"\s+", "", txt)) >= 20:
            non_empty += 1
    return non_empty >= max(1, min(3, len(pages) // 3))


def get_pages_lines(
    pdf_path: str | Path,
    pages: Sequence[int],
    *,
    ocr_backend: OcrBackend | None = None,
    fast: bool = False,
    y_max: float | None = None,
    rois: Sequence[RoiTuple] | None = None,
    languages: Sequence[str] | None = None,
    force_ocr: bool = False,
    page_cache: PageOcrCache | None = None,
) -> tuple[dict[int, list[LineBox]], str]:
    """Fetch LineBoxes for 1-based pages from cache/native text layer, falling back to ROI OCR."""
    unique_pages = sorted({int(p) for p in pages if int(p) >= 1})
    if not unique_pages:
        return {}, "native"

    eff_rois: tuple[RoiTuple, ...] = (
        _norm_roi_key(rois)
        if rois
        else ((0.0, 0.0, 1.0, max(0.05, min(1.0, float(y_max)))),)
        if y_max is not None and float(y_max) < 1.0
        else (FULL_PAGE_ROI,)
    )
    accurate = not fast

    result: dict[int, list[LineBox]] = {}
    uncached: list[int] = []
    for p in unique_pages:
        if page_cache is not None and not force_ocr:
            cached = page_cache.get(p, accurate=accurate, rois=eff_rois)
            if cached is not None:
                result[p] = cached
                continue
        uncached.append(p)

    if not uncached:
        return result, (ocr_backend.name if ocr_backend is not None else "native")

    need_ocr: list[int] = []
    with pymupdf.open(str(pdf_path)) as doc:
        total = len(doc)
        uncached = [p for p in uncached if 1 <= p <= total]
        if not uncached:
            return result, "native"
        if force_ocr:
            need_ocr = list(uncached)
        else:
            native_y_max = (
                eff_rois[0][3]
                if len(eff_rois) == 1 and eff_rois[0][0] <= 0.001 and eff_rois[0][1] <= 0.001 and eff_rois[0][2] >= 0.999
                else None
            )
            native = extract_native_page_lines(doc, uncached, y_max=native_y_max)
            for p in uncached:
                raw_boxes = native.get(p, [])
                filtered = _filter_boxes_to_rois(raw_boxes, eff_rois)
                result[p] = filtered
                char_count = sum(len(b.text.strip()) for b in raw_boxes)
                if char_count < 15:
                    need_ocr.append(p)
                elif page_cache is not None:
                    page_cache.put(p, filtered, accurate=True, rois=eff_rois, from_ocr=False)

    source = "native"
    if need_ocr and ocr_backend is not None:
        if _backend_supports_rois(ocr_backend):
            ocr_res = ocr_backend.ocr_pages(
                pdf_path,
                need_ocr,
                fast=fast,
                languages=languages,
                rois=eff_rois,
            )  # type: ignore[call-arg]
            for p in need_ocr:
                ocr_boxes = ocr_res.get(p, [])
                if ocr_boxes or not result.get(p):
                    result[p] = ocr_boxes
                if page_cache is not None:
                    page_cache.put(p, result[p], accurate=accurate, rois=eff_rois, from_ocr=True)
        else:
            fallback_y_max = (
                eff_rois[0][3]
                if len(eff_rois) == 1 and eff_rois[0][0] <= 0.001 and eff_rois[0][1] <= 0.001 and eff_rois[0][2] >= 0.999
                else None
            )
            ocr_res = ocr_backend.ocr_pages(
                pdf_path,
                need_ocr,
                fast=fast,
                languages=languages,
                y_max=fallback_y_max,
            )
            for p in need_ocr:
                raw_ocr = ocr_res.get(p, [])
                filtered_ocr = _filter_boxes_to_rois(raw_ocr, eff_rois)
                if filtered_ocr or not result.get(p):
                    result[p] = filtered_ocr
                if page_cache is not None:
                    full_roi = (0.0, 0.0, 1.0, fallback_y_max) if fallback_y_max is not None else FULL_PAGE_ROI
                    page_cache.put(p, raw_ocr, accurate=accurate, rois=(full_roi,), from_ocr=True)
        source = ocr_backend.name
    elif need_ocr:
        for p in need_ocr:
            result.setdefault(p, [])

    return result, source


def _score_toc_page(boxes: Sequence[LineBox]) -> dict[str, Any]:
    """Compute TOC likelihood signals for a single page."""
    has_heading = False
    roman_footer_or_header: int | None = None

    for b in boxes:
        t = b.text.strip()
        if b.y < 0.32 and _TOC_HEADER_RE.match(t):
            has_heading = True
        if b.y < 0.13:
            cleaned = re.sub(r"\b(?:\d{1,4}|[ivxlcdm]{1,6})\b", "", t, flags=re.IGNORECASE).strip()
            if _TOC_HEADER_RE.match(cleaned):
                has_heading = True
        if b.y < 0.13 or b.y > 0.87:
            for tok in t.split():
                rv = parse_roman(tok)
                if rv is not None:
                    roman_footer_or_header = rv

    # Also check horizontally merged top lines (handles wide-kerned Chinese "目   录" split across boxes)
    top_boxes = [b for b in boxes if b.y < 0.34]
    if top_boxes and not has_heading:
        for vl in _assemble_visual_lines(top_boxes, col_x_min=0.0, col_x_max=1.0, col_idx=0):
            vt = vl.text.strip()
            if _TOC_HEADER_RE.match(vt):
                has_heading = True
                break
            if vl.y_top < 0.13:
                cleaned = re.sub(r"\b(?:\d{1,4}|[ivxlcdm]{1,6})\b", "", vt, flags=re.IGNORECASE).strip()
                if _TOC_HEADER_RE.match(cleaned):
                    has_heading = True
                    break

    filtered = _filter_page_noise(boxes)
    columns = _split_columns(filtered)
    total_vlines = 0
    entry_lines = 0
    dot_leader_lines = 0
    long_prose_lines = 0

    for col_idx, (col_boxes, col_x_min, col_x_max) in enumerate(columns):
        vlines = _assemble_visual_lines(
            col_boxes,
            col_x_min=col_x_min,
            col_x_max=col_x_max,
            col_idx=col_idx,
        )
        total_vlines += len(vlines)
        for vl in vlines:
            title, book_page, _, _, _ = _extract_trailing_page(vl)
            if _DOT_LEADER_RE.search(vl.text):
                dot_leader_lines += 1
            if book_page is not None and title:
                entry_lines += 1
            elif len(vl.text) >= 65 and not _DOT_LEADER_RE.search(vl.text):
                long_prose_lines += 1

    density = entry_lines / max(1, total_vlines)
    return {
        "has_heading": has_heading,
        "entry_lines": entry_lines,
        "total_lines": total_vlines,
        "dot_leader_lines": dot_leader_lines,
        "long_prose_lines": long_prose_lines,
        "density": density,
        "roman_page": roman_footer_or_header,
    }


def _score_right_strip_probe(boxes: Sequence[LineBox], total_pages: int) -> dict[str, Any]:
    """Score a lightweight right-25%-strip (+ optional top banner) .fast probe for TOC features."""
    has_heading = False
    roman_page: int | None = None
    tokens: list[tuple[float, int, bool]] = []  # (y_center, numeric_val, is_roman)

    for b in boxes:
        t = b.text.strip()
        if not t:
            continue
        if b.y < 0.30 and _TOC_HEADER_RE.match(t):
            has_heading = True
        if b.y < 0.13:
            cleaned = re.sub(r"\b(?:\d{1,4}|[ivxlcdm]{1,6})\b", "", t, flags=re.IGNORECASE).strip()
            if _TOC_HEADER_RE.match(cleaned):
                has_heading = True
        if b.y < 0.11 or b.y > 0.89:
            for tok in t.split():
                rv = parse_roman(tok)
                if rv is not None:
                    roman_page = rv
            continue

        # Only consider tokens sitting in the page-number strip (x_right >= 0.72 or middle-column probe)
        if b.x_right < 0.35:
            continue
        # Reject long body prose lines when probing narrow strips
        if len(t) > 18 and not _DOT_LEADER_RE.search(t):
            continue
        m = _RIGHT_STRIP_TOKEN_RE.search(t)
        if not m:
            continue
        tok = m.group(1)
        if tok.isdigit():
            val = int(tok)
            if 1 <= val <= max(total_pages + 50, 999):
                tokens.append((b.y_center, val, False))
        else:
            rv = parse_roman(tok)
            if rv is not None:
                tokens.append((b.y_center, rv, True))

    tokens.sort(key=lambda item: item[0])
    # Deduplicate tokens sitting on nearly the same baseline
    dedup: list[tuple[float, int, bool]] = []
    for item in tokens:
        if not dedup or abs(item[0] - dedup[-1][0]) > 0.008:
            dedup.append(item)
        else:
            dedup[-1] = item

    count = len(dedup)
    y_span = (dedup[-1][0] - dedup[0][0]) if count >= 2 else 0.0
    mono_pairs = 0
    total_pairs = max(0, count - 1)
    for i in range(total_pairs):
        _, v1, r1 = dedup[i]
        _, v2, r2 = dedup[i + 1]
        if (r1 and not r2) or (r1 == r2 and v2 >= v1):
            mono_pairs += 1
    mono_ratio = (mono_pairs / total_pairs) if total_pairs > 0 else 0.0

    first_num = dedup[0][1] if dedup and not dedup[0][2] else None
    is_toc = (
        (count >= 4 and y_span >= 0.12 and mono_ratio >= 0.55)
        or (count >= 6 and y_span >= 0.15 and mono_ratio >= 0.45)
        or (has_heading and count >= 2)
    )
    return {
        "is_toc": is_toc,
        "has_heading": has_heading,
        "count": count,
        "first_num": first_num,
        "y_span": round(y_span, 3),
        "mono_ratio": round(mono_ratio, 3),
        "roman_page": roman_page,
    }


def detect_toc_pages(
    pdf_path: str | Path,
    *,
    ocr_backend: OcrBackend | None = None,
    max_scan_pages: int = 35,
    page_cache: PageOcrCache | None = None,
) -> dict[str, Any]:
    """Automatically detect contiguous 1-based TOC range using streaming .fast right-strip probe + early stop.

    Digital PDFs inspect native text directly. Scanned PDFs run lightweight .fast Latin/digit OCR
    on the right 25% page-number strip in small streaming batches with a SEARCHING -> IN_TOC -> DONE
    state machine (breaking immediately after 2 consecutive non-TOC pages once IN_TOC).
    """
    t0 = time.perf_counter()
    with pymupdf.open(str(pdf_path)) as doc:
        total_pages = len(doc)
        if total_pages == 0:
            raise ValueError("PDF has 0 pages")
        native_ok = has_native_text_layer(doc, list(range(1, min(25, total_pages) + 1)))
        if native_ok:
            scan_limit = min(max_scan_pages, total_pages)
            page_boxes = extract_native_page_lines(doc, list(range(1, scan_limit + 1)))
        else:
            page_boxes = {}

    is_scanned = not native_ok
    if not is_scanned:
        if page_cache is not None:
            for p, boxes in page_boxes.items():
                page_cache.put(p, boxes, accurate=True, rois=(FULL_PAGE_ROI,), from_ocr=False)
        scores: dict[int, dict[str, Any]] = {
            p: _score_toc_page(page_boxes.get(p, [])) for p in range(1, len(page_boxes) + 1)
        }
        start_page: int | None = None
        for p in range(1, len(page_boxes) + 1):
            s = scores[p]
            nxt_entries = scores.get(p + 1, {}).get("entry_lines", 0)
            if s["has_heading"] and (s["entry_lines"] >= 3 or (s["entry_lines"] >= 1 and nxt_entries >= 4)):
                start_page = p
                break
        if start_page is None:
            for p in range(1, len(page_boxes) + 1):
                s = scores[p]
                if s["entry_lines"] >= 6 and s["density"] >= 0.40 and s["long_prose_lines"] <= 2:
                    start_page = p
                    break
        if start_page is None:
            return {
                "found": False,
                "start_page": None,
                "end_page": None,
                "is_scanned": False,
                "total_pages": total_pages,
                "roman_anchors": {},
                "cached_fast_boxes": page_boxes,
                "probe_pages": len(page_boxes),
                "toc_probe_ms": round((time.perf_counter() - t0) * 1000.0, 2),
            }

        end_page = start_page
        p = start_page + 1
        hard_cap = min(total_pages, max(max_scan_pages, start_page + 25))
        while p <= hard_cap:
            if p not in scores:
                ext_end = min(hard_cap, p + 9)
                ext_pages = list(range(p, ext_end + 1))
                with pymupdf.open(str(pdf_path)) as doc:
                    ext_boxes = extract_native_page_lines(doc, ext_pages)
                page_boxes.update(ext_boxes)
                for ep in ext_pages:
                    if page_cache is not None:
                        page_cache.put(ep, page_boxes.get(ep, []), accurate=True, rois=(FULL_PAGE_ROI,), from_ocr=False)
                    scores[ep] = _score_toc_page(page_boxes.get(ep, []))
            s = scores[p]
            is_cont = (
                (s["entry_lines"] >= 4 and s["density"] >= 0.30 and s["long_prose_lines"] <= 3)
                or (s["entry_lines"] >= 6 and s["density"] >= 0.20 and s["long_prose_lines"] <= 2)
                or (s["entry_lines"] >= 2 and s["density"] >= 0.35 and s["long_prose_lines"] == 0)
                or (s["has_heading"] and s["entry_lines"] >= 2)
            )
            if is_cont:
                end_page = p
                p += 1
            else:
                break

        roman_anchors = {
            tp: int(scores[tp]["roman_page"])
            for tp in range(start_page, end_page + 1)
            if scores[tp].get("roman_page") is not None
        }
        return {
            "found": True,
            "start_page": start_page,
            "end_page": end_page,
            "is_scanned": False,
            "total_pages": total_pages,
            "roman_anchors": roman_anchors,
            "cached_fast_boxes": page_boxes,
            "probe_pages": len(page_boxes),
            "toc_probe_ms": round((time.perf_counter() - t0) * 1000.0, 2),
        }

    # Scanned PDF path: streaming .fast right-25%-strip probe with SEARCHING -> IN_TOC -> DONE state machine
    if ocr_backend is None:
        raise RuntimeError("Scanned PDF detected and no OCR backend available")

    supports_rois = _backend_supports_rois(ocr_backend)
    right_strip_roi: tuple[RoiTuple, ...] = ((0.75, 0.0, 1.0, 1.0),)
    right_plus_top_rois: tuple[RoiTuple, ...] = ((0.75, 0.0, 1.0, 1.0), (0.0, 0.0, 1.0, 0.22))
    mid_strip_roi: tuple[RoiTuple, ...] = ((0.38, 0.08, 0.54, 0.92),)

    state = "SEARCHING"
    start_page = None
    end_page = None
    start_probe: dict[str, Any] = {}
    consecutive_misses = 0
    probed_pages = 0
    roman_anchors: dict[int, int] = {}
    hard_cap = min(total_pages, max(max_scan_pages, 35))
    search_cap = min(total_pages, 25)
    batch_size = 4

    cur = 1
    while cur <= hard_cap and state != "DONE":
        if state == "SEARCHING" and cur > search_cap:
            break
        batch_end = min(hard_cap if state == "IN_TOC" else search_cap, cur + batch_size - 1)
        batch_pages = list(range(cur, batch_end + 1))

        # Pages 1..15 also include top 22% banner strip to catch 1-page short TOCs with "Contents"
        use_rois = right_plus_top_rois if cur <= 15 else right_strip_roi
        if supports_rois:
            batch_boxes = ocr_backend.ocr_pages(
                pdf_path,
                batch_pages,
                fast=True,
                languages=["en-US"],
                rois=use_rois,
            )  # type: ignore[call-arg]
            probed_pages += len(batch_pages)
            if page_cache is not None:
                for bp_num in batch_pages:
                    page_cache.put(bp_num, batch_boxes.get(bp_num, []), accurate=False, rois=use_rois, from_ocr=True)
        else:
            batch_boxes = ocr_backend.ocr_pages(pdf_path, batch_pages, fast=True)
            probed_pages += len(batch_pages)
            if page_cache is not None:
                for bp_num in batch_pages:
                    page_cache.put(bp_num, batch_boxes.get(bp_num, []), accurate=False, rois=(FULL_PAGE_ROI,), from_ocr=True)

        for p in batch_pages:
            boxes = batch_boxes.get(p, [])
            if supports_rois:
                probe = _score_right_strip_probe(boxes, total_pages)
                if state == "IN_TOC" and not probe["is_toc"] and probe["count"] >= 2 and probe["mono_ratio"] >= 0.50:
                    probe["is_toc"] = True
            else:
                full_s = _score_toc_page(boxes)
                is_cont_full = (
                    state == "IN_TOC"
                    and full_s["entry_lines"] >= 2
                    and full_s["density"] >= 0.35
                    and full_s["long_prose_lines"] == 0
                )
                probe = {
                    "is_toc": (
                        is_cont_full
                        or (full_s["has_heading"] and full_s["entry_lines"] >= 2)
                        or (full_s["entry_lines"] >= 4 and full_s["density"] >= 0.30 and full_s["long_prose_lines"] <= 3)
                    ),
                    "has_heading": full_s["has_heading"],
                    "count": full_s["entry_lines"],
                    "first_num": None,
                    "roman_page": full_s["roman_page"],
                }

            # Short 1-page Chinese TOC fallback (pages 1..15 with 1..3 right-strip numbers): check top 25% CJK banner
            if supports_rois and state == "SEARCHING" and p <= 15 and not probe["is_toc"] and 1 <= probe["count"] <= 3:
                top_boxes = ocr_backend.ocr_pages(
                    pdf_path,
                    [p],
                    fast=True,
                    rois=((0.0, 0.0, 1.0, 0.25),),
                )  # type: ignore[call-arg]
                probed_pages += 1
                merged_p = boxes + top_boxes.get(p, [])
                probe = _score_right_strip_probe(merged_p, total_pages)

            # 2-column short tail page guard: only if isolated right-aligned page numbers appear in middle gutter
            if supports_rois and state == "IN_TOC" and not probe["is_toc"] and consecutive_misses == 0:
                mid_boxes = ocr_backend.ocr_pages(
                    pdf_path,
                    [p],
                    fast=True,
                    languages=["en-US"],
                    rois=mid_strip_roi,
                )  # type: ignore[call-arg]
                probed_pages += 1
                # Filter to isolated short page-number boxes only (never body prose/formulas)
                iso_mid = [b for b in mid_boxes.get(p, []) if len(b.text.strip()) <= 8]
                mid_probe = _score_right_strip_probe(iso_mid, total_pages)
                if mid_probe["count"] >= 3 and mid_probe["y_span"] >= 0.12 and mid_probe["mono_ratio"] >= 0.70:
                    probe["is_toc"] = True

            if probe["is_toc"]:
                if state == "SEARCHING":
                    state = "IN_TOC"
                    start_page = p
                    end_page = p
                    start_probe = probe
                    consecutive_misses = 0
                else:
                    end_page = p
                    consecutive_misses = 0
                if probe.get("roman_page") is not None:
                    roman_anchors[p] = int(probe["roman_page"])
            elif state == "IN_TOC":
                consecutive_misses += 1
                if consecutive_misses >= 2:
                    state = "DONE"
                    break

        cur = batch_end + 1

    # Backward 1-2 page guard: if .fast missed an opening TOC page with sparse 1-digit numbers (e.g. 1,2,4,6,8),
    # verify start_page - 1 on the right-25% strip in .accurate (~60ms) whenever start_page lacks heading or starts > page 3.
    if (
        supports_rois
        and start_page is not None
        and start_page > 1
        and (not start_probe.get("has_heading") or (start_probe.get("first_num") or 99) > 3)
    ):
        for back_p in (start_page - 1, start_page - 2):
            if back_p < 1:
                break
            back_boxes = ocr_backend.ocr_pages(
                pdf_path,
                [back_p],
                fast=False,
                rois=right_strip_roi,
            )  # type: ignore[call-arg]
            probed_pages += 1
            bp_probe = _score_right_strip_probe(back_boxes.get(back_p, []), total_pages)
            if bp_probe["is_toc"]:
                start_page = back_p
                if bp_probe.get("roman_page") is not None:
                    roman_anchors[back_p] = int(bp_probe["roman_page"])
                if bp_probe.get("has_heading") or (bp_probe.get("first_num") is not None and bp_probe["first_num"] <= 3):
                    break
            else:
                break

    elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 2)
    if start_page is None or end_page is None:
        return {
            "found": False,
            "start_page": None,
            "end_page": None,
            "is_scanned": True,
            "total_pages": total_pages,
            "roman_anchors": {},
            "cached_fast_boxes": {},
            "probe_pages": probed_pages,
            "toc_probe_ms": elapsed_ms,
        }

    return {
        "found": True,
        "start_page": start_page,
        "end_page": end_page,
        "is_scanned": True,
        "total_pages": total_pages,
        "roman_anchors": roman_anchors,
        "cached_fast_boxes": {},
        "probe_pages": probed_pages,
        "toc_probe_ms": elapsed_ms,
    }


def _build_page_labels(
    offset: int,
    total_pages: int,
    *,
    roman_start_page: int | None = None,
) -> list[dict[str, Any]]:
    """Build PDF /PageLabels definitions (cover + Roman front-matter + Arabic body)."""
    if offset <= 0 or offset >= total_pages:
        return [{"startpage": 0, "style": "D", "prefix": "", "firstpagenum": 1}]

    labels: list[dict[str, Any]] = []
    if roman_start_page is not None and 2 <= roman_start_page <= offset:
        labels.append({"startpage": 0, "style": "A", "prefix": "", "firstpagenum": 1})
        labels.append({"startpage": roman_start_page - 1, "style": "r", "prefix": "", "firstpagenum": 1})
    else:
        labels.append({"startpage": 0, "style": "r", "prefix": "", "firstpagenum": 1})

    labels.append({"startpage": offset, "style": "D", "prefix": "", "firstpagenum": 1})
    return labels


def write_bookmarks_and_labels(
    pdf_path: str | Path,
    nodes: Sequence[TocNode],
    *,
    offset: int = 0,
    output_path: str | Path | None = None,
    write_page_labels: bool = True,
    roman_start_page: int | None = None,
) -> dict[str, Any]:
    """Write multi-level /Outlines and optional /PageLabels to PDF.

    Default behavior (when output_path is None):
      - Incremental in-place save (`doc.saveIncr()`) for instant zero-bloat updates.
      - Automatic fallback to same-directory hidden temp file + `os.replace()` when
        incremental save is unsupported (e.g. damaged xref table), always cleaning up
        temporary files in `finally`.
    """
    t0 = time.perf_counter()
    src = Path(pdf_path).resolve()
    dest = Path(output_path).resolve() if output_path is not None else src
    in_place = dest == src

    # Work on normalized copy of nodes so caller's list is clean too
    normalize_toc_levels(nodes)

    save_mode = "explicit_output"
    tmp_path: Path | None = None
    try:
        need_atomic_fallback = False
        orig_size = src.stat().st_size if in_place else None
        with pymupdf.open(str(src)) as doc:
            total_pages = len(doc)
            toc_rows: list[list[Any]] = []
            for node in nodes:
                if not (1 <= node.pdf_page <= total_pages):
                    raise ValueError(
                        f"Bookmark '{node.title}' points to out-of-range page {node.pdf_page} (1..{total_pages})"
                    )
                toc_rows.append([int(node.level), node.title, int(node.pdf_page)])

            doc.set_toc(toc_rows, collapse=2)
            labels_written = False
            if write_page_labels and offset > 0 and offset < total_pages:
                doc.set_page_labels(_build_page_labels(offset, total_pages, roman_start_page=roman_start_page))
                labels_written = True

            if in_place:
                can_incr = bool(doc.can_save_incrementally())
                saved_incr = False
                if can_incr:
                    try:
                        doc.saveIncr()
                        save_mode = "incremental"
                        saved_incr = True
                    except (RuntimeError, OSError):
                        saved_incr = False
                        need_atomic_fallback = True
                else:
                    fd, tmp_name = tempfile.mkstemp(
                        prefix=f".{src.stem}_",
                        suffix=".pdf.tmp",
                        dir=str(src.parent),
                    )
                    os.close(fd)
                    tmp_path = Path(tmp_name)
                    doc.save(str(tmp_path), garbage=3, deflate=True, encryption=pymupdf.PDF_ENCRYPT_KEEP)
                    save_mode = "atomic_replace"
            else:
                dest.parent.mkdir(parents=True, exist_ok=True)
                fd, tmp_name = tempfile.mkstemp(
                    prefix=f".{dest.stem}_",
                    suffix=".pdf.tmp",
                    dir=str(dest.parent),
                )
                os.close(fd)
                tmp_path = Path(tmp_name)
                doc.save(str(tmp_path), garbage=3, deflate=True, encryption=pymupdf.PDF_ENCRYPT_KEEP)
                save_mode = "explicit_output"

        if need_atomic_fallback:
            # Close handle first so truncation works on Windows too, restoring src to exact orig_size
            if orig_size is not None and src.exists() and src.stat().st_size > orig_size:
                os.truncate(src, orig_size)
            with pymupdf.open(str(src)) as doc2:
                doc2.set_toc(toc_rows, collapse=2)
                if labels_written:
                    doc2.set_page_labels(_build_page_labels(offset, total_pages, roman_start_page=roman_start_page))
                fd, tmp_name = tempfile.mkstemp(
                    prefix=f".{src.stem}_",
                    suffix=".pdf.tmp",
                    dir=str(src.parent),
                )
                os.close(fd)
                tmp_path = Path(tmp_name)
                doc2.save(str(tmp_path), garbage=3, deflate=True, encryption=pymupdf.PDF_ENCRYPT_KEEP)
                save_mode = "atomic_replace"

        if tmp_path is not None:
            os.replace(tmp_path, dest)
    finally:
        if tmp_path is not None and tmp_path.exists():
            tmp_path.unlink()

    elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 2)
    return {
        "output_path": str(dest),
        "save_mode": save_mode,
        "elapsed_ms": elapsed_ms,
        "bookmark_count": len(toc_rows),
        "page_labels_written": labels_written,
    }


def get_outline(
    pdf_path: str | Path,
    *,
    max_level: int | None = None,
) -> tuple[list[TocNode], int]:
    """Read existing PDF bookmarks and compute inclusive [pdf_page, pdf_end] spans."""
    with pymupdf.open(str(pdf_path)) as doc:
        total_pages = len(doc)
        raw_toc = doc.get_toc()

    nodes: list[TocNode] = []
    for entry in raw_toc:
        lvl = int(entry[0])
        title = str(entry[1]).strip()
        pg = int(entry[2])
        nodes.append(
            TocNode(
                level=lvl,
                title=title,
                book_page=None,
                pdf_page=pg,
                is_absolute=True,
            )
        )

    compute_page_spans(nodes, total_pages)
    if max_level is not None:
        nodes = [n for n in nodes if n.level <= max_level]
    return nodes, total_pages


def _match_section_node(nodes: Sequence[TocNode], query: str) -> TocNode | None:
    q = query.strip()
    if not q:
        return None
    q_low = q.lower()

    # Pass 1: exact section number prefix match (e.g. "2.1.6" -> "2.1.6 Some Frequently...")
    for node in nodes:
        m = _SECTION_NUM_RE.match(node.title.strip())
        if m and m.group(1).lower() == q_low:
            return node

    # Pass 2: title starts with query
    for node in nodes:
        if node.title.strip().lower().startswith(q_low):
            return node

    # Pass 3: case-insensitive substring match (prefer deeper/more specific or earliest)
    for node in nodes:
        if q_low in node.title.lower():
            return node

    return None


def read_section_text(
    pdf_path: str | Path,
    section_query: str,
    *,
    max_pages: int = 10,
    ocr_backend: OcrBackend | None = None,
) -> dict[str, Any]:
    """Extract text ONLY for the pages belonging to a matched outline section."""
    nodes, total_pages = get_outline(pdf_path)
    if not nodes:
        raise ValueError("PDF has no bookmarks/outline. Run 'pdftools-cli auto' first.")

    target = _match_section_node(nodes, section_query)
    if target is None:
        raise LookupError(f"Section matching {section_query!r} not found in PDF outline")
    if not (1 <= target.pdf_page <= total_pages):
        raise ValueError(
            f"Matched section '{target.title}' has invalid PDF page {target.pdf_page} (1..{total_pages})"
        )

    end_page = target.pdf_end if target.pdf_end >= target.pdf_page else target.pdf_page
    total_sec_pages = end_page - target.pdf_page + 1
    capped_end = min(end_page, target.pdf_page + max(1, max_pages) - 1)
    pages_to_read = list(range(target.pdf_page, capped_end + 1))

    page_boxes, source = get_pages_lines(
        pdf_path,
        pages_to_read,
        ocr_backend=ocr_backend,
        fast=False,
    )

    page_texts: list[dict[str, Any]] = []
    for p in pages_to_read:
        boxes = page_boxes.get(p, [])
        text = "\n".join(b.text for b in boxes)
        page_texts.append({"pdf_page": p, "char_count": len(text), "text": text})

    return {
        "section": target.to_dict(),
        "pages_read": pages_to_read,
        "total_section_pages": total_sec_pages,
        "truncated": capped_end < end_page,
        "source": source,
        "pages": page_texts,
    }


def _safe_filename(title: str, max_len: int = 60) -> str:
    cleaned = _FILENAME_UNSAFE_RE.sub("_", title.strip())
    cleaned = re.sub(r"\s+", " ", cleaned).strip(" ._")
    if not cleaned:
        cleaned = "section"
    return cleaned[:max_len].rstrip(" ._")


def split_pdf_by_level(
    pdf_path: str | Path,
    *,
    level: int = 1,
    output_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Split PDF by bookmark level and preserve shifted sub-bookmarks in each output chapter PDF."""
    src = Path(pdf_path).resolve()
    nodes, total_pages = get_outline(src)
    if not nodes:
        raise ValueError("PDF has no bookmarks/outline to split by. Run 'pdftools-cli auto' first.")

    out_dir = Path(output_dir).resolve() if output_dir else src.parent / f"{src.stem}_chapters"
    out_dir.mkdir(parents=True, exist_ok=True)

    target_indices = [
        i
        for i, n in enumerate(nodes)
        if n.level == level and 1 <= n.pdf_page <= total_pages
    ]
    if not target_indices:
        raise ValueError(f"No valid bookmarks found at level {level}")

    created: list[dict[str, Any]] = []
    with pymupdf.open(str(src)) as src_doc:
        for seq, idx in enumerate(target_indices, start=1):
            chap = nodes[idx]
            start_p = chap.pdf_page
            end_p = chap.pdf_end if chap.pdf_end >= start_p else start_p

            # Collect this chapter node + all descendant sub-bookmarks before next node of <= level
            sub_nodes: list[TocNode] = []
            for j in range(idx, len(nodes)):
                cand = nodes[j]
                if j > idx and cand.level <= level:
                    break
                if start_p <= cand.pdf_page <= end_p:
                    sub_nodes.append(
                        TocNode(
                            level=max(1, cand.level - level + 1),
                            title=cand.title,
                            book_page=None,
                            pdf_page=cand.pdf_page - start_p + 1,
                            is_absolute=True,
                        )
                    )

            normalize_toc_levels(sub_nodes)
            sub_toc = [[n.level, n.title, n.pdf_page] for n in sub_nodes]

            filename = f"{seq:02d}_{_safe_filename(chap.title)}.pdf"
            out_path = out_dir / filename
            if out_path.resolve() == src or (out_path.exists() and os.path.samefile(out_path, src)):
                raise ValueError(f"Split output path '{out_path}' would overwrite source PDF '{src}'")

            fd, tmp_name = tempfile.mkstemp(
                prefix=f".{out_path.stem}_",
                suffix=".pdf.tmp",
                dir=str(out_dir),
            )
            os.close(fd)
            tmp_chap = Path(tmp_name)
            out_doc = pymupdf.open()
            closed = False
            try:
                out_doc.insert_pdf(src_doc, from_page=start_p - 1, to_page=end_p - 1)
                if sub_toc:
                    out_doc.set_toc(sub_toc)
                out_doc.save(str(tmp_chap), garbage=3, deflate=True)
                out_doc.close()
                closed = True
                os.replace(tmp_chap, out_path)
            except Exception:
                if not closed:
                    out_doc.close()
                if tmp_chap.exists():
                    tmp_chap.unlink()
                raise

            created.append(
                {
                    "index": seq,
                    "title": chap.title,
                    "path": str(out_path),
                    "source_pages": [start_p, end_p],
                    "page_count": end_p - start_p + 1,
                    "sub_bookmarks": len(sub_toc),
                }
            )

    return {
        "source_pdf": str(src),
        "output_dir": str(out_dir),
        "level": level,
        "chapters_created": len(created),
        "files": created,
    }


def audit_pdf(pdf_path: str | Path) -> dict[str, Any]:
    """Audit a single PDF for text layer, bookmark health, hierarchy depth, and page labels."""
    p = Path(pdf_path).resolve()
    with pymupdf.open(str(p)) as doc:
        total_pages = len(doc)
        native = has_native_text_layer(doc, list(range(1, min(15, total_pages) + 1)))
        raw_toc = doc.get_toc()
        page_labels = doc.get_page_labels()

    invalid_pages = [
        {"index": i, "title": str(row[1]), "pdf_page": int(row[2])}
        for i, row in enumerate(raw_toc)
        if not (1 <= int(row[2]) <= total_pages)
    ]
    levels = sorted({int(row[0]) for row in raw_toc})
    non_monotonic = 0
    prev_p = 0
    for row in raw_toc:
        pg = int(row[2])
        if 1 <= pg <= total_pages:
            if pg < prev_p:
                non_monotonic += 1
            prev_p = pg

    issues: list[str] = []
    if not raw_toc:
        issues.append("missing_outline")
    if invalid_pages:
        issues.append(f"invalid_page_targets:{len(invalid_pages)}")
    if len(raw_toc) >= 15 and levels == [1]:
        issues.append("flat_hierarchy_only_level_1")
    if not page_labels:
        issues.append("missing_page_labels")
    if non_monotonic > 0:
        issues.append(f"non_monotonic_entries:{non_monotonic}")

    return {
        "pdf_path": str(p),
        "total_pages": total_pages,
        "is_scanned": not native,
        "bookmark_count": len(raw_toc),
        "levels": levels,
        "page_label_count": len(page_labels),
        "invalid_page_targets": len(invalid_pages),
        "non_monotonic_entries": non_monotonic,
        "healthy": len(issues) == 0,
        "issues": issues,
    }
