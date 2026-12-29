"""PyMuPDF-powered PDF engine: native text boxes, TOC page detection, atomic/incr write, split, read, audit."""
from __future__ import annotations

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
    force_ocr: bool = False,
) -> tuple[dict[int, list[LineBox]], str]:
    """Fetch LineBoxes for 1-based pages from native text layer, falling back to OCR for empty pages."""
    unique_pages = sorted({int(p) for p in pages if int(p) >= 1})
    if not unique_pages:
        return {}, "native"

    result: dict[int, list[LineBox]] = {}
    need_ocr: list[int] = []

    with pymupdf.open(str(pdf_path)) as doc:
        total = len(doc)
        unique_pages = [p for p in unique_pages if 1 <= p <= total]
        if not unique_pages:
            return {}, "native"
        if force_ocr:
            need_ocr = list(unique_pages)
        else:
            native = extract_native_page_lines(doc, unique_pages, y_max=y_max)
            for p in unique_pages:
                boxes = native.get(p, [])
                result[p] = boxes
                char_count = sum(len(b.text.strip()) for b in boxes)
                if char_count < 15:
                    need_ocr.append(p)

    source = "native"
    if need_ocr and ocr_backend is not None:
        ocr_res = ocr_backend.ocr_pages(pdf_path, need_ocr, fast=fast, y_max=y_max)
        for p in need_ocr:
            ocr_boxes = ocr_res.get(p, [])
            if ocr_boxes or not result.get(p):
                result[p] = ocr_boxes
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


def detect_toc_pages(
    pdf_path: str | Path,
    *,
    ocr_backend: OcrBackend | None = None,
    max_scan_pages: int = 35,
) -> dict[str, Any]:
    """Automatically detect the contiguous 1-based TOC page range (start_page..end_page).

    Checks native text on the first 35 pages; if scanned, runs fast local OCR on pages 1..25
    and dynamically extends past page 25 if the TOC continues beyond the initial window.
    """
    with pymupdf.open(str(pdf_path)) as doc:
        total_pages = len(doc)
        if total_pages == 0:
            raise ValueError("PDF has 0 pages")
        native_ok = has_native_text_layer(doc, list(range(1, min(25, total_pages) + 1)))
        scan_limit = min(max_scan_pages if native_ok else 25, total_pages)
        page_boxes: dict[int, list[LineBox]] = (
            extract_native_page_lines(doc, list(range(1, scan_limit + 1)))
            if native_ok
            else {}
        )

    is_scanned = not native_ok
    if is_scanned:
        if ocr_backend is None:
            raise RuntimeError("Scanned PDF detected and no OCR backend available")
        page_boxes = ocr_backend.ocr_pages(
            pdf_path,
            list(range(1, scan_limit + 1)),
            fast=True,
        )

    scores: dict[int, dict[str, Any]] = {
        p: _score_toc_page(page_boxes.get(p, [])) for p in range(1, scan_limit + 1)
    }

    # Find start page: prefer first page with explicit Contents/目录 heading + entries
    start_page: int | None = None
    for p in range(1, scan_limit + 1):
        s = scores[p]
        nxt_entries = scores.get(p + 1, {}).get("entry_lines", 0)
        if s["has_heading"] and (s["entry_lines"] >= 3 or (s["entry_lines"] >= 1 and nxt_entries >= 4)):
            start_page = p
            break

    if start_page is None:
        # Fallback: first dense TOC-like page without an explicit heading
        for p in range(1, scan_limit + 1):
            s = scores[p]
            if s["entry_lines"] >= 6 and s["density"] >= 0.40 and s["long_prose_lines"] <= 2:
                start_page = p
                break

    if start_page is None:
        return {
            "found": False,
            "start_page": None,
            "end_page": None,
            "is_scanned": is_scanned,
            "total_pages": total_pages,
            "roman_anchors": {},
            "cached_fast_boxes": page_boxes,
        }

    # Extend forward across all contiguous TOC pages (continuation pages often lack "Contents" title)
    end_page = start_page
    p = start_page + 1
    hard_cap = min(total_pages, max(max_scan_pages, start_page + 25))

    while p <= hard_cap:
        if p not in scores:
            # Dynamically extend scan window if TOC reaches edge of initial 25-page window
            ext_end = min(hard_cap, p + 9)
            ext_pages = list(range(p, ext_end + 1))
            if is_scanned:
                assert ocr_backend is not None
                ext_boxes = ocr_backend.ocr_pages(pdf_path, ext_pages, fast=True)
            else:
                with pymupdf.open(str(pdf_path)) as doc:
                    ext_boxes = extract_native_page_lines(doc, ext_pages)
            page_boxes.update(ext_boxes)
            for ep in ext_pages:
                scores[ep] = _score_toc_page(page_boxes.get(ep, []))

        s = scores[p]
        is_continuation_toc = (
            (s["entry_lines"] >= 4 and s["density"] >= 0.30 and s["long_prose_lines"] <= 3)
            or (s["entry_lines"] >= 6 and s["density"] >= 0.20 and s["long_prose_lines"] <= 2)
            or (s["entry_lines"] >= 2 and s["density"] >= 0.35 and s["long_prose_lines"] == 0)
            or (s["has_heading"] and s["entry_lines"] >= 2)
        )
        if is_continuation_toc:
            end_page = p
            p += 1
        else:
            break

    roman_anchors: dict[int, int] = {}
    for tp in range(start_page, end_page + 1):
        rp = scores[tp].get("roman_page")
        if rp is not None:
            roman_anchors[tp] = rp

    return {
        "found": True,
        "start_page": start_page,
        "end_page": end_page,
        "is_scanned": is_scanned,
        "total_pages": total_pages,
        "roman_anchors": roman_anchors,
        "cached_fast_boxes": page_boxes,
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
