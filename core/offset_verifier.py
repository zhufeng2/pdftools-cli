"""Multi-anchor consensus offset voting and closed-loop TOC verification."""
from __future__ import annotations

import re
import time
import unicodedata
from collections import Counter
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.backends.base import OcrBackend
from core.models import LineBox, OffsetResult, TocNode, VerifyReport
from core.pdf_engine import PageOcrCache, get_pages_lines
from core.toc_parser import canonicalize_for_match, compute_page_spans, normalize_toc_levels, valid_monotonic_indices

_CN_NUM = r"[零一二三四五六七八九十百千\d]+"
_SINGLE_LETTER_PREFIX_RE = re.compile(r"^([A-Z])\s+(?=[A-Z\u4e00-\u9fff])")
_ROMAN_NUM_LONGEST_FIRST = r"(?:xiii|xii|viii|vii|iii|xi|ix|iv|vi|ii|x|v|i)"
_ROMAN_PREFIX_RE = re.compile(
    rf"^((?:Part|Chapter|Appendix)\s*{_ROMAN_NUM_LONGEST_FIRST})\b[\s.．:：—–\-]*(.+)$",
    re.IGNORECASE,
)
_CANON_PREFIX_RE = re.compile(
    rf"^(?:"
    rf"第{_CN_NUM}[篇卷部章节单元]"
    rf"|附录[a-z\d]?"
    rf"|(?:part|chapter|section|appendix|unit|lecture)\d+"
    rf"|[a-z]\d{{1,4}}(?=[a-z\u4e00-\u9fff])"
    rf"|\d{{1,6}}(?=[a-z\u4e00-\u9fff])"
    rf")"
)
_CJK_CHAR_RE = re.compile(r"[\u4e00-\u9fff]")


def _extract_core_and_prefix(title: str) -> tuple[str, str]:
    """Extract spacing-immune (core_canon, prefix_canon) by preserving numeral boundaries before canonicalizing."""
    t = unicodedata.normalize("NFKC", title).strip()
    m_rom = _ROMAN_PREFIX_RE.match(t)
    if m_rom:
        pref = canonicalize_for_match(m_rom.group(1))
        rest = canonicalize_for_match(m_rom.group(2))
        if rest:
            return rest, pref
    m_let = _SINGLE_LETTER_PREFIX_RE.match(t)
    if m_let:
        pref = m_let.group(1).lower()
        rest = canonicalize_for_match(t[m_let.end() :])
        return (rest or canonicalize_for_match(t)), pref

    canon = canonicalize_for_match(t)
    if not canon:
        return "", ""
    m = _CANON_PREFIX_RE.match(canon)
    if m:
        pref = m.group(0)
        core = canon[m.end() :]
        if core:
            return core, pref
    return canon, ""


def _group_heading_lines(boxes: Sequence[LineBox]) -> list[tuple[float, str]]:
    """Group LineBoxes on the same horizontal baseline into (y_top, text) tuples."""
    ordered = sorted((b for b in boxes if b.text.strip()), key=lambda b: (b.y_center, b.x))
    rows: list[list[LineBox]] = []
    for box in ordered:
        placed = False
        for row in reversed(rows[-4:]):
            row_yc = sum(r.y_center for r in row) / len(row)
            row_h = max(0.008, sum(r.h for r in row) / len(row))
            tol = max(0.007, 0.55 * min(max(box.h, 0.008), row_h))
            if abs(box.y_center - row_yc) <= tol:
                row.append(box)
                placed = True
                break
        if not placed:
            rows.append([box])
    out: list[tuple[float, str]] = []
    for row in rows:
        row.sort(key=lambda b: b.x)
        out.append((min(b.y for b in row), " ".join(b.text.strip() for b in row)))
    out.sort(key=lambda item: item[0])
    return out


def _score_text_window(
    core_canon: str,
    prefix_canon: str,
    win_canon: str,
    prev_line_canon: str = "",
) -> float:
    """Compute spacing- and typo-tolerant heading similarity on spaceless canonical 1-2 line windows."""
    if not win_canon or not core_canon:
        return 0.0

    is_cjk = bool(_CJK_CHAR_RE.search(core_canon))
    min_exact_len = 3 if is_cjk else 5
    score = 0.0

    if len(core_canon) >= min_exact_len and core_canon in win_canon:
        score = 0.92
    elif is_cjk:
        cjk_chars = _CJK_CHAR_RE.findall(core_canon)
        if cjk_chars:
            if len(cjk_chars) >= 2:
                bigrams = [cjk_chars[i] + cjk_chars[i + 1] for i in range(len(cjk_chars) - 1)]
                hits = sum(1 for bg in bigrams if bg in win_canon)
                bg_score = hits / len(bigrams)
            else:
                bg_score = 0.0
            score = bg_score * 0.90
            # Only allow single-char CJK matching on very short 1-2 char titles or short heading lines
            # that already share bigrams; never run bag-of-single-chars across full body prose.
            if len(cjk_chars) <= 2 and len(win_canon) <= 24:
                char_hits = sum(1 for ch in set(cjk_chars) if ch in win_canon)
                score = max(score, (char_hits / len(set(cjk_chars))) * 0.65)
            elif bg_score >= 0.35 and len(win_canon) <= max(24, len(core_canon) * 2 + 6):
                char_hits = sum(1 for ch in set(cjk_chars) if ch in win_canon)
                score = max(score, (char_hits / len(set(cjk_chars))) * 0.68)
    else:
        # Spaceless character trigram overlap:
        # immune to glued words ("TheWorkofthe..."), letter-spaced titles ("C H A P T E R"), and 1-2 OCR typos.
        n = 3
        if len(core_canon) >= n:
            grams = [core_canon[i : i + n] for i in range(len(core_canon) - n + 1)]
            hits = sum(1 for g in grams if g in win_canon)
            score = (hits / len(grams)) * 0.88
        elif core_canon in win_canon:
            score = 0.80

    if prefix_canon and score >= 0.40:
        if prefix_canon in win_canon or prefix_canon in prev_line_canon:
            score = min(1.0, score + 0.12)

    return score


def heading_match_score(
    anchor_title: str,
    page_boxes: Sequence[LineBox],
    *,
    expected_book_page: int | None = None,
    y_max_body: float = 0.60,
) -> float:
    """Compute [0, 1] similarity between a TOC heading and candidate heading lines of a PDF page."""
    if not page_boxes:
        return 0.0

    core_canon, prefix_canon = _extract_core_and_prefix(anchor_title)
    if not core_canon:
        return 0.0

    upper_boxes = [b for b in page_boxes if b.y <= y_max_body]
    if not upper_boxes:
        upper_boxes = list(page_boxes)

    grouped = _group_heading_lines(upper_boxes)
    if not grouped:
        return 0.0

    # Separate body heading zone (y >= 0.075) from running-header band (y < 0.075)
    body_lines = [(y, canonicalize_for_match(txt)) for y, txt in grouped if y >= 0.075]
    header_lines = [(y, canonicalize_for_match(txt)) for y, txt in grouped if y < 0.075]
    if not body_lines:
        body_lines = header_lines
        header_lines = []

    def _best_in_lines(lines: list[tuple[float, str]]) -> float:
        best = 0.0
        for i, (_, line_canon) in enumerate(lines):
            prev_canon = lines[i - 1][1] if i > 0 else ""
            s1 = _score_text_window(core_canon, prefix_canon, line_canon, prev_canon)
            if s1 > best:
                best = s1
            if i + 1 < len(lines):
                two_canon = line_canon + lines[i + 1][1]
                s2 = _score_text_window(core_canon, prefix_canon, two_canon, prev_canon)
                if s2 > best:
                    best = s2
        return best

    body_score = _best_in_lines(body_lines)
    # Running headers repeat on every page of a chapter; cap them below the 0.55 vote threshold
    # unless corroborated by the exact expected printed page number on this page.
    header_score = min(0.46, _best_in_lines(header_lines)) if header_lines else 0.0

    has_expected_page_num = False
    if expected_book_page is not None:
        bp_str = str(expected_book_page)
        for b in page_boxes:
            if (b.y < 0.18 or b.y_bottom > 0.82) and re.search(rf"\b{re.escape(bp_str)}\b", b.text):
                has_expected_page_num = True
                break

    score = body_score
    if body_score >= 0.35 and has_expected_page_num:
        score = min(1.0, body_score + 0.08)

    if header_score >= 0.40:
        hdr_total = header_score + (0.14 if has_expected_page_num else 0.0)
        score = max(score, hdr_total)

    return round(score, 4)


_HEADER_FOOTER_ROIS = ((0.0, 0.0, 1.0, 0.18), (0.0, 0.82, 1.0, 1.0))
_VERIFY_TOP_ROI = ((0.0, 0.0, 1.0, 0.40),)
_SKIP_CHAPTER_NUM_RE = re.compile(
    r"(?:第\s*\d+\s*[篇卷部章节单元]|(?:Part|Chapter|Section|Appendix|Unit)\s+\d+|\d+(?:\.\d+)+|\d+-\d+)",
    re.IGNORECASE,
)
_STANDALONE_INT_RE = re.compile(r"(?<![.\d\-])\b(\d{1,4})\b(?![.\d\-])")


def _extract_header_footer_integers(boxes: Sequence[LineBox], total_pages: int) -> set[int]:
    """Extract standalone printed page integers from full-width top 18% header & bottom 18% footer strips."""
    nums: set[int] = set()
    for b in boxes:
        if not (b.y < 0.18 or b.y_bottom > 0.82):
            continue
        cleaned = _SKIP_CHAPTER_NUM_RE.sub(" ", b.text)
        for m in _STANDALONE_INT_RE.finditer(cleaned):
            val = int(m.group(1))
            if 1 <= val <= total_pages:
                nums.add(val)
    return nums


def _sample_header_footer_offsets(
    pdf_path: str | Path,
    *,
    toc_end: int,
    total_pages: int,
    first_toc_page: int,
    ocr_backend: OcrBackend | None = None,
    page_cache: PageOcrCache | None = None,
    sample_count: int = 7,
    force_ocr: bool = False,
) -> tuple[list[tuple[int, int]], float]:
    """Sample 6-8 evenly spaced body pages, OCR header+footer 12% strips (.fast), and vote pdf_page - num."""
    t0 = time.perf_counter()
    start = min(total_pages, max(1, toc_end + 5))
    end = max(start, min(total_pages, int(total_pages * 0.85)))
    span = end - start + 1
    if span <= sample_count:
        sample_pages = list(range(start, end + 1))
    else:
        step = (end - start) / max(1, sample_count - 1)
        sample_pages = sorted({min(end, max(start, int(round(start + i * step)))) for i in range(sample_count)})

    delta_votes: Counter[int] = Counter()
    max_delta = min(140, max(65, total_pages // 2))
    # Physical post-TOC invariant: for front-matter TOCs, body page `first_toc_page` must appear after `toc_end`.
    min_phys_delta = (
        (toc_end + 1 - max(1, first_toc_page))
        if toc_end <= int(total_pages * 0.5)
        else -10
    )
    if sample_pages:
        hf_boxes, _ = get_pages_lines(
            pdf_path,
            sample_pages,
            ocr_backend=ocr_backend,
            fast=True,
            languages=["en-US"],
            rois=_HEADER_FOOTER_ROIS,
            force_ocr=force_ocr,
            page_cache=page_cache,
        )
        for p in sample_pages:
            page_deltas: set[int] = set()
            for num in _extract_header_footer_integers(hf_boxes.get(p, []), total_pages):
                delta = p - num
                if min_phys_delta <= delta <= max_delta:
                    page_deltas.add(delta)
            for d in page_deltas:
                delta_votes[d] += 1

    ranked: list[tuple[int, int]] = sorted(
        delta_votes.items(),
        key=lambda kv: (-kv[1], abs(kv[0] - toc_end)),
    )[:5]

    seen = {d for d, _ in ranked}
    fallback_delta = max(0, toc_end + 1 - max(1, first_toc_page))
    for fb in (fallback_delta, toc_end, 0):
        if fb >= max(0, min_phys_delta) and fb not in seen:
            ranked.append((fb, 0))
            seen.add(fb)

    return ranked, round((time.perf_counter() - t0) * 1000.0, 2)


_CHAPTER_TAIL_NOISE_RE = re.compile(
    r"^(?:参考文献|参考资料|习题|思考题|练习|小结|本章小结|软件与进一步阅读|进一步阅读|"
    r"references|bibliography|problems|exercises|summary|further\s+reading|notes)\b",
    re.IGNORECASE,
)


def _select_verify_anchors(
    nodes: Sequence[TocNode],
    max_anchors: int = 4,
    *,
    total_pages: int | None = None,
) -> list[TocNode]:
    """Select 3-4 well-spread level-1 (or level-2 fallback) monotonic chapter anchors for short-circuit verify."""
    valid_idx = valid_monotonic_indices(nodes, total_pages) if total_pages and total_pages > 0 else set()
    use_valid_filter = len(valid_idx) >= 2

    eligible = [
        n
        for idx, n in enumerate(nodes)
        if not n.is_roman
        and not n.is_absolute
        and n.book_page is not None
        and n.book_page >= 1
        and (not use_valid_filter or idx in valid_idx)
        and len(_extract_core_and_prefix(n.title)[0]) >= 3
    ]
    if not eligible:
        return []

    # Exclude mid-page chapter-end items (References/Exercises/Summary) which rarely sit in top 40%
    non_tail = [n for n in eligible if not _CHAPTER_TAIL_NOISE_RE.match(n.title.strip())]
    if len(non_tail) >= 3:
        eligible = non_tail

    clean_len = [n for n in eligible if len(n.title) <= 85]
    if len(clean_len) >= 3:
        eligible = clean_len

    # Prefer level 1 chapter titles first (clean top-of-page openings), falling back to level 1-2
    l1 = [n for n in eligible if n.level == 1]
    l12 = [n for n in eligible if n.level <= 2]
    pool = l1 if len(l1) >= 3 else (l12 if len(l12) >= 3 else eligible)

    by_bp: dict[int, TocNode] = {}
    for n in pool:
        assert n.book_page is not None
        prev = by_bp.get(n.book_page)
        if prev is None or n.level < prev.level:
            by_bp[n.book_page] = n
    deduped = [by_bp[bp] for bp in sorted(by_bp.keys())]
    if len(deduped) <= max_anchors:
        return deduped

    # Spread evenly from early to late book (skip extreme end like Index/References if possible)
    usable = deduped[:-1] if len(deduped) > max_anchors + 1 else deduped
    step = (len(usable) - 1) / max(1, max_anchors - 1)
    picks: list[TocNode] = []
    used_idx: set[int] = set()
    for i in range(max_anchors):
        idx = min(len(usable) - 1, int(round(i * step)))
        if idx not in used_idx:
            used_idx.add(idx)
            picks.append(usable[idx])
    return picks


def auto_detect_offset(
    pdf_path: str | Path,
    nodes: Sequence[TocNode],
    *,
    toc_end: int,
    total_pages: int,
    ocr_backend: OcrBackend | None = None,
    cached_boxes: dict[int, list[LineBox]] | None = None,
    update_cache: bool = False,
    page_cache: PageOcrCache | None = None,
    timings_out: dict[str, float] | None = None,
    force_ocr: bool = False,
) -> OffsetResult:
    """Detect body page offset via header+footer integer-diff voting + short-circuit top-40% verification."""
    anchors = _select_verify_anchors(nodes, max_anchors=4, total_pages=total_pages)
    if not anchors:
        return OffsetResult(offset=0, total_anchors=0, confidence="low", method="none")

    cache = page_cache if page_cache is not None else PageOcrCache()
    if cached_boxes:
        cache.seed_from_dict(cached_boxes, accurate=False)

    valid_idx = valid_monotonic_indices(nodes, total_pages)
    first_toc_page = min(
        (
            nodes[i].book_page
            for i in valid_idx
            if nodes[i].book_page is not None and nodes[i].book_page >= 1
        ),
        default=min(
            (n.book_page for n in nodes if not n.is_roman and not n.is_absolute and n.book_page and n.book_page >= 1),
            default=1,
        ),
    )

    # Stage 2: Sample 6-8 body pages' header+footer (12%+12%) to rank offset candidates
    candidates, sample_ms = _sample_header_footer_offsets(
        pdf_path,
        toc_end=toc_end,
        total_pages=total_pages,
        first_toc_page=first_toc_page,
        ocr_backend=ocr_backend,
        page_cache=cache,
        force_ocr=force_ocr,
    )
    if timings_out is not None:
        timings_out["offset_sample_ms"] = round(timings_out.get("offset_sample_ms", 0.0) + sample_ms, 2)

    # Stage 3: Short-circuit serial candidate verification using top-40% ROI (.accurate)
    t_ver = time.perf_counter()

    votes: dict[int, int] = {}
    score_sums: dict[int, float] = {}
    matches_by_delta: dict[int, list[dict[str, Any]]] = {}
    tested_by_delta: dict[int, int] = {}
    hf_votes_map: dict[int, int] = {d: v for d, v in candidates}

    def _verify_candidate(
        delta: int,
        hf_votes: int,
        *,
        rois: Sequence[tuple[float, float, float, float]] = _VERIFY_TOP_ROI,
        y_max_body: float = 0.40,
        anchor_subset: Sequence[TocNode] | None = None,
        wide_pass: bool = False,
    ) -> bool:
        """Verify one candidate serially with short-circuit confirm and 2-miss pruning."""
        delta_matches: list[dict[str, Any]] = []
        total_s = 0.0
        tested = 0
        consecutive_misses = 0
        target_anchors = anchors if anchor_subset is None else anchor_subset

        for anchor in target_anchors:
            assert anchor.book_page is not None
            p = anchor.book_page + delta
            if not (toc_end < p <= total_pages):
                continue
            tested += 1
            fetched, _ = get_pages_lines(
                pdf_path,
                [p],
                ocr_backend=ocr_backend,
                fast=False,
                rois=rois,
                force_ocr=force_ocr,
                page_cache=cache,
            )
            boxes = fetched.get(p, [])
            if not wide_pass and update_cache and cached_boxes is not None:
                cached_boxes.setdefault(p, boxes)
            s = heading_match_score(anchor.title, boxes, expected_book_page=anchor.book_page, y_max_body=y_max_body)
            if s >= 0.55:
                consecutive_misses = 0
                delta_matches.append(
                    {
                        "title": anchor.title,
                        "book_page": anchor.book_page,
                        "pdf_page": p,
                        "delta": delta,
                        "score": s,
                    }
                )
                total_s += s
                if hf_votes >= 4:
                    if (hf_votes >= 5 and s >= 0.85) or len(delta_matches) >= 2:
                        break
                elif not wide_pass and len(delta_matches) >= min(3, len(target_anchors)):
                    break
            elif not wide_pass:
                consecutive_misses += 1
                if consecutive_misses >= 2:
                    break

        if not wide_pass or delta_matches:
            tested_by_delta[delta] = max(1, tested)
        if delta_matches:
            votes[delta] = len(delta_matches)
            score_sums[delta] = total_s
            matches_by_delta[delta] = delta_matches

        high_hf_ok = hf_votes >= 4 and (
            (hf_votes >= 5 and any(m["score"] >= 0.85 for m in delta_matches)) or len(delta_matches) >= 2
        )
        return high_hf_ok or (not wide_pass and len(delta_matches) >= min(3, len(target_anchors)) and tested > 0)

    confirmed_delta: int | None = None
    for delta, hf_v in candidates:
        if _verify_candidate(delta, hf_v):
            confirmed_delta = delta
            break

    # Wide-body fallback for high-vote HF candidates (>=4): if top-40% ROI missed because chapter titles
    # sit lower on artwork/epigraph opening pages (y in 0.40..0.85), re-check up to 2 anchors on y<=0.85.
    if confirmed_delta is None:
        high_hf = [(d, v) for d, v in candidates if v >= 4 and d not in votes]
        if high_hf:
            top_d, top_v = high_hf[0]
            if _verify_candidate(
                top_d,
                top_v,
                rois=((0.0, 0.0, 1.0, 0.85),),
                y_max_body=0.85,
                anchor_subset=anchors[:2],
                wide_pass=True,
            ):
                confirmed_delta = top_d

    # Safety net: if book has no printed page numbers AND unusual post-TOC blank gap missed fallbacks,
    # scan a bounded window [toc_end+1 .. toc_end+16] with the first anchor to discover delta.
    if confirmed_delta is None and not votes:
        first_anchor = anchors[0]
        assert first_anchor.book_page is not None
        win_pages = list(range(max(1, toc_end + 1), min(total_pages, toc_end + 16) + 1))
        if win_pages:
            win_boxes, _ = get_pages_lines(
                pdf_path,
                win_pages,
                ocr_backend=ocr_backend,
                fast=False,
                rois=_VERIFY_TOP_ROI,
                force_ocr=force_ocr,
                page_cache=cache,
            )
            discovered: list[tuple[float, int]] = []
            for p in win_pages:
                s = heading_match_score(first_anchor.title, win_boxes.get(p, []), expected_book_page=first_anchor.book_page)
                if s >= 0.55:
                    d = p - first_anchor.book_page
                    if -5 <= d <= 65 and d not in hf_votes_map:
                        discovered.append((s, d))
            for _, d in sorted(discovered, reverse=True)[:2]:
                hf_votes_map[d] = 0
                if _verify_candidate(d, 0):
                    confirmed_delta = d
                    break

    verify_ms = round((time.perf_counter() - t_ver) * 1000.0, 2)
    if timings_out is not None:
        timings_out["offset_verify_ms"] = round(timings_out.get("offset_verify_ms", 0.0) + verify_ms, 2)

    if not votes:
        return OffsetResult(
            offset=max(0, toc_end),
            votes={d: v for d, v in candidates if v > 0},
            matched_anchors=[],
            total_anchors=len(anchors),
            confidence="low",
            method="header_footer_short_circuit",
        )

    best_delta = (
        confirmed_delta
        if confirmed_delta is not None
        else max(
            votes.keys(),
            key=lambda d: (votes[d], hf_votes_map.get(d, 0), round(score_sums[d], 3), -abs(d - toc_end)),
        )
    )
    best_votes = votes[best_delta]
    best_tested = tested_by_delta.get(best_delta, len(anchors))
    best_hf = hf_votes_map.get(best_delta, 0)
    hit_ratio = best_votes / max(1, best_tested)

    conf = (
        "high"
        if (confirmed_delta is not None or (best_votes >= 2 and hit_ratio >= 0.60) or best_hf >= 4)
        else "medium"
    )

    return OffsetResult(
        offset=best_delta,
        votes=votes,
        matched_anchors=matches_by_delta[best_delta],
        total_anchors=best_tested,
        confidence=conf,
        method="header_footer_short_circuit",
    )


def resolve_roman_pages(
    pdf_path: str | Path,
    nodes: Sequence[TocNode],
    *,
    toc_start: int,
    toc_end: int | None = None,
    body_offset: int,
    total_pages: int | None = None,
    roman_anchors: dict[int, int] | None = None,
    ocr_backend: OcrBackend | None = None,
    cached_boxes: dict[int, list[LineBox]] | None = None,
    page_cache: PageOcrCache | None = None,
    force_ocr: bool = False,
) -> int | None:
    """Resolve physical PDF pages for Roman front-matter nodes and return inferred Roman page 'i' start (1-based)."""
    roman_nodes = [n for n in nodes if n.is_roman and not n.is_absolute]

    if total_pages is None:
        with pymupdf.open(str(pdf_path)) as doc:
            doc_total = max(1, len(doc))
    else:
        doc_total = max(1, int(total_pages))

    front_limit = max(1, min(doc_total, body_offset if body_offset > 0 else doc_total))

    # Infer Roman offset from TOC pages' own valid front-matter Roman page numbers (e.g. Goodman p7 = 'vi'(6) -> offset = 1)
    roman_deltas: Counter[int] = Counter()
    for pdf_p, rom_val in (roman_anchors or {}).items():
        if not (1 <= pdf_p <= front_limit and 1 <= rom_val <= min(80, front_limit)):
            continue
        delta = pdf_p - rom_val
        if 0 <= delta < front_limit:
            roman_deltas[delta] += 1

    inferred_roman_offset: int | None = roman_deltas.most_common(1)[0][0] if roman_deltas else None

    if not roman_nodes:
        return (inferred_roman_offset + 1) if inferred_roman_offset is not None else None

    eff_toc_end = toc_end if toc_end is not None else toc_start
    # Search all non-TOC front-matter pages (both before TOC like Preface and after TOC like Glossary)
    front_pages = [p for p in range(1, front_limit + 1) if not (toc_start <= p <= eff_toc_end)]
    page_cache_map: dict[int, list[LineBox]] = dict(cached_boxes or {})
    full_front_loaded = False

    def _ensure_pages(target_pages: Sequence[int]) -> None:
        missing_p = [p for p in target_pages if p not in page_cache_map]
        if not missing_p:
            return
        fetched, _ = get_pages_lines(
            pdf_path,
            missing_p,
            ocr_backend=ocr_backend,
            fast=True,
            y_max=0.45,
            force_ocr=force_ocr,
            page_cache=page_cache,
        )
        page_cache_map.update(fetched)

    # Fast targeted pass: if TOC Roman page numbers already inferred roman_offset (e.g. p24=xxiii -> offset=1),
    # fetch ONLY the exact candidate pages for roman_nodes instead of blind-OCR'ing 30-40 front-matter pages!
    if inferred_roman_offset is not None:
        targeted_pages = sorted(
            {
                n.book_page + inferred_roman_offset
                for n in roman_nodes
                if n.book_page is not None and (n.book_page + inferred_roman_offset) in front_pages
            }
        )
        if targeted_pages:
            _ensure_pages(targeted_pages)
    else:
        _ensure_pages(front_pages)
        full_front_loaded = True

    last_assigned_p = 0
    last_roman_val = 0

    for node in roman_nodes:
        if node.book_page is not None and last_assigned_p > 0 and last_roman_val > 0:
            if node.book_page > last_roman_val:
                min_allowed_p = min(front_limit, last_assigned_p + 1)
                max_allowed_p = front_limit
            elif node.book_page == last_roman_val:
                min_allowed_p = last_assigned_p
                max_allowed_p = front_limit
            else:
                min_allowed_p = 1
                max_allowed_p = last_assigned_p
        else:
            min_allowed_p = 1
            max_allowed_p = front_limit
        eligible_pages = [p for p in front_pages if min_allowed_p <= p <= max_allowed_p]

        # First verify exact inferred Roman offset candidate if available and monotonic
        if inferred_roman_offset is not None and node.book_page is not None:
            cand_p = node.book_page + inferred_roman_offset
            if cand_p in eligible_pages:
                _ensure_pages([cand_p])
                if (
                    heading_match_score(node.title, page_cache_map.get(cand_p, [])) >= 0.55
                    or roman_deltas.get(inferred_roman_offset, 0) >= 2
                ):
                    node.pdf_page = cand_p
                    node.is_absolute = True
                    last_assigned_p = cand_p
                    last_roman_val = node.book_page
                    continue

        if not full_front_loaded:
            _ensure_pages(front_pages)
            full_front_loaded = True

        best_p = None
        best_s = 0.0
        for p in eligible_pages:
            s = heading_match_score(node.title, page_cache_map.get(p, []))
            if s > best_s:
                best_s = s
                best_p = p

        if best_p is not None and best_s >= 0.55:
            node.pdf_page = best_p
            node.is_absolute = True
            last_assigned_p = best_p
            if node.book_page is not None:
                last_roman_val = node.book_page
                if inferred_roman_offset is None:
                    delta = best_p - node.book_page
                    if 0 <= delta < front_limit:
                        inferred_roman_offset = delta
        elif node.book_page is not None:
            assigned_p = max(min_allowed_p, min(max_allowed_p, node.book_page))
            if inferred_roman_offset is not None:
                cand_p = node.book_page + inferred_roman_offset
                if min_allowed_p <= cand_p <= max_allowed_p:
                    assigned_p = cand_p
            node.pdf_page = max(1, min(doc_total, assigned_p))
            node.is_absolute = True
            last_assigned_p = node.pdf_page
            last_roman_val = node.book_page

    return (inferred_roman_offset + 1) if inferred_roman_offset is not None else None


def apply_offset_to_nodes(nodes: Sequence[TocNode], offset: int, total_pages: int) -> None:
    """Resolve pdf_page and [pdf_page, pdf_end] spans for all nodes in-place."""
    for node in nodes:
        if node.is_absolute:
            if node.pdf_page <= 0 and node.book_page is not None:
                node.pdf_page = node.book_page
        elif node.book_page is not None:
            node.pdf_page = node.book_page + offset
    compute_page_spans(nodes, total_pages)


def verify_toc(
    nodes: Sequence[TocNode],
    *,
    offset_result: OffsetResult,
    total_pages: int,
) -> VerifyReport:
    """Closed-loop self-check: level continuity, out-of-range pages, monotonicity, and anchor hit rate."""
    level_jumps_fixed = normalize_toc_levels(nodes)
    compute_page_spans(nodes, total_pages)

    out_of_range: list[dict[str, Any]] = []
    monotonicity: list[dict[str, Any]] = []
    warnings: list[str] = []

    arabic_body = [
        (i, n)
        for i, n in enumerate(nodes)
        if not n.is_roman and not n.is_absolute and n.book_page is not None
    ]

    for i, node in enumerate(nodes):
        if not (1 <= node.pdf_page <= total_pages):
            out_of_range.append(
                {
                    "index": i,
                    "title": node.title,
                    "book_page": node.book_page,
                    "pdf_page": node.pdf_page,
                }
            )

    # Check monotonicity among Arabic body entries (detects single-point OCR digit spikes)
    for pos in range(1, len(arabic_body)):
        prev_idx, prev_n = arabic_body[pos - 1]
        cur_idx, cur_n = arabic_body[pos]
        assert prev_n.book_page is not None and cur_n.book_page is not None
        if cur_n.book_page < prev_n.book_page:
            # Determine if prev_n was an upward spike vs cur_n being a downward drop
            nxt_bp = arabic_body[pos + 1][1].book_page if pos + 1 < len(arabic_body) else None
            is_spike = nxt_bp is not None and prev_n.book_page > nxt_bp and cur_n.book_page <= nxt_bp
            off_idx, off_node = (prev_idx, prev_n) if is_spike else (cur_idx, cur_n)
            nb_key, nb_val, kind = (
                ("neighbor_next", cur_n.book_page, "ocr_spike_high")
                if is_spike
                else ("neighbor_prev", prev_n.book_page, "non_monotonic_drop")
            )
            monotonicity.append(
                {
                    "index": off_idx,
                    "title": off_node.title,
                    "book_page": off_node.book_page,
                    nb_key: nb_val,
                    "kind": kind,
                }
            )

    sampled = offset_result.total_anchors
    matched = len(offset_result.matched_anchors)
    hit_rate = (matched / sampled) if sampled > 0 else (1.0 if offset_result.method == "manual" else 0.0)

    if out_of_range:
        warnings.append(f"{len(out_of_range)} entries point outside PDF page range 1..{total_pages}")
    if monotonicity:
        warnings.append(f"{len(monotonicity)} non-monotonic body page numbers detected")
    if level_jumps_fixed:
        warnings.append(f"Normalized {level_jumps_fixed} hierarchy level jump(s)")

    n_total = len(nodes)
    mono_ratio = len(monotonicity) / max(1, len(arabic_body))

    if n_total == 0 or out_of_range:
        confidence = "low"
    elif offset_result.method == "manual":
        confidence = "high" if mono_ratio <= 0.03 else ("medium" if mono_ratio <= 0.08 else "low")
    else:
        if mono_ratio <= 0.03 and (hit_rate >= 0.60 or (matched >= 4 and hit_rate >= 0.50)):
            confidence = "high"
        elif mono_ratio <= 0.08 and (hit_rate >= 0.35 or matched >= 1):
            confidence = "medium"
        else:
            confidence = "low"

    return VerifyReport(
        confidence=confidence,
        total_nodes=n_total,
        monotonicity_issues=monotonicity,
        out_of_range_issues=out_of_range,
        level_jumps_fixed=level_jumps_fixed,
        sampled_anchors=sampled,
        matched_anchors=matched,
        hit_rate=hit_rate,
        warnings=warnings,
        ok=(confidence != "low"),
    )
