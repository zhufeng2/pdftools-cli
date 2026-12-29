"""Multi-anchor consensus offset voting and closed-loop TOC verification."""
from __future__ import annotations

import re
import unicodedata
from collections import Counter
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.backends.base import OcrBackend
from core.models import LineBox, OffsetResult, TocNode, VerifyReport
from core.pdf_engine import get_pages_lines
from core.toc_parser import compute_page_spans, normalize_toc_levels, valid_monotonic_indices

_CN_NUM = r"[零一二三四五六七八九十百千\d]+"
_PREFIX_STRIP_RE = re.compile(
    rf"^(?:"
    rf"第{_CN_NUM}[篇卷部章节单元]\s*"
    rf"|附录\s*[A-Z\d]*\s*"
    rf"|(?:Part|Chapter|Section|Appendix)\s+[A-Z\dIVX]+\s*[:.\-]?\s*"
    rf"|[A-Z]\.\d+(?:\.\d+)*\s+"
    rf"|\d{{1,3}}(?:\.\d{{1,3}})*\s+"
    rf"|[A-Z]\s+(?=[A-Z\u4e00-\u9fff])"
    rf")",
    re.IGNORECASE,
)
_CJK_CHAR_RE = re.compile(r"[\u4e00-\u9fff]")
_LATIN_WORD_RE = re.compile(r"[a-z0-9]{3,}")
_STOPWORDS = frozenset({"the", "and", "for", "with", "from", "into", "that", "this", "are"})


def _normalize_text(text: str) -> str:
    s = unicodedata.normalize("NFKC", text).lower()
    s = re.sub(r"[^\w\u4e00-\u9fff\s]", " ", s)
    return re.sub(r"\s+", " ", s).strip()


def _extract_core_and_prefix(title: str) -> tuple[str, str]:
    t = unicodedata.normalize("NFKC", title).strip()
    m = _PREFIX_STRIP_RE.match(t)
    prefix = m.group(0).strip() if m else ""
    core = t[m.end() :].strip() if m else t
    return _normalize_text(core or t), _normalize_text(prefix)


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
    core: str,
    core_compact: str,
    prefix: str,
    win_text: str,
    prev_line_compact: str = "",
) -> float:
    """Compute heading similarity against a single 1-line or 2-line candidate window."""
    win_compact = win_text.replace(" ", "")
    if not win_compact:
        return 0.0

    is_cjk = bool(_CJK_CHAR_RE.search(core_compact))
    min_exact_len = 3 if is_cjk else 5
    score = 0.0

    if len(core_compact) >= min_exact_len and core_compact in win_compact:
        score = 0.92
    elif is_cjk:
        cjk_chars = _CJK_CHAR_RE.findall(core_compact)
        if cjk_chars:
            if len(cjk_chars) >= 2:
                bigrams = [cjk_chars[i] + cjk_chars[i + 1] for i in range(len(cjk_chars) - 1)]
                hits = sum(1 for bg in bigrams if bg in win_compact)
                bg_score = hits / len(bigrams)
            else:
                bg_score = 0.0
            score = bg_score * 0.90
            # Only allow single-char CJK matching on very short 1-2 char titles or short heading lines
            # that already share bigrams; never run bag-of-single-chars across full body prose.
            if len(cjk_chars) <= 2 and len(win_compact) <= 24:
                char_hits = sum(1 for ch in set(cjk_chars) if ch in win_compact)
                score = max(score, (char_hits / len(set(cjk_chars))) * 0.65)
            elif bg_score >= 0.35 and len(win_compact) <= max(24, len(core_compact) * 2 + 6):
                char_hits = sum(1 for ch in set(cjk_chars) if ch in win_compact)
                score = max(score, (char_hits / len(set(cjk_chars))) * 0.68)
    else:
        words = [w for w in _LATIN_WORD_RE.findall(core) if w not in _STOPWORDS]
        if not words:
            words = _LATIN_WORD_RE.findall(core)
        if words:
            win_words = set(_LATIN_WORD_RE.findall(win_text))
            hits = sum(1 for w in words if w in win_words or w in win_compact)
            score = (hits / len(words)) * 0.88

    if prefix and score >= 0.40:
        pref_compact = prefix.replace(" ", "")
        if pref_compact and (pref_compact in win_compact or pref_compact in prev_line_compact):
            score = min(1.0, score + 0.12)

    return score


def heading_match_score(
    anchor_title: str,
    page_boxes: Sequence[LineBox],
    *,
    expected_book_page: int | None = None,
) -> float:
    """Compute [0, 1] similarity between a TOC heading and candidate heading lines in the upper half of a PDF page."""
    if not page_boxes:
        return 0.0

    core, prefix = _extract_core_and_prefix(anchor_title)
    core_compact = core.replace(" ", "")
    if not core_compact:
        return 0.0

    upper_boxes = [b for b in page_boxes if b.y <= 0.60]
    if not upper_boxes:
        upper_boxes = list(page_boxes)

    grouped = _group_heading_lines(upper_boxes)
    if not grouped:
        return 0.0

    # Separate body heading zone (y >= 0.075) from running-header band (y < 0.075)
    body_lines = [(y, _normalize_text(txt)) for y, txt in grouped if y >= 0.075]
    header_lines = [(y, _normalize_text(txt)) for y, txt in grouped if y < 0.075]
    if not body_lines:
        # Fallback if a cropped/minimal page only contains lines near y < 0.075
        body_lines = header_lines
        header_lines = []

    def _best_in_lines(lines: list[tuple[float, str]]) -> float:
        best = 0.0
        for i, (_, line_txt) in enumerate(lines):
            prev_compact = lines[i - 1][1].replace(" ", "") if i > 0 else ""
            s1 = _score_text_window(core, core_compact, prefix, line_txt, prev_compact)
            if s1 > best:
                best = s1
            if i + 1 < len(lines):
                two_txt = f"{line_txt} {lines[i + 1][1]}".strip()
                s2 = _score_text_window(core, core_compact, prefix, two_txt, prev_compact)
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
            if (b.y < 0.12 or b.y > 0.85) and re.search(rf"\b{re.escape(bp_str)}\b", b.text):
                has_expected_page_num = True
                break

    score = body_score
    if body_score >= 0.35 and has_expected_page_num:
        score = min(1.0, body_score + 0.08)

    if header_score >= 0.40:
        hdr_total = header_score + (0.14 if has_expected_page_num else 0.0)
        score = max(score, hdr_total)

    return round(score, 4)


def _select_anchors(
    nodes: Sequence[TocNode],
    max_anchors: int = 8,
    *,
    total_pages: int | None = None,
) -> tuple[list[TocNode], list[TocNode]]:
    """Select (early_anchors, spread_anchors) from clean monotonic Arabic body TOC entries."""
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
        return [], []

    # Avoid giant OCR-merged multi-entry lines when cleaner titles exist
    clean_len = [n for n in eligible if len(n.title) <= 85]
    if len(clean_len) >= 4:
        eligible = clean_len

    # Prefer level 1 & 2 headings (chapter/section openings appear cleanly in page upper half)
    l12 = [n for n in eligible if n.level <= 2]
    pool = l12 if len(l12) >= 4 else eligible

    # Deduplicate by book_page (keep highest-level heading on each printed page)
    by_bp: dict[int, TocNode] = {}
    for n in pool:
        assert n.book_page is not None
        prev = by_bp.get(n.book_page)
        if prev is None or n.level < prev.level:
            by_bp[n.book_page] = n
    deduped = [by_bp[bp] for bp in sorted(by_bp.keys())]

    early = [n for n in deduped if n.book_page is not None and n.book_page <= 25][:3]
    if not early:
        early = deduped[: min(3, len(deduped))]

    remaining = [n for n in deduped if n not in early]
    need = max(0, max_anchors - len(early))
    if len(remaining) <= need:
        spread = remaining
    elif need > 0:
        step = len(remaining) / need
        spread = [remaining[min(len(remaining) - 1, int(i * step + step * 0.3))] for i in range(need)]
    else:
        spread = []

    return early, spread


def auto_detect_offset(
    pdf_path: str | Path,
    nodes: Sequence[TocNode],
    *,
    toc_end: int,
    total_pages: int,
    ocr_backend: OcrBackend | None = None,
    cached_boxes: dict[int, list[LineBox]] | None = None,
    update_cache: bool = False,
) -> OffsetResult:
    """Detect body page offset (pdf_page = book_page + offset) via 2-phase multi-anchor consensus voting."""
    early_anchors, spread_anchors = _select_anchors(nodes, max_anchors=8, total_pages=total_pages)
    all_anchors = early_anchors + spread_anchors
    if not all_anchors:
        return OffsetResult(offset=0, total_anchors=0, confidence="low", method="none")

    page_cache: dict[int, list[LineBox]] = dict(cached_boxes or {})

    def _ensure_pages(pages: Sequence[int]) -> None:
        missing = sorted({p for p in pages if 1 <= p <= total_pages and p not in page_cache})
        if not missing:
            return
        fetched, _ = get_pages_lines(
            pdf_path,
            missing,
            ocr_backend=ocr_backend,
            fast=True,
            y_max=0.55,
        )
        page_cache.update(fetched)
        if update_cache and cached_boxes is not None:
            cached_boxes.update(fetched)

    # Phase 1: Narrow window discovery right after TOC pages: [toc_end + 1 .. min(total, toc_end + 30)]
    win_start = max(1, toc_end + 1)
    win_end = min(total_pages, toc_end + 30)
    window_pages = list(range(win_start, win_end + 1))
    _ensure_pages(window_pages)

    candidate_scores: Counter[int] = Counter()
    phase1_hits: dict[tuple[int, int], float] = {}  # (anchor_idx, delta) -> score

    for a_idx, anchor in enumerate(early_anchors):
        assert anchor.book_page is not None
        best_p = None
        best_s = 0.0
        for p in window_pages:
            delta = p - anchor.book_page
            if delta < -5 or delta > 65:
                continue
            s = heading_match_score(anchor.title, page_cache.get(p, []), expected_book_page=anchor.book_page)
            if s >= 0.55:
                phase1_hits[(a_idx, delta)] = max(phase1_hits.get((a_idx, delta), 0.0), s)
                candidate_scores[delta] += 1
            if s > best_s:
                best_s = s
                best_p = p
        if best_p is not None and best_s >= 0.45 and not any(k[0] == a_idx for k in phase1_hits):
            delta = best_p - anchor.book_page
            if -5 <= delta <= 65:
                candidate_scores[delta] += 1

    # Always include the natural post-TOC candidate (body page 1 == toc_end + 1 -> delta == toc_end)
    top_candidates = [d for d, _ in candidate_scores.most_common(4)]
    if toc_end >= 0 and toc_end not in top_candidates:
        top_candidates.append(toc_end)
    if 0 not in top_candidates:
        top_candidates.append(0)

    # Finalize jitter candidates (+-1 around top candidate) BEFORE building full target page set
    if top_candidates and spread_anchors:
        lead = top_candidates[0]
        for jitter in (-1, 1):
            cand_delta = lead + jitter
            if cand_delta not in top_candidates:
                top_candidates.append(cand_delta)

    # Phase 2: Targeted full-book consensus verification across ALL anchors and ALL candidates
    target_pages: set[int] = set()
    for delta in top_candidates:
        for anchor in all_anchors:
            assert anchor.book_page is not None
            p = anchor.book_page + delta
            if toc_end < p <= total_pages:
                target_pages.add(p)

    _ensure_pages(sorted(target_pages))

    votes: dict[int, int] = {}
    score_sums: dict[int, float] = {}
    matches_by_delta: dict[int, list[dict[str, Any]]] = {}

    for delta in top_candidates:
        delta_matches: list[dict[str, Any]] = []
        total_s = 0.0
        for anchor in all_anchors:
            assert anchor.book_page is not None
            p = anchor.book_page + delta
            if not (toc_end < p <= total_pages):
                continue
            s = heading_match_score(anchor.title, page_cache.get(p, []), expected_book_page=anchor.book_page)
            if s >= 0.55:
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
        if delta_matches:
            votes[delta] = len(delta_matches)
            score_sums[delta] = total_s
            matches_by_delta[delta] = delta_matches

    if not votes:
        return OffsetResult(
            offset=max(0, toc_end),
            votes={},
            matched_anchors=[],
            total_anchors=len(all_anchors),
            confidence="low",
            method="consensus_vote",
        )

    best_delta = max(
        votes.keys(),
        key=lambda d: (votes[d], round(score_sums[d], 3), -abs(d - toc_end)),
    )
    best_votes = votes[best_delta]
    hit_ratio = best_votes / max(1, len(all_anchors))

    if best_votes >= 3 and hit_ratio >= 0.50:
        conf = "high"
    elif best_votes >= 2 or (best_votes == 1 and len(all_anchors) <= 2):
        conf = "medium"
    else:
        conf = "low"

    return OffsetResult(
        offset=best_delta,
        votes=votes,
        matched_anchors=matches_by_delta[best_delta],
        total_anchors=len(all_anchors),
        confidence=conf,
        method="consensus_vote",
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
    page_cache: dict[int, list[LineBox]] = dict(cached_boxes or {})
    missing = [p for p in front_pages if p not in page_cache]
    if missing:
        fetched, _ = get_pages_lines(
            pdf_path,
            missing,
            ocr_backend=ocr_backend,
            fast=True,
            y_max=0.55,
        )
        page_cache.update(fetched)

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
            if (
                cand_p in eligible_pages
                and heading_match_score(node.title, page_cache.get(cand_p, [])) >= 0.55
            ):
                node.pdf_page = cand_p
                node.is_absolute = True
                last_assigned_p = cand_p
                last_roman_val = node.book_page
                continue

        best_p = None
        best_s = 0.0
        for p in eligible_pages:
            s = heading_match_score(node.title, page_cache.get(p, []))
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
        elif inferred_roman_offset is not None and node.book_page is not None:
            cand_p = node.book_page + inferred_roman_offset
            if min_allowed_p <= cand_p <= max_allowed_p:
                assigned_p = cand_p
            else:
                assigned_p = max(min_allowed_p, min(max_allowed_p, node.book_page))
            node.pdf_page = max(1, min(doc_total, assigned_p))
            node.is_absolute = True
            last_assigned_p = node.pdf_page
            last_roman_val = node.book_page
        elif node.book_page is not None:
            assigned_p = max(min_allowed_p, min(max_allowed_p, node.book_page))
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
            if nxt_bp is not None and prev_n.book_page > nxt_bp and cur_n.book_page <= nxt_bp:
                monotonicity.append(
                    {
                        "index": prev_idx,
                        "title": prev_n.title,
                        "book_page": prev_n.book_page,
                        "neighbor_next": cur_n.book_page,
                        "kind": "ocr_spike_high",
                    }
                )
            else:
                monotonicity.append(
                    {
                        "index": cur_idx,
                        "title": cur_n.title,
                        "book_page": cur_n.book_page,
                        "neighbor_prev": prev_n.book_page,
                        "kind": "non_monotonic_drop",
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
        elif mono_ratio <= 0.08 and (hit_rate >= 0.35 or matched >= 2):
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
        ok=(confidence != "low" and not out_of_range),
    )
