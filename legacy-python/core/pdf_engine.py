"""PyMuPDF-powered PDF engine: native text boxes, TOC page detection, atomic/incr write, split, read, audit."""
from __future__ import annotations

import inspect
import os
import re
import tempfile
import time
import unicodedata
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.backends.base import OcrBackend
from core.models import LineBox, TocNode
from core.toc_parser import (
    _DOT_LEADER_RE,
    _assemble_visual_lines,
    _filter_page_noise,
    _split_columns,
    compute_page_spans,
    extract_loose_page_token,
    is_non_toc_list_header,
    is_toc_header,
    normalize_toc_levels,
    parse_roman,
)

_FILENAME_UNSAFE_RE = re.compile(r'[\\/:*?"<>|\r\n\t]+')
_SECTION_NUM_RE = re.compile(r"^([A-Z]\.\d+(?:\.\d+)*|\d+(?:\.\d+)+|\d+|[A-Z])\b", re.IGNORECASE)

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
        self._store: dict[tuple[int, bool, tuple[RoiTuple, ...]], tuple[list[LineBox], bool]] = {}
        self.ocr_page_ops: int = 0
        self.ocr_unique_pages: set[int] = set()

    def get(
        self,
        page: int,
        *,
        accurate: bool,
        rois: Sequence[RoiTuple] | None = None,
        ocr_only: bool = False,
    ) -> list[LineBox] | None:
        key_rois = _norm_roi_key(rois)
        # 1. Exact match or higher quality (accurate satisfies fast)
        for acc_cand in ((True,) if accurate else (True, False)):
            hit = self._store.get((page, acc_cand, key_rois))
            if hit is not None and (not ocr_only or hit[1]):
                return hit[0]
            # 2. Full-page superset hit satisfies any sub-ROI
            if key_rois != (FULL_PAGE_ROI,):
                full_hit = self._store.get((page, acc_cand, (FULL_PAGE_ROI,)))
                if full_hit is not None and (not ocr_only or full_hit[1]):
                    return _filter_boxes_to_rois(full_hit[0], key_rois)
            # 3. Single top-strip superset hit (e.g. y<=0.55 satisfies y<=0.40)
            if len(key_rois) == 1 and key_rois[0][0] == 0.0 and key_rois[0][1] == 0.0 and key_rois[0][2] == 1.0:
                req_y1 = key_rois[0][3]
                for (p_k, a_k, r_k), (val, is_ocr) in self._store.items():
                    if p_k == page and a_k == acc_cand and len(r_k) == 1 and (not ocr_only or is_ocr):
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
        self._store[(page, accurate, key_rois)] = (list(boxes), bool(from_ocr))
        if from_ocr:
            self.ocr_page_ops += 1
            self.ocr_unique_pages.add(page)

    def seed_from_dict(
        self,
        boxes_by_page: dict[int, list[LineBox]],
        *,
        accurate: bool = False,
        from_ocr: bool = False,
    ) -> None:
        for p, boxes in boxes_by_page.items():
            self._store.setdefault((int(p), accurate, (FULL_PAGE_ROI,)), (list(boxes), bool(from_ocr)))


def extract_roman_anchors_from_boxes(toc_boxes: dict[int, list[LineBox]]) -> dict[int, int]:
    """Extract {pdf_page: roman_val} from full-width header/footer (top/bottom 18%) Roman numerals."""
    anchors: dict[int, int] = {}
    for p, boxes in toc_boxes.items():
        for b in boxes:
            if b.y < 0.18 or b.y_bottom > 0.82:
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
                span_items: list[tuple[dict[str, Any], pymupdf.Rect, bool]] = []
                had_ws_before = False
                for sp in line.get("spans", []):
                    raw_txt = str(sp.get("text", ""))
                    if not raw_txt.strip():
                        if raw_txt:
                            had_ws_before = True
                        continue
                    r = pymupdf.Rect(sp["bbox"])
                    if rot_mat is not None:
                        r = r * rot_mat
                    span_items.append((sp, r, had_ws_before))
                    had_ws_before = False
                if not span_items:
                    continue
                # Split spans into separate boxes when separated by a wide horizontal gap
                # (preserves detached right-aligned page numbers in digital PDFs).
                groups: list[list[tuple[dict[str, Any], pymupdf.Rect, bool]]] = [[span_items[0]]]
                for item in span_items[1:]:
                    prev_x1 = float(groups[-1][-1][1].x1)
                    cur_x0 = float(item[1].x0)
                    if (cur_x0 - prev_x1) / pw >= 0.035:
                        groups.append([item])
                    else:
                        groups[-1].append(item)

                for grp in groups:
                    parts: list[str] = []
                    prev_r: pymupdf.Rect | None = None
                    prev_size = 0.0
                    for sp, r, ws_before in grp:
                        s_txt = str(sp["text"])
                        cur_size = float(sp.get("size") or 0.0) or max(1.0, float(r.height))
                        if parts:
                            prev_txt = parts[-1]
                            if prev_txt and s_txt and not prev_txt[-1].isspace() and not s_txt[0].isspace():
                                gap = float(r.x0) - float(prev_r.x1) if prev_r is not None else 0.0
                                ref_size = min(prev_size, cur_size) if prev_size > 0 else cur_size
                                both_cjk = (
                                    "\u4e00" <= prev_txt[-1] <= "\u9fff"
                                    and "\u4e00" <= s_txt[0] <= "\u9fff"
                                )
                                need_space = ws_before or (
                                    gap >= max(1.2, ref_size * (0.45 if both_cjk else 0.18))
                                )
                                if need_space:
                                    parts.append(" ")
                        parts.append(s_txt)
                        prev_r = r
                        prev_size = cur_size
                    text = "".join(parts).strip()
                    if not text:
                        continue
                    x0 = min(float(r.x0) for _, r, _ in grp)
                    y0 = min(float(r.y0) for _, r, _ in grp)
                    x1 = max(float(r.x1) for _, r, _ in grp)
                    y1 = max(float(r.y1) for _, r, _ in grp)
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


def _count_illegal_control_chars(text: str) -> int:
    """Count illegal C0/C1 control characters (excluding normal whitespace \\t, \\n, \\r, \\f)."""
    return sum(
        1
        for ch in text
        if (ord(ch) < 0x20 and ch not in ("\t", "\n", "\r", "\x0c"))
        or (0x7F <= ord(ch) <= 0x9F)
    )


def _is_corrupted_text_layer(text: str) -> bool:
    """Detect broken, garbled, or font-encrypted hidden text layers that must fall back to OS OCR.

    Covers:
    1. Unicode Private Use Area (BMP \\ue000-\\uf8ff, Supplementary PUA) & replacement chars (\\ufffd)
       (e.g. CAJ/CNKI/Founder/Type3 PDFs lacking valid ToUnicode CMap).
    2. Illegal C0/C1 control characters (\\x00-\\x08, \\x0b, \\x0e-\\x1f, \\x7f-\\x9f)
       (e.g. obfuscated / broken CID font mappings).
    3. Excessive zero-width / invisible anti-copy watermark flooding.
    4. High density of garbled / mojibake / unassigned / ToUnicode-shifted symbol soup.
    5. Caesar/CID-shifted ASCII gibberish (dense punctuation soup with almost no real letters/CJK).
    """
    if not text:
        return False
    ctrl_cnt = _count_illegal_control_chars(text)
    compact = re.sub(r"\s+", "", text)
    n = len(compact)
    if n < 10:
        return ctrl_cnt >= 2

    if ctrl_cnt >= 4 and (ctrl_cnt / n) >= 0.012:
        return True

    pua_or_repl = 0
    invis_cnt = 0
    garble_cnt = 0
    for ch in compact:
        cp = ord(ch)
        if (0xE000 <= cp <= 0xF8FF) or (0xF0000 <= cp <= 0x10FFFF) or cp == 0xFFFD:
            pua_or_repl += 1
            garble_cnt += 1
            continue
        if (0x200B <= cp <= 0x200F) or (0x202A <= cp <= 0x202E) or (0x2060 <= cp <= 0x206F) or cp == 0xFEFF:
            invis_cnt += 1
            continue
        if 0x20 <= cp <= 0x7E:
            continue
        # Legitimate CJK, CJK punctuation, fullwidth forms
        if (
            (0x3000 <= cp <= 0x303F)
            or (0x3400 <= cp <= 0x4DBF)
            or (0x4E00 <= cp <= 0x9FFF)
            or (0xF900 <= cp <= 0xFAFF)
            or (0xFF00 <= cp <= 0xFFEF)
        ):
            continue
        # Legitimate European Latin-Extended, Greek, Cyrillic, typographic ligatures (ﬁ ﬂ)
        if (
            (0x00C0 <= cp <= 0x024F)
            or (0x0370 <= cp <= 0x04FF)
            or (0xFB00 <= cp <= 0xFB06)
        ):
            continue
        # Legitimate punctuation, superscripts/subscripts, arrows, math operators, geometric/math alphanumeric
        if (
            (0x2000 <= cp <= 0x23FF)
            or (0x25A0 <= cp <= 0x27BF)
            or (0x1D400 <= cp <= 0x1D7FF)
        ):
            continue
        cat = unicodedata.category(ch)
        if cat in ("Co", "Cn", "Cc", "Cs", "So", "Sk"):
            garble_cnt += 1

    if pua_or_repl >= 3 and (pua_or_repl / n) >= 0.03:
        return True
    if invis_cnt >= 10 and (invis_cnt / n) >= 0.05:
        return True
    if garble_cnt >= 10 and (garble_cnt / n) >= 0.18:
        return True
    if n >= 60:
        ascii_sym = sum(
            1
            for ch in compact
            if 0x21 <= ord(ch) <= 0x7E and not ch.isalnum() and ch not in ".,;:!?()-/'\"•·"
        )
        alnum_or_cjk = sum(1 for ch in compact if ch.isalnum() or (0x4E00 <= ord(ch) <= 0x9FFF))
        if ascii_sym >= 15 and (ascii_sym / n) >= 0.30 and (alnum_or_cjk / n) < 0.45:
            return True
    return False


def has_native_text_layer(doc: pymupdf.Document, sample_pages: Sequence[int] | None = None) -> bool:
    """Return True if the PDF has usable clean native text (rejecting scanned, broken, or font-encrypted layers)."""
    total = len(doc)
    if total == 0:
        return False
    if sample_pages is None:
        pages = list(range(1, min(25, total) + 1))
    else:
        pages = [p for p in sample_pages if 1 <= p <= total]
    if not pages:
        return False

    clean_non_empty = 0
    corrupted = 0
    total_chars = 0
    total_ascii_digits = 0
    for p in pages:
        txt = doc[p - 1].get_text("text").strip()
        compact = re.sub(r"\s+", "", txt)
        if len(compact) >= 20:
            total_chars += len(compact)
            total_ascii_digits += sum(1 for ch in compact if "0" <= ch <= "9")
            if _is_corrupted_text_layer(txt):
                corrupted += 1
            else:
                clean_non_empty += 1
    non_empty = clean_non_empty + corrupted
    if corrupted >= max(2, (non_empty + 1) // 2):
        return False
    # Document-wide missing numeric font subset (e.g. CNKI PDFs that drop all ASCII digits 0-9 from hidden OCR layer)
    if total >= 20 and len(pages) >= 10 and total_chars >= 1500 and total_ascii_digits < 5:
        return False
    return clean_non_empty >= max(1, min(3, len(pages) // 3))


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
        if page_cache is not None:
            cached = page_cache.get(p, accurate=accurate, rois=eff_rois, ocr_only=force_ocr)
            if cached is not None:
                result[p] = cached
                continue
        uncached.append(p)

    if not uncached:
        return result, (ocr_backend.name if ocr_backend is not None else "native")

    full_width_y_max = (
        eff_rois[0][3]
        if len(eff_rois) == 1 and eff_rois[0][0] <= 0.001 and eff_rois[0][1] <= 0.001 and eff_rois[0][2] >= 0.999
        else None
    )
    need_ocr: list[int] = []
    with pymupdf.open(str(pdf_path)) as doc:
        total = len(doc)
        uncached = [p for p in uncached if 1 <= p <= total]
        if not uncached:
            return result, "native"
        if force_ocr:
            need_ocr = list(uncached)
        else:
            native = extract_native_page_lines(doc, uncached, y_max=full_width_y_max)
            for p in uncached:
                raw_boxes = native.get(p, [])
                filtered = _filter_boxes_to_rois(raw_boxes, eff_rois)
                result[p] = filtered
                joined_raw = "".join(b.text.strip() for b in raw_boxes)
                char_count = len(joined_raw)
                if char_count < 15 or _is_corrupted_text_layer(joined_raw):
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
            ocr_res = ocr_backend.ocr_pages(
                pdf_path,
                need_ocr,
                fast=fast,
                languages=languages,
                y_max=full_width_y_max,
            )
            for p in need_ocr:
                raw_ocr = ocr_res.get(p, [])
                filtered_ocr = _filter_boxes_to_rois(raw_ocr, eff_rois)
                if filtered_ocr or not result.get(p):
                    result[p] = filtered_ocr
                if page_cache is not None:
                    full_roi = (0.0, 0.0, 1.0, full_width_y_max) if full_width_y_max is not None else FULL_PAGE_ROI
                    page_cache.put(p, raw_ocr, accurate=accurate, rois=(full_roi,), from_ocr=True)
        source = ocr_backend.name
    elif need_ocr:
        for p in need_ocr:
            result.setdefault(p, [])

    return result, source


def _has_toc_banner(boxes: Sequence[LineBox]) -> bool:
    """Detect a TOC heading ('Contents', 'Table of Contents', '目录', etc.) anywhere on the page (no y/x limit)."""
    if not boxes:
        return False
    for b in boxes:
        t = b.text.strip()
        if not t:
            continue
        if is_toc_header(t):
            return True
        # Handle running TOC header paired with a page number (e.g. "Table of Contents IV", "目录 2")
        cleaned = re.sub(r"\b(?:\d{1,4}|[ivxlcdm]{1,6})\b", "", t, flags=re.IGNORECASE).strip()
        if cleaned and is_toc_header(cleaned):
            return True
    # Also check horizontally merged visual lines across the whole page (handles wide-kerned "目   录" / "C O N T E N T S")
    for vl in _assemble_visual_lines(boxes, col_x_min=0.0, col_x_max=1.0, col_idx=0):
        vt = vl.text.strip()
        if is_toc_header(vt):
            return True
        cleaned = re.sub(r"\b(?:\d{1,4}|[ivxlcdm]{1,6})\b", "", vt, flags=re.IGNORECASE).strip()
        if cleaned and is_toc_header(cleaned):
            return True
    return False


def _has_non_toc_list_banner(boxes: Sequence[LineBox]) -> bool:
    """Detect non-TOC list headings (List of Figures / Tables / Symbols / 插图目录) anywhere on the page."""
    if not boxes:
        return False
    for b in boxes:
        if is_non_toc_list_header(b.text):
            return True
    for vl in _assemble_visual_lines(boxes, col_x_min=0.0, col_x_max=1.0, col_idx=0):
        if is_non_toc_list_header(vl.text):
            return True
    return False


def _score_toc_page(boxes: Sequence[LineBox], total_pages: int = 9999) -> dict[str, Any]:
    """Compute universal, template-agnostic macro TOC signals for a page (zero banner coordinate restriction)."""
    has_heading = _has_toc_banner(boxes)
    is_non_toc_list = _has_non_toc_list_banner(boxes) and not has_heading
    roman_footer_or_header: int | None = None

    for b in boxes:
        if b.y < 0.18 or b.y_bottom > 0.82:
            for tok in b.text.strip().split():
                rv = parse_roman(tok)
                if rv is not None:
                    roman_footer_or_header = rv

    filtered = _filter_page_noise(boxes)
    columns = _split_columns(filtered)
    total_vlines = 0
    num_tokens: list[tuple[int, bool]] = []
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
        col_width = max(0.15, col_x_max - col_x_min)
        for vl in vlines:
            has_leader = bool(_DOT_LEADER_RE.search(vl.text))
            if has_leader:
                dot_leader_lines += 1
            rel_right = (vl.x_right - col_x_min) / col_width
            is_right_or_sep = has_leader or vl.last_gap >= 0.03 * col_width or rel_right >= 0.65 or len(vl.text.strip()) <= 8
            tok = extract_loose_page_token(vl.text, total_pages=total_pages) if is_right_or_sep else None
            if tok is not None:
                num_tokens.append(tok)
            elif len(vl.text) >= 65 and not has_leader:
                long_prose_lines += 1

    num_count = len(num_tokens)
    mono_pairs = 0
    total_pairs = max(0, num_count - 1)
    for i in range(total_pairs):
        v1, r1 = num_tokens[i]
        v2, r2 = num_tokens[i + 1]
        if (r1 and not r2) or (r1 == r2 and v2 >= v1):
            mono_pairs += 1
    mono_ratio = (mono_pairs / total_pairs) if total_pairs > 0 else 0.0
    first_num = next((v for v, is_r in num_tokens if not is_r), None)
    arabic_nums = [v for v, is_r in num_tokens if not is_r]
    max_num = max(arabic_nums) if arabic_nums else None

    density = num_count / max(1, total_vlines)
    is_toc_start = (not is_non_toc_list) and (
        (has_heading and long_prose_lines <= 4)
        or (num_count >= 4 and mono_ratio >= 0.55 and density >= 0.20 and long_prose_lines <= 3)
        or (dot_leader_lines >= 4 and long_prose_lines <= 3)
    )
    is_toc_cont = (not is_non_toc_list) and (
        (has_heading and long_prose_lines <= 4)
        or (num_count >= 2 and mono_ratio >= 0.50 and density >= 0.20 and long_prose_lines <= 3)
        or (dot_leader_lines >= 3 and long_prose_lines <= 3)
    )
    return {
        "has_heading": has_heading,
        "is_non_toc_list": is_non_toc_list,
        "entry_lines": num_count,
        "count": num_count,
        "first_num": first_num,
        "max_num": max_num,
        "mono_ratio": round(mono_ratio, 3),
        "total_lines": total_vlines,
        "dot_leader_lines": dot_leader_lines,
        "long_prose_lines": long_prose_lines,
        "density": density,
        "roman_page": roman_footer_or_header,
        "is_toc": is_toc_start,
        "is_toc_cont": is_toc_cont,
    }


def _score_right_strip_probe(boxes: Sequence[LineBox], total_pages: int) -> dict[str, Any]:
    """Score a narrow strip probe using universal signals (no banner coordinate limit, no y_span cliff)."""
    has_heading = _has_toc_banner(boxes)
    is_non_toc_list = _has_non_toc_list_banner(boxes) and not has_heading
    roman_page: int | None = None
    tokens: list[tuple[float, int, bool]] = []  # (y_center, numeric_val, is_roman)
    dot_leader_lines = 0

    for b in boxes:
        t = b.text.strip()
        if not t:
            continue
        if b.y < 0.18 or b.y_bottom > 0.82:
            for tok in t.split():
                rv = parse_roman(tok)
                if rv is not None:
                    roman_page = rv
            # Skip isolated header/footer page numbers from body count, but keep lines with titles/leaders
            if len(t.split()) <= 1:
                continue

        if _DOT_LEADER_RE.search(t):
            dot_leader_lines += 1
        tok_res = extract_loose_page_token(t, total_pages=total_pages)
        if tok_res is not None:
            tokens.append((b.y_center, tok_res[0], tok_res[1]))

    tokens.sort(key=lambda item: item[0])
    dedup: list[tuple[float, int, bool]] = []
    for item in tokens:
        if not dedup or abs(item[0] - dedup[-1][0]) > 0.008:
            dedup.append(item)
        else:
            dedup[-1] = item

    count = len(dedup)
    mono_pairs = 0
    total_pairs = max(0, count - 1)
    for i in range(total_pairs):
        _, v1, r1 = dedup[i]
        _, v2, r2 = dedup[i + 1]
        if (r1 and not r2) or (r1 == r2 and v2 >= v1):
            mono_pairs += 1
    mono_ratio = (mono_pairs / total_pairs) if total_pairs > 0 else 0.0

    arabic_strip = [v for _, v, is_r in dedup if not is_r]
    first_num = arabic_strip[0] if arabic_strip else None
    max_num = max(arabic_strip) if arabic_strip else None
    is_toc = (not is_non_toc_list) and (
        has_heading
        or (count >= 4 and mono_ratio >= 0.55)
        or (dot_leader_lines >= 4)
    )
    return {
        "is_toc": is_toc,
        "has_heading": has_heading,
        "is_non_toc_list": is_non_toc_list,
        "count": count,
        "first_num": first_num,
        "max_num": max_num,
        "dot_leader_lines": dot_leader_lines,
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
    def _pick_toc_start(ordered_pages: Sequence[int], score_map: dict[int, dict[str, Any]]) -> int | None:
        for pg in ordered_pages:
            s = score_map[pg]
            if s["has_heading"] and s["long_prose_lines"] <= 4:
                return pg
        for pg in ordered_pages:
            if score_map[pg]["is_toc"]:
                return pg
        return None

    if not is_scanned:
        if page_cache is not None:
            for p, boxes in page_boxes.items():
                page_cache.put(p, boxes, accurate=True, rois=(FULL_PAGE_ROI,), from_ocr=False)
        initial_pages = list(range(1, len(page_boxes) + 1))
        scores: dict[int, dict[str, Any]] = {
            p: _score_toc_page(page_boxes.get(p, []), total_pages=total_pages) for p in initial_pages
        }
        start_page = _pick_toc_start(initial_pages, scores)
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
                    scores[ep] = _score_toc_page(page_boxes.get(ep, []), total_pages=total_pages)
            if scores[p]["is_toc_cont"]:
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

    # Scanned PDF path: streaming .fast full-page probe (p1..15, zero banner coordinate limits!) + early stop
    if ocr_backend is None:
        raise RuntimeError("Scanned PDF detected and no OCR backend available")

    supports_rois = _backend_supports_rois(ocr_backend)
    wide_right_roi: tuple[RoiTuple, ...] = ((0.65, 0.0, 1.0, 1.0),)
    # Windows/Linux RapidOCR CPU probe: non-overlapping top-banner + right-page-number strips
    # skip dense left/middle prose on front-matter pages while leaving macOS Apple Vision untouched.
    use_rapid_strip_probe = supports_rois and getattr(ocr_backend, "name", "") == "rapidocr"
    rapid_probe_rois: tuple[RoiTuple, ...] = ((0.0, 0.0, 1.0, 0.28), (0.68, 0.28, 1.0, 1.0))

    state = "SEARCHING"
    start_page = None
    end_page = None
    start_probe: dict[str, Any] = {}
    max_seen_toc_num = 0
    consecutive_misses = 0
    probed_pages = 0
    roman_anchors: dict[int, int] = {}
    hard_cap = min(total_pages, max(max_scan_pages, 35))
    search_cap = min(total_pages, 25)
    batch_size = max(1, int(getattr(ocr_backend, "probe_batch_size", 4) or 4)) if use_rapid_strip_probe else 4

    cur = 1
    while cur <= hard_cap and state != "DONE":
        if state == "SEARCHING" and cur > search_cap:
            break
        batch_end = min(hard_cap if state == "IN_TOC" else search_cap, cur + batch_size - 1)
        batch_pages = list(range(cur, batch_end + 1))

        # macOS Apple Vision (and other backends): keep full-page fast ANE probe on p1..15 & IN_TOC untouched.
        # RapidOCR (CPU): use lightweight top-banner + right-strip ROIs to avoid OCRing full prose pages.
        if use_rapid_strip_probe:
            use_full_fast = False
            use_rois = rapid_probe_rois
        else:
            use_full_fast = cur <= 15 or state == "IN_TOC"
            use_rois = (FULL_PAGE_ROI,) if use_full_fast else wide_right_roi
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
            if use_full_fast or not supports_rois:
                full_s = _score_toc_page(boxes, total_pages=total_pages)
                probe = {
                    "is_toc": full_s["is_toc_cont"] if state == "IN_TOC" else full_s["is_toc"],
                    "has_heading": full_s["has_heading"],
                    "count": full_s["count"],
                    "first_num": full_s["first_num"],
                    "max_num": full_s["max_num"],
                    "dot_leader_lines": full_s["dot_leader_lines"],
                    "roman_page": full_s["roman_page"],
                }
            else:
                probe = _score_right_strip_probe(boxes, total_pages)
                if state == "IN_TOC" and not probe["is_toc"] and not probe.get("is_non_toc_list") and probe["count"] >= 2 and probe["mono_ratio"] >= 0.50:
                    probe["is_toc"] = True

            # Universal cross-page monotonicity guard: once TOC pages have reached >= 20, a headless/leaderless
            # page whose max number drops below half of what was already seen is body text (e.g. Ch 0/1), not TOC.
            if (
                state == "IN_TOC"
                and probe["is_toc"]
                and max_seen_toc_num >= 20
                and not probe.get("has_heading")
                and (probe.get("dot_leader_lines") or 0) < 3
                and probe.get("max_num") is not None
                and int(probe["max_num"]) < max_seen_toc_num * 0.5
            ):
                probe["is_toc"] = False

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
                if probe.get("max_num") is not None:
                    max_seen_toc_num = max(max_seen_toc_num, int(probe["max_num"]))
                if probe.get("roman_page") is not None:
                    roman_anchors[p] = int(probe["roman_page"])
            elif state == "IN_TOC":
                consecutive_misses += 1
                if consecutive_misses >= 2:
                    state = "DONE"
                    break

        cur = batch_end + 1

    def _ocr_accurate_full(pages_to_scan: Sequence[int]) -> dict[int, list[LineBox]]:
        nonlocal probed_pages
        if supports_rois:
            res = ocr_backend.ocr_pages(
                pdf_path,
                pages_to_scan,
                fast=False,
                rois=(FULL_PAGE_ROI,),
            )  # type: ignore[call-arg]
        else:
            res = ocr_backend.ocr_pages(pdf_path, pages_to_scan, fast=False)
        probed_pages += len(pages_to_scan)
        return res

    # Wide-net fallback: if fast probe found nothing OR only a weak single-page fluke without a TOC banner
    # (e.g. Chinese "目录" invisible to en-US .fast, or blurry scans), scan pages 1..15 FULL PAGE in .accurate
    # (zero coordinate restriction!) and cache every full page so Step 2 reuses TOC pages with zero duplicate OCR.
    is_weak_single = (
        start_page is not None
        and start_page == end_page
        and not start_probe.get("has_heading")
    )
    if start_page is None or is_weak_single:
        fallback_limit = min(15, total_pages)
        fallback_pages = list(range(1, fallback_limit + 1))
        fb_boxes = _ocr_accurate_full(fallback_pages)
        if page_cache is not None:
            for bp_num in fallback_pages:
                page_cache.put(bp_num, fb_boxes.get(bp_num, []), accurate=True, rois=(FULL_PAGE_ROI,), from_ocr=True)

        fb_scores = {
            bp_num: _score_toc_page(fb_boxes.get(bp_num, []), total_pages=total_pages)
            for bp_num in fallback_pages
        }
        fb_start = _pick_toc_start(fallback_pages, fb_scores)

        if fb_start is not None:
            b_end = fb_start
            b_misses = 0
            walk_cap = min(hard_cap, fb_start + 15)
            walk_cur = fb_start + 1
            while walk_cur <= walk_cap:
                if walk_cur in fb_scores:
                    batch_scores = [(walk_cur, fb_scores[walk_cur])]
                    next_cur = walk_cur + 1
                else:
                    w_end = min(walk_cap, walk_cur + 2)
                    w_pages = list(range(walk_cur, w_end + 1))
                    w_boxes = _ocr_accurate_full(w_pages)
                    batch_scores = []
                    for wp in w_pages:
                        boxes_wp = w_boxes.get(wp, [])
                        if page_cache is not None:
                            page_cache.put(wp, boxes_wp, accurate=True, rois=(FULL_PAGE_ROI,), from_ocr=True)
                        batch_scores.append((wp, _score_toc_page(boxes_wp, total_pages=total_pages)))
                    next_cur = w_end + 1

                for wp, sc in batch_scores:
                    if sc["is_toc_cont"]:
                        b_end = wp
                        b_misses = 0
                        if sc.get("roman_page") is not None:
                            roman_anchors[wp] = int(sc["roman_page"])
                    else:
                        b_misses += 1
                        if b_misses >= 2:
                            break
                if b_misses >= 2:
                    break
                walk_cur = next_cur
            start_page = fb_start
            end_page = b_end
            start_probe = fb_scores[fb_start]

    # Backward 1-2 page guard: check start_page - 1 (FULL PAGE in .accurate, cached for zero duplicate OCR!)
    # whenever start_page lacks an explicit banner OR starts past page 3 (e.g. .fast missed an opening TOC page).
    if (
        start_page is not None
        and start_page > 1
        and (not start_probe.get("has_heading") or (start_probe.get("first_num") or 99) > 3)
    ):
        for back_p in (start_page - 1, start_page - 2):
            if back_p < 1:
                break
            cached_back = page_cache.get(back_p, accurate=True, rois=(FULL_PAGE_ROI,)) if page_cache is not None else None
            if cached_back is not None:
                b_boxes = cached_back
            else:
                b_boxes = _ocr_accurate_full([back_p]).get(back_p, [])
                if page_cache is not None:
                    page_cache.put(back_p, b_boxes, accurate=True, rois=(FULL_PAGE_ROI,), from_ocr=True)
            bp_probe = _score_toc_page(b_boxes, total_pages=total_pages)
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

    def _save_temp(active_doc: pymupdf.Document, target: Path) -> Path:
        fd, tmp_name = tempfile.mkstemp(
            prefix=f".{target.stem}_",
            suffix=".pdf.tmp",
            dir=str(target.parent),
        )
        os.close(fd)
        tp = Path(tmp_name)
        active_doc.save(str(tp), garbage=3, deflate=True, encryption=pymupdf.PDF_ENCRYPT_KEEP)
        return tp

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
                if bool(doc.can_save_incrementally()):
                    try:
                        doc.saveIncr()
                        save_mode = "incremental"
                    except (RuntimeError, OSError):
                        need_atomic_fallback = True
                else:
                    tmp_path = _save_temp(doc, src)
                    save_mode = "atomic_replace"
            else:
                dest.parent.mkdir(parents=True, exist_ok=True)
                tmp_path = _save_temp(doc, dest)
                save_mode = "explicit_output"

        if need_atomic_fallback:
            # Close handle first so truncation works on Windows too, restoring src to exact orig_size
            if orig_size is not None and src.exists() and src.stat().st_size > orig_size:
                os.truncate(src, orig_size)
            with pymupdf.open(str(src)) as doc2:
                doc2.set_toc(toc_rows, collapse=2)
                if labels_written:
                    doc2.set_page_labels(_build_page_labels(offset, total_pages, roman_start_page=roman_start_page))
                tmp_path = _save_temp(doc2, src)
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
