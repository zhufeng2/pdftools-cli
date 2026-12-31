"""2D geometric + rule-based Table-of-Contents parser and formatter."""
from __future__ import annotations

from bisect import bisect_right
import re
import unicodedata
from dataclasses import dataclass
from typing import Sequence

from core.models import LineBox, TocNode

INDENT = "  "

_ROMAN_RE = re.compile(
    r"^(?=[ivxlcdm]+$)m{0,4}(cm|cd|d?c{0,3})(xc|xl|l?x{0,3})(ix|iv|v?i{0,3})$",
    re.IGNORECASE | re.ASCII,
)
_ROMAN_VAL = {"i": 1, "v": 5, "x": 10, "l": 50, "c": 100, "d": 500, "m": 1000}

_CANON_STRIP_RE = re.compile(r"[^a-z0-9\u4e00-\u9fff]+")
_TOC_HEADER_CANON = frozenset(
    {
        "contents",
        "tableofcontents",
        "briefcontents",
        "brieftableofcontents",
        "目录",
        "目次",
        "月录",
        "日录",
    }
)
_NON_TOC_LIST_CANON = frozenset(
    {
        "listoffigures",
        "listoftables",
        "listofsymbols",
        "listofabbreviations",
        "listofillustrations",
        "listofalgorithms",
        "figures",
        "tables",
        "插图目录",
        "附表目录",
        "图目录",
        "表目录",
        "图表目录",
        "符号表",
        "缩略语表",
    }
)


def canonicalize_for_match(text: str) -> str:
    """Space- and punctuation-free NFKC lowercase form for spacing/ligature-immune matching."""
    return _CANON_STRIP_RE.sub("", unicodedata.normalize("NFKC", text).lower())


def is_toc_header(text: str) -> bool:
    """Return True if text is a TOC banner/header regardless of letter-spacing or missing spaces."""
    return canonicalize_for_match(text) in _TOC_HEADER_CANON


def is_non_toc_list_header(text: str) -> bool:
    """Return True if text is an explicit non-TOC list banner (List of Figures/Tables/Symbols)."""
    return canonicalize_for_match(text) in _NON_TOC_LIST_CANON


_OUTER_DECOR_CHARS = "()（）[]【】{}<>《》「」『』〈〉·•・.．…⋯_＿—–-:,;\"'“”‘’"


def extract_loose_page_token(text: str, *, total_pages: int = 9999) -> tuple[int, bool] | None:
    """Universal format-agnostic trailing page token extractor: returns (page_num, is_roman) or None.

    Strips arbitrary outer decorative punctuation around the trailing token (e.g. '66', '(66)', '[66]',
    '-66-', '（iv）') without relying on book-specific wrapper regexes.
    """
    t = _DOT_LEADER_RE.sub(" ", text).strip()
    if not t:
        return None
    # Reject dotted section numbers like "1.2.3" at line end
    if re.search(r"\d+\.\d+\s*$", t):
        return None
    parts = t.split()
    if not parts:
        return None
    last_tok = parts[-1].strip(_OUTER_DECOR_CHARS)
    # Also support CJK title directly glued to trailing digits (e.g. "第一章绪论12")
    if not last_tok:
        return None
    if not (last_tok.isascii() and last_tok.isdigit()) and parse_roman(last_tok) is None:
        m_cjk = re.search(r"[\u4e00-\u9fff](\d{1,4})$", last_tok, re.ASCII)
        if m_cjk:
            last_tok = m_cjk.group(1)
        else:
            return None
    if last_tok.isascii() and last_tok.isdigit():
        val = int(last_tok)
        if 1 <= val <= max(total_pages + 50, 999):
            return val, False
        return None
    # Front-matter Roman page numbers are small (i..xxxix); ignore bare math variables/OCR noise like 'l', 'c', 'd', 'm'
    rv = parse_roman(last_tok, max_value=40)
    if rv is not None and not (len(last_tok) == 1 and last_tok.lower() not in ("i", "v", "x")):
        return rv, True
    return None
_DOT_LEADER_RE = re.compile(
    r"(?:\s*(?:[…⋯]+|[.．·•・_＿]{2,})\s*|\s*(?:[.．·•・]\s+){2,}[.．·•・]?\s*|\s*[—–\-]{3,}\s*)"
)
_CJK_RE = re.compile(r"[\u4e00-\u9fff]")

# Year ranges like "2020-2025 ..." or "1998–2004 ..." must NOT be treated as section numbers.
_YEAR_RANGE_RE = re.compile(r"^(?:19|20)\d{2}\s*[-–—~]\s*(?:(?:19|20)?\d{2})\b")

# Section heading starters used both for level inference and preventing erroneous line merges.
_CN_NUM = r"[零一二三四五六七八九十百千\d]+"
_NEW_HEADING_PREFIX_RE = re.compile(
    rf"^(?:"
    rf"第{_CN_NUM}[篇卷部章节单元]"
    rf"|附录\s*[A-Z\d]?"
    rf"|(?:Part|Volume|Book|Chapter|Section|Appendix)\s+[A-Z\dIVX]+\b"
    rf"|\d{{1,3}}(?:\.\d{{1,3}})+(?=\s|$|[\u4e00-\u9fffA-Za-z])"
    rf"|\d{{1,2}}-\d{{1,3}}(?=\s|$|[\u4e00-\u9fffA-Za-z])"
    rf"|[A-Z]\.\d+(?:\.\d+)*(?=\s|$)"
    rf"|\d{{1,2}}\s+[A-Z\u4e00-\u9fff]"
    rf"|[A-Z]\s+[A-Z][a-z]+"
    rf"|(?:Preface|Foreword|Bibliography|References|Index|Glossary|前言|序言?|参考文献|索引|后记|致谢)\b"
    rf")",
    re.IGNORECASE,
)

# Standalone front/back matter headings that should never be merged into a following chapter.
_STANDALONE_HEADING_RE = re.compile(
    r"^(?:preface|foreword|contents|bibliography|references|index|glossary|acknowledgments?|"
    r"前言|序言?|目录|目次|参考文献|索引|后记|致谢|附录)$",
    re.IGNORECASE,
)


def parse_roman(token: str, *, max_value: int = 80) -> int | None:
    """Parse a strict Roman numeral (1..max_value) or return None."""
    s = token.strip().lower()
    if not s or not _ROMAN_RE.match(s):
        return None
    total = 0
    prev = 0
    for ch in reversed(s):
        val = _ROMAN_VAL[ch]
        if val < prev:
            total -= val
        else:
            total += val
            prev = val
    if 1 <= total <= max_value:
        return total
    return None


@dataclass(slots=True)
class _VisualLine:
    text: str
    x_left: float
    x_right: float
    y_top: float
    y_bottom: float
    h: float
    page: int
    col_x_min: float
    col_x_max: float
    col_idx: int
    last_box_text: str
    last_box_x: float
    last_gap: float


def _is_isolated_page_num(text: str) -> bool:
    t = text.strip()
    if re.fullmatch(r"\d{1,4}", t):
        return True
    if parse_roman(t) is not None and len(t) <= 8:
        return True
    return False


def _is_toc_running_header(text: str) -> bool:
    cleaned = re.sub(r"\b(?:\d{1,4}|[ivxlcdm]{1,6})\b", "", text, flags=re.IGNORECASE)
    return is_toc_header(cleaned)


def _filter_page_noise(boxes: Sequence[LineBox]) -> list[LineBox]:
    """Remove top/bottom running headers, page numbers, and standalone Contents banners (at any y)."""
    non_empty = [b for b in boxes if b.text.strip()]
    all_rows = _group_horizontal_rows(non_empty)

    # Identify row-level TOC banners (no y-coordinate restriction!) and top/bottom running headers/page nums
    # (height-only generous band < 0.18 / > 0.82, full width) without deleting right-aligned TOC page numbers.
    noise_box_ids: set[int] = set()
    last_row_idx = len(all_rows) - 1
    for row_idx, vl_row in enumerate(all_rows):
        row_min_y = min(b.y for b in vl_row)
        row_max_y = max(b.y_bottom for b in vl_row)
        merged_row = " ".join(b.text.strip() for b in vl_row)
        if is_toc_header(merged_row) or (
            (row_min_y < 0.18 or row_max_y > 0.82) and _is_toc_running_header(merged_row)
        ):
            for b in vl_row:
                noise_box_ids.add(id(b))
            continue

        if row_idx == 0 and row_min_y < 0.18 and all(_is_isolated_page_num(b.text) for b in vl_row):
            for b in vl_row:
                noise_box_ids.add(id(b))
            continue

        if row_idx == last_row_idx and row_max_y > 0.82 and all(_is_isolated_page_num(b.text) for b in vl_row):
            for b in vl_row:
                noise_box_ids.add(id(b))

    kept: list[LineBox] = []
    for b in non_empty:
        if id(b) in noise_box_ids:
            continue
        t = b.text.strip()
        if b.y < 0.04 or b.y_bottom > 0.965:
            continue
        if (b.y < 0.18 or b.y_bottom > 0.82) and _is_toc_running_header(t):
            continue
        if is_toc_header(t):
            continue
        kept.append(b)
    return kept


def _group_horizontal_rows(col_boxes: Sequence[LineBox]) -> list[list[LineBox]]:
    """Group boxes sitting on the same visual horizontal baseline."""
    ordered = sorted(col_boxes, key=lambda b: (b.y_center, b.x))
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
    rows.sort(key=lambda r: sum(b.y_center for b in r) / len(r))
    for r in rows:
        r.sort(key=lambda b: b.x)
    return rows


def _ends_with_page_token(text: str) -> bool:
    return extract_loose_page_token(text) is not None


def _split_columns(boxes: Sequence[LineBox]) -> list[tuple[list[LineBox], float, float]]:
    """Detect genuine two-column TOC layouts (e.g. Chinese textbooks) vs single-column layouts."""
    if not boxes:
        return []

    body = [b for b in boxes if b.y >= 0.08]
    if len(body) < 4:
        xs = [b.x for b in boxes]
        xrs = [b.x_right for b in boxes]
        return [(list(boxes), min(xs), max(xrs))]

    best_split: float | None = None
    best_score = -1.0
    short_page = len(body) < 12

    for step in range(44, 57):
        mid = step / 100.0
        left = [b for b in body if b.x_right <= mid]
        right = [b for b in body if b.x >= mid]
        crossing = [b for b in body if b.x < mid < b.x_right]

        min_side = 2 if short_page else 4
        if len(left) < min_side or len(right) < min_side:
            continue
        if short_page and crossing:
            continue
        if len(crossing) / len(body) > 0.12:
            continue

        # Crucial invariant: in a true 2-column TOC, the LEFT column itself has right-aligned
        # page numbers near the gutter AND the RIGHT column has actual titles (not just page numbers).
        left_page_hits = sum(
            1
            for b in left
            if b.x_right >= mid - 0.12 and _ends_with_page_token(b.text)
        )
        right_title_hits = sum(
            1
            for b in right
            if not _is_isolated_page_num(b.text) and len(b.text.strip()) >= 2
        )
        min_hits = 1 if short_page else 3
        if left_page_hits >= min_hits and right_title_hits >= min_hits:
            min_gap_l = min(mid - b.x_right for b in left)
            min_gap_r = min(b.x - mid for b in right)
            if short_page and min(min_gap_l, min_gap_r) < 0.015:
                continue
            gutter_bonus = min(min_gap_l, min_gap_r) * 100.0
            center_penalty = abs(mid - 0.50) * 15.0
            score = (left_page_hits + right_title_hits) + gutter_bonus - center_penalty - len(crossing) * 6.0
            if score > best_score:
                best_score = score
                best_split = mid

    if best_split is None:
        xs = [b.x for b in boxes]
        xrs = [b.x_right for b in boxes]
        return [(list(boxes), min(xs), max(xrs))]

    # Refine split to the exact center of the gutter between left and right columns
    left_body = [b for b in body if (b.x + b.x_right) * 0.5 < best_split]
    right_body = [b for b in body if (b.x + b.x_right) * 0.5 >= best_split]
    if left_body and right_body:
        gutter_left = max(b.x_right for b in left_body if b.x_right <= best_split + 0.03)
        gutter_right = min(b.x for b in right_body if b.x >= best_split - 0.03)
        if gutter_right > gutter_left:
            best_split = (gutter_left + gutter_right) * 0.5

    left_all = [b for b in boxes if (b.x + b.x_right) * 0.5 < best_split]
    right_all = [b for b in boxes if (b.x + b.x_right) * 0.5 >= best_split]
    columns: list[tuple[list[LineBox], float, float]] = []
    for col in (left_all, right_all):
        if col:
            columns.append((col, min(b.x for b in col), max(b.x_right for b in col)))
    return columns


def _assemble_visual_lines(
    col_boxes: Sequence[LineBox],
    *,
    col_x_min: float,
    col_x_max: float,
    col_idx: int,
) -> list[_VisualLine]:
    """Merge boxes that sit on the same visual horizontal baseline into VisualLines."""
    if not col_boxes:
        return []

    ordered = sorted(col_boxes, key=lambda b: (b.y_center, b.x))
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

    rows.sort(key=lambda r: sum(b.y_center for b in r) / len(r))
    visual_lines: list[_VisualLine] = []

    for row in rows:
        row.sort(key=lambda b: b.x)
        parts = [b.text.strip() for b in row if b.text.strip()]
        if not parts:
            continue
        joined = " ".join(parts)
        last_box = row[-1]
        last_gap = (last_box.x - row[-2].x_right) if len(row) >= 2 else 0.0
        y_top = min(b.y for b in row)
        y_bot = max(b.y_bottom for b in row)
        visual_lines.append(
            _VisualLine(
                text=joined,
                x_left=row[0].x,
                x_right=last_box.x_right,
                y_top=y_top,
                y_bottom=y_bot,
                h=max(0.008, y_bot - y_top),
                page=row[0].page,
                col_x_min=col_x_min,
                col_x_max=col_x_max,
                col_idx=col_idx,
                last_box_text=last_box.text.strip(),
                last_box_x=last_box.x,
                last_gap=max(0.0, last_gap),
            )
        )
    return visual_lines


_STANDALONE_DOTTED_ID_RE = re.compile(r"^\d{1,3}(?:\.\d{1,3})+$")
_STANDALONE_STRUCTURAL_ID_RE = re.compile(
    r"^(?:Part|Volume|Book|Chapter|Section|Unit|Appendix)\s+\d{1,4}$",
    re.IGNORECASE,
)


def _clean_title(title: str, *, preserve_word_hyphen: bool = False) -> str:
    t = _DOT_LEADER_RE.sub(" ", title)
    # Remove stray trailing dots/spaces/dashes left from dot leaders
    if preserve_word_hyphen and re.search(r"[A-Za-z]-$", t):
        t = re.sub(r"[\s.．·•・…⋯_＿—–]+$", "", t)
    else:
        t = re.sub(r"[\s.．·•・…⋯_＿—–\-]+$", "", t)
    t = re.sub(r"\s{2,}", " ", t).strip()
    # Fix common OCR confusions on leading chapter numbers ("I1 Holography" -> "11 Holography")
    t = re.sub(r"^[Il](\d)\s+(?=[A-Z\u4e00-\u9fff])", r"1\1 ", t)
    return t


def _extract_trailing_page(
    vline: _VisualLine,
) -> tuple[str, int | None, bool, bool, str]:
    """Extract (title, book_page, is_absolute, is_roman, roman_label) via one universal trailing-token rule."""
    raw = vline.text.strip()
    col_width = max(0.15, vline.col_x_max - vline.col_x_min)
    rel_right = (vline.x_right - vline.col_x_min) / col_width
    has_leader = bool(_DOT_LEADER_RE.search(raw))
    detached_gap = vline.last_gap >= 0.035 * col_width
    near_right_margin = rel_right >= 0.72

    # Collapse dot leaders before matching trailing page token
    normalized = _DOT_LEADER_RE.sub("  ", raw).strip()

    # 1. Explicit absolute page marker "@12" (must be >= 1)
    m_abs = re.match(r"^(.*?)\s+@(\d{1,5})\s*$", normalized)
    if m_abs:
        abs_page = int(m_abs.group(2))
        if abs_page >= 1:
            return _clean_title(m_abs.group(1)), abs_page, True, False, ""
        return _clean_title(raw), None, False, False, ""

    # 2. Universal trailing page token (bare or wrapped in any outer punctuation like (66), [66], -66-, (iv))
    has_multi_space = bool(re.search(r"\s{2,}\S+\s*$", normalized))
    has_explicit_sep = has_leader or detached_gap or has_multi_space
    if not has_explicit_sep and (
        bool(_STANDALONE_DOTTED_ID_RE.fullmatch(normalized))
        or bool(_STANDALONE_STRUCTURAL_ID_RE.fullmatch(normalized))
    ):
        return _clean_title(raw), None, False, False, ""

    # Split trailing whitespace-separated token (handling decorative wrappers with optional inner spaces like "( 66 )" or "- 66 -")
    # Also allow standalone page-number continuation lines like "•361" or "361" where title is empty (merged with pending).
    m_tail = re.match(
        r"^(.*?)(?:^|[\s.．·•・…⋯_＿—–\-]+|(?<=[\u4e00-\u9fff]))"
        r"([(\（\[【{<《「『〈\-—–]*\s*(?:\d{1,4}|[ivxlcdm]{1,8})\s*[)\）\]】}>》」』〉\-—–]*)\s*$",
        normalized,
        re.IGNORECASE,
    )
    if m_tail:
        head_raw = m_tail.group(1)
        tail_raw = m_tail.group(2)
        core_tok = tail_raw.strip(_OUTER_DECOR_CHARS + " ")
        cand_title = _clean_title(head_raw)
        if core_tok.isascii() and core_tok.isdigit():
            page_num = int(core_tok)
            if page_num >= 1 and (has_explicit_sep or near_right_margin):
                if not (1900 <= page_num <= 2099 and not has_explicit_sep):
                    return cand_title, page_num, False, False, ""
        else:
            rom_val = parse_roman(core_tok)
            if (
                rom_val is not None
                and cand_title
                and not is_toc_header(cand_title)
                and (has_explicit_sep or rel_right >= 0.76)
                and (core_tok.islower() or has_explicit_sep)
            ):
                return cand_title, rom_val, False, True, core_tok.lower()

    return _clean_title(raw), None, False, False, ""


def _iter_toc_columns(
    pages_boxes: dict[int, list[LineBox]],
) -> list[tuple[int, list[_VisualLine], float, float]]:
    """Yield (page_num, visual_lines, col_x_min, col_width) in reading order across sorted pages/columns."""
    out: list[tuple[int, list[_VisualLine], float, float]] = []
    for page_num in sorted(pages_boxes.keys()):
        filtered = _filter_page_noise(pages_boxes[page_num])
        for col_idx, (col_boxes, col_x_min, col_x_max) in enumerate(_split_columns(filtered)):
            vlines = _assemble_visual_lines(
                col_boxes,
                col_x_min=col_x_min,
                col_x_max=col_x_max,
                col_idx=col_idx,
            )
            out.append((page_num, vlines, col_x_min, max(0.15, col_x_max - col_x_min)))
    return out


def build_compact_toc_lines(pages_boxes: dict[int, list[LineBox]]) -> list[str]:
    """Assemble reading-order visual lines with quantized indentation for token-frugal LLM fallback."""
    out: list[str] = []
    for _, vlines, col_x_min, col_width in _iter_toc_columns(pages_boxes):
        for vl in vlines:
            cleaned = _DOT_LEADER_RE.sub("  ", vl.text).strip()
            cleaned = re.sub(r"\s{3,}", "  ", cleaned)
            if not cleaned or is_toc_header(cleaned):
                continue
            rel_x = max(0.0, (vl.x_left - col_x_min) / col_width)
            indent_bucket = min(4, int(rel_x / 0.055))
            out.append(f"{indent_bucket}|{cleaned}")
    return out


def _join_wrapped_text(chunks: Sequence[str]) -> str:
    """Join wrapped title segments with language-appropriate spacing (CJK vs Latin)."""
    out = ""
    last_idx = len(chunks) - 1
    for idx, chunk in enumerate(chunks):
        part = _clean_title(chunk, preserve_word_hyphen=(idx < last_idx))
        if not part:
            continue
        if not out:
            out = part
            continue
        if out.endswith("-") and len(out) >= 2 and out[-2].isalpha() and part[0].islower():
            out = out + part
        elif _CJK_RE.search(out[-1]) and _CJK_RE.search(part[0]):
            out = out + part
        else:
            out = f"{out} {part}"
    return _clean_title(out)


def _starts_new_heading(text: str) -> bool:
    t = text.strip()
    if not t or _YEAR_RANGE_RE.match(t):
        return False
    if _NEW_HEADING_PREFIX_RE.match(t):
        return True
    canon = canonicalize_for_match(t)
    return bool(re.match(r"^(?:part|volume|book|chapter|section|appendix|unit)\d+", canon))


def _is_continuation(prev: _VisualLine, first: _VisualLine, cur: _VisualLine, cur_title: str) -> bool:
    if cur.page != prev.page or cur.col_idx != prev.col_idx:
        return False
    if _STANDALONE_HEADING_RE.match(_clean_title(first.text)):
        return False
    if _starts_new_heading(cur_title):
        return False
    line_h = max(0.010, min(prev.h, cur.h))
    gap = cur.y_top - prev.y_bottom
    if gap < -0.012 or gap > max(0.028, 2.4 * line_h):
        return False
    # Continuation lines are aligned with or indented relative to the start line.
    if cur.x_left < first.x_left - 0.025:
        return False
    return True


def detect_prefix_level(title: str, *, has_parts: bool = False) -> int | None:
    """Infer 1-based hierarchy level from explicit section/chapter prefixes, or None."""
    t = title.strip()
    if not t:
        return None

    # Fix legacy bug: year ranges like "2020-2025 Roadmap" are NOT "1-1" subsections.
    if _YEAR_RANGE_RE.match(t):
        return None

    # Chinese structural keywords
    if re.match(rf"^第{_CN_NUM}[篇卷部]", t):
        return 1
    if re.match(rf"^第{_CN_NUM}章", t):
        return 2 if has_parts else 1
    if re.match(rf"^第{_CN_NUM}[节单元]", t):
        return 3 if has_parts else 2
    if re.match(r"^附录\s*[A-Z\d]+", t, re.IGNORECASE):
        return 2 if has_parts else 1
    if re.match(r"^附录\b", t):
        return 1
    if re.match(r"^(?:前言|序言?|目录|目次|参考文献|索引|后记|致谢|跋)(?:\s|$)", t):
        return 1
    if re.match(r"^[一二三四五六七八九十]+[、．.]", t):
        return 3 if has_parts else 2
    if re.match(r"^[（(][一二三四五六七八九十]+[）)]", t):
        return 4 if has_parts else 3
    if re.match(r"^[（(]\d+[）)]|^\d+[）)]", t):
        return 5 if has_parts else 4

    # English structural keywords (also handle glued/spaced forms via spaceless canonical prefix)
    canon = canonicalize_for_match(t)
    if re.match(r"^(?:Part|Volume|Book)\b", t, re.IGNORECASE) or re.match(r"^(?:part|volume|book)\d+", canon):
        return 1
    if re.match(r"^(?:Chapter|Appendix)\b", t, re.IGNORECASE) or re.match(r"^(?:chapter|appendix)\d+", canon):
        return 2 if has_parts else 1
    if re.match(r"^(?:Section|Unit)\b", t, re.IGNORECASE) or re.match(r"^(?:section|unit)\d+", canon):
        return 3 if has_parts else 2
    if re.match(
        r"^(?:Preface|Foreword|Bibliography|References|Index|Glossary|Acknowledgments?)\b",
        t,
        re.IGNORECASE,
    ):
        return 1

    # Dotted numeric prefixes: 1.1 -> 2, 2.1.6 -> 3, 12.5.2 -> 3
    m_dot = re.match(r"^(\d{1,3}(?:\.\d{1,3})+)(?=\s|$|[\u4e00-\u9fffA-Za-z])", t)
    if m_dot:
        depth = m_dot.group(1).count(".") + 1
        return min(depth + (1 if has_parts else 0), 5)

    # Appendix dotted prefixes: A.1 -> 2, C.2 -> 2, A.1.2 -> 3
    m_app_dot = re.match(r"^[A-Z](\.\d{1,2})+(?=\s|$)", t)
    if m_app_dot:
        depth = m_app_dot.group(0).count(".") + 1
        return min(depth + (1 if has_parts else 0), 5)

    # Hyphenated chapter-section prefixes: 1-1 -> 2 (strictly 1-2 digit prefix, avoids years)
    if re.match(r"^\d{1,2}-\d{1,3}(?=\s|$|[\u4e00-\u9fffA-Za-z])", t):
        return 3 if has_parts else 2

    # Single chapter number, Roman chapter prefix (e.g. "II Holography"), or Appendix letter ("A Delta Functions")
    if re.match(r"^\d{1,2}\s+\S", t):
        return 2 if has_parts else 1
    if re.match(r"^(?:I{2,3}|IV|VI{0,3}|IX|XI{0,2})\s+[A-Z\u4e00-\u9fff]", t):
        return 2 if has_parts else 1
    if re.match(r"^[A-Z]\s+[A-Z\u4e00-\u9fff]", t):
        return 2 if has_parts else 1

    return None


def _cluster_indents(rel_xs: Sequence[float], tol: float = 0.032) -> list[float]:
    """Cluster normalized left x-coordinates into sorted indentation tier centers."""
    if not rel_xs:
        return [0.0]
    sorted_xs = sorted(rel_xs)
    clusters: list[list[float]] = [[sorted_xs[0]]]
    for x in sorted_xs[1:]:
        center = sum(clusters[-1]) / len(clusters[-1])
        if abs(x - center) <= tol:
            clusters[-1].append(x)
        else:
            clusters.append([x])
    return [sum(c) / len(c) for c in clusters[:5]]


def _indent_level(rel_x: float, centers: Sequence[float]) -> int:
    best_idx = 0
    best_dist = abs(rel_x - centers[0])
    for idx, center in enumerate(centers[1:], start=1):
        d = abs(rel_x - center)
        if d < best_dist:
            best_dist = d
            best_idx = idx
    return best_idx + 1


_CN_DIGIT_MAP = {"零": 0, "一": 1, "二": 2, "三": 3, "四": 4, "五": 5, "六": 6, "七": 7, "八": 8, "九": 9}


def _parse_cn_or_arabic_int(token: str) -> int | None:
    s = token.strip()
    if s.isdecimal():
        if len(s) > 4:
            return None
        return int(s)
    if s == "十":
        return 10
    if len(s) == 2 and s[0] == "十" and s[1] in _CN_DIGIT_MAP:
        return 10 + _CN_DIGIT_MAP[s[1]]
    if len(s) == 2 and s[0] in _CN_DIGIT_MAP and s[1] == "十":
        return _CN_DIGIT_MAP[s[0]] * 10
    if len(s) == 3 and s[0] in _CN_DIGIT_MAP and s[1] == "十" and s[2] in _CN_DIGIT_MAP:
        return _CN_DIGIT_MAP[s[0]] * 10 + _CN_DIGIT_MAP[s[2]]
    if len(s) == 1 and s in _CN_DIGIT_MAP:
        return _CN_DIGIT_MAP[s]
    return None


def _extract_section_chain_key(title: str) -> tuple[int, ...] | None:
    """Extract numeric tuple key like (1,), (1, 1), (2, 1, 6) from chapter/section headings."""
    t = title.strip()
    if not t or _YEAR_RANGE_RE.match(t):
        return None
    m_cn_ch = re.match(rf"^第({_CN_NUM})章", t)
    if m_cn_ch:
        val = _parse_cn_or_arabic_int(m_cn_ch.group(1))
        return (val,) if val is not None else None
    m_en_ch = re.match(r"^Chapter\s+(\d{1,2})\b", t, re.IGNORECASE)
    if m_en_ch:
        return (int(m_en_ch.group(1)),)
    m_dot = re.match(r"^(\d{1,2}(?:\.\d{1,3})+)(?=\s|$|[\u4e00-\u9fffA-Za-z])", t)
    if m_dot:
        return tuple(int(p) for p in m_dot.group(1).split("."))
    m_hyp = re.match(r"^(\d{1,2})-(\d{1,3})(?=\s|$|[\u4e00-\u9fffA-Za-z])", t)
    if m_hyp:
        return (int(m_hyp.group(1)), int(m_hyp.group(2)))
    m_single = re.match(r"^(\d{1,2})\s+[A-Z\u4e00-\u9fff]", t)
    if m_single:
        return (int(m_single.group(1)),)
    return None


def parse_toc_boxes(pages_boxes: dict[int, list[LineBox]]) -> list[TocNode]:
    """Parse 2D normalized LineBoxes from TOC pages into structured TocNodes."""
    @dataclass(slots=True)
    class _RawEntry:
        title: str
        book_page: int | None
        is_absolute: bool
        is_roman: bool
        roman_label: str
        rel_x: float
        source_page: int

    raw_entries: list[_RawEntry] = []
    orphan_headings: list[tuple[str, tuple[int, ...], float, int]] = []

    def _stash_pending_if_numbered(
        pend_lines: Sequence[_VisualLine],
        c_min: float,
        c_width: float,
    ) -> None:
        if not pend_lines:
            return
        joined = _join_wrapped_text([p.text for p in pend_lines])
        key = _extract_section_chain_key(joined)
        if key is not None:
            rx = max(0.0, (pend_lines[0].x_left - c_min) / c_width)
            orphan_headings.append((joined, key, rx, pend_lines[0].page))
            if len(orphan_headings) > 4:
                del orphan_headings[:-4]

    for page_num, vlines, col_x_min, col_width in _iter_toc_columns(pages_boxes):
        pending: list[_VisualLine] = []

        for vl in vlines:
            title, book_page, is_abs, is_roman, roman_label = _extract_trailing_page(vl)
            if not title and book_page is None:
                continue

            # Skip TOC header lines anywhere on the page
            if is_toc_header(title):
                continue

            if book_page is None:
                if pending and len(pending) < 3 and _is_continuation(pending[-1], pending[0], vl, title):
                    pending.append(vl)
                else:
                    _stash_pending_if_numbered(pending, col_x_min, col_width)
                    pending = [vl]
                continue

            # Line has a page number
            if pending and _is_continuation(pending[-1], pending[0], vl, title):
                merged_title = _join_wrapped_text([p.text for p in pending] + [title])
                start_x = pending[0].x_left
            else:
                _stash_pending_if_numbered(pending, col_x_min, col_width)
                merged_title = title
                start_x = vl.x_left
            pending = []

            if not merged_title:
                continue

            # Recover preceding numbered headings whose right-margin page digit (commonly thin '1')
            # was missed by OCR (e.g. "第1章 ...", "1.1 引言" before "1.2 ... 3", or "1 Intro" before "1.1 ... 1").
            if orphan_headings and not is_roman and not is_abs:
                cur_key = _extract_section_chain_key(merged_title)
                if cur_key is not None:
                    prev_bp = next(
                        (
                            e.book_page
                            for e in reversed(raw_entries)
                            if not e.is_roman and not e.is_absolute and e.book_page
                        ),
                        0,
                    )
                    prev_key: tuple[int, ...] | None = None
                    for e in reversed(raw_entries):
                        pk = _extract_section_chain_key(e.title)
                        if pk is not None:
                            prev_key = pk
                            break
                    for o_title, o_key, o_rx, o_pg in orphan_headings:
                        if o_key[0] != cur_key[0] or o_key >= cur_key:
                            continue
                        if prev_key is not None and o_key <= prev_key:
                            continue
                        if prev_bp == 0 and o_key[0] == 1:
                            inferred_bp = 1 if book_page >= 1 else book_page
                        else:
                            inferred_bp = book_page if book_page <= prev_bp + 1 else book_page - 1
                        raw_entries.append(
                            _RawEntry(
                                title=o_title,
                                book_page=inferred_bp,
                                is_absolute=False,
                                is_roman=False,
                                roman_label="",
                                rel_x=o_rx,
                                source_page=o_pg,
                            )
                        )
                        prev_key = o_key
                orphan_headings.clear()

            rel_x = max(0.0, (start_x - col_x_min) / col_width)
            raw_entries.append(
                _RawEntry(
                    title=merged_title,
                    book_page=book_page,
                    is_absolute=is_abs,
                    is_roman=is_roman,
                    roman_label=roman_label,
                    rel_x=rel_x,
                    source_page=page_num,
                )
            )

        _stash_pending_if_numbered(pending, col_x_min, col_width)

    if not raw_entries:
        return []

    has_parts = any(
        re.match(rf"^(?:第{_CN_NUM}[篇卷部]|Part\s+[IVX\d]+\b)", e.title, re.IGNORECASE)
        for e in raw_entries
    )
    has_standalone_appendix = any(re.fullmatch(r"附录", e.title.strip()) for e in raw_entries)

    indent_centers = _cluster_indents([e.rel_x for e in raw_entries])
    nodes: list[TocNode] = []

    for e in raw_entries:
        lvl = detect_prefix_level(e.title, has_parts=has_parts)
        if lvl is None:
            lvl = _indent_level(e.rel_x, indent_centers)
        elif has_standalone_appendix and re.match(r"^附录\s*[A-Z\d]+", e.title, re.IGNORECASE):
            lvl = 2 if not has_parts else 3

        nodes.append(
            TocNode(
                level=max(1, min(6, lvl)),
                title=e.title,
                book_page=e.book_page,
                pdf_page=e.book_page if (e.is_absolute and e.book_page is not None and e.book_page >= 1) else 0,
                is_absolute=e.is_absolute,
                is_roman=e.is_roman,
                roman_label=e.roman_label,
                source_page=e.source_page,
            )
        )

    return nodes


def valid_monotonic_indices(nodes: Sequence[TocNode], total_pages: int) -> set[int]:
    """Compute indices of non-Roman/non-absolute nodes forming a longest non-decreasing valid book_page chain."""
    seq: list[tuple[int, int]] = []
    for idx, n in enumerate(nodes):
        if not n.is_roman and not n.is_absolute and n.book_page is not None and 1 <= n.book_page <= total_pages:
            seq.append((idx, n.book_page))
    if not seq:
        return set()

    tails_val: list[int] = []
    tails_pos: list[int] = []
    parent = [-1] * len(seq)
    for pos, (_, val) in enumerate(seq):
        i = bisect_right(tails_val, val)
        if i == len(tails_val):
            tails_val.append(val)
            tails_pos.append(pos)
        else:
            tails_val[i] = val
            tails_pos[i] = pos
        if i > 0:
            parent[pos] = tails_pos[i - 1]

    valid: set[int] = set()
    cur = tails_pos[-1]
    while cur != -1:
        valid.add(seq[cur][0])
        cur = parent[cur]
    return valid


def normalize_toc_levels(nodes: Sequence[TocNode]) -> int:
    """Normalize hierarchy in-place so PyMuPDF set_toc invariants hold (first=1, step<=+1)."""
    fixes = 0
    prev_level = 0
    for idx, node in enumerate(nodes):
        if idx == 0:
            if node.level != 1:
                node.level = 1
                fixes += 1
            prev_level = 1
            continue
        if node.level < 1:
            node.level = 1
            fixes += 1
        elif node.level > prev_level + 1:
            node.level = prev_level + 1
            fixes += 1
        prev_level = node.level
    return fixes


def compute_page_spans(nodes: Sequence[TocNode], total_pages: int) -> None:
    """Populate inclusive [pdf_page, pdf_end] spans for every node in-place."""
    n = len(nodes)
    for i, node in enumerate(nodes):
        if node.pdf_page < 1 or node.pdf_page > total_pages:
            node.pdf_end = 0
            continue
        end = total_pages
        for j in range(i + 1, n):
            nxt = nodes[j]
            if nxt.level <= node.level and 1 <= nxt.pdf_page <= total_pages:
                if nxt.pdf_page > node.pdf_page:
                    end = nxt.pdf_page - 1
                else:
                    end = node.pdf_page
                break
        node.pdf_end = max(node.pdf_page, min(total_pages, end))


def format_toc_text(nodes: Sequence[TocNode], *, use_pdf_pages: bool = False) -> str:
    """Render TocNodes into human-editable indented text (supports @abs and Roman pages)."""
    lines: list[str] = []
    for node in nodes:
        prefix = INDENT * max(0, node.level - 1)
        if use_pdf_pages and node.pdf_page >= 1:
            page_str = f"@{node.pdf_page}"
        elif node.is_absolute and node.pdf_page >= 1:
            page_str = f"@{node.pdf_page}"
        elif node.is_roman and node.roman_label:
            page_str = node.roman_label
        elif node.book_page is not None:
            page_str = str(node.book_page)
        else:
            page_str = "1"
        lines.append(f"{prefix}{node.title} {page_str}")
    return "\n".join(lines) + ("\n" if lines else "")


def parse_toc_text(toc_text: str) -> list[TocNode]:
    """Parse user-edited indented TOC text into TocNodes.

    Supports:
      - Leading spaces/tabs for hierarchy (auto-detects indent unit or falls back to prefix rules)
      - Trailing `@12` -> absolute physical PDF page (ignores offset)
      - Trailing `iv` -> Roman front-matter page
      - Trailing `14` -> Arabic book page
    """
    raw_lines: list[tuple[int, str]] = []
    for line in toc_text.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = 0
        for ch in line:
            if ch == " ":
                indent += 1
            elif ch == "\t":
                indent += 4
            else:
                break
        raw_lines.append((indent, stripped))

    if not raw_lines:
        return []

    indent_tiers = sorted({ind for ind, _ in raw_lines})
    has_explicit_indent = len(indent_tiers) > 1
    has_parts = any(
        re.match(rf"^(?:第{_CN_NUM}[篇卷部]|Part\s+[IVX\d]+\b)", txt, re.IGNORECASE)
        for _, txt in raw_lines
    )

    nodes: list[TocNode] = []
    for indent, text in raw_lines:
        normalized = _DOT_LEADER_RE.sub(" ", text).strip()
        m_num = re.match(r"^(.*?)\s+(@?)(\d{1,5})\s*$", normalized)
        if m_num:
            raw_title = m_num.group(1)
            is_abs = bool(m_num.group(2))
            page_val: int | None = int(m_num.group(3))
            if is_abs and page_val < 1:
                continue
            is_roman, roman_label = False, ""
        else:
            m_rom = re.match(r"^(.*?)\s+([ivxlcdm]{1,8})\s*$", normalized, re.IGNORECASE)
            rom_val = parse_roman(m_rom.group(2)) if m_rom else None
            if not m_rom or rom_val is None:
                raise ValueError(f"Invalid TOC line (missing page number): {text!r}")
            raw_title = m_rom.group(1)
            page_val = rom_val
            is_abs, is_roman, roman_label = False, True, m_rom.group(2).lower()

        title = _clean_title(raw_title)
        if not title:
            raise ValueError(f"Invalid TOC line (empty title): {text!r}")

        if has_explicit_indent:
            level = indent_tiers.index(indent) + 1
        else:
            level = detect_prefix_level(title, has_parts=has_parts) or 1

        nodes.append(
            TocNode(
                level=max(1, min(6, level)),
                title=title,
                book_page=page_val,
                pdf_page=page_val if (is_abs and page_val is not None) else 0,
                is_absolute=is_abs,
                is_roman=is_roman,
                roman_label=roman_label,
            )
        )

    return nodes
