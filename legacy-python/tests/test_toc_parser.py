"""Unit tests for 2D geometric TOC parser, wrapped titles, two-column layouts, and text formatting."""
from __future__ import annotations

import pytest

from core.models import LineBox
from core.toc_parser import (
    compute_page_spans,
    detect_prefix_level,
    format_toc_text,
    normalize_toc_levels,
    parse_roman,
    parse_toc_boxes,
    parse_toc_text,
)


def _box(text: str, x: float, y: float, w: float = 0.4, h: float = 0.015, page: int = 7) -> LineBox:
    return LineBox(text=text, x=x, y=y, w=w, h=h, page=page, confidence=0.99)


def test_parse_roman_valid_and_invalid() -> None:
    from core.toc_parser import is_toc_header

    assert is_toc_header("C O N T E N T S")
    assert is_toc_header("T A B L E  O F  C O N T E N T S")
    assert is_toc_header("TableofContents")
    assert is_toc_header("目 录")
    assert parse_roman("iv") == 4
    assert parse_roman("VI") == 6
    assert parse_roman("xiv") == 14
    assert parse_roman("xlii") == 42
    assert parse_roman("") is None
    assert parse_roman("civil") is None
    assert parse_roman("123") is None
    assert parse_roman("xc") is None  # > default max_value=80


def test_year_range_not_misclassified_as_subsection() -> None:
    assert detect_prefix_level("2020-2025 光学产业规划") is None
    assert detect_prefix_level("1998-2004 Review") is None
    assert detect_prefix_level("1-1 绪论") == 2
    assert detect_prefix_level("2.1.6 Some Frequently Used Functions") == 3
    assert detect_prefix_level("A Delta Functions") == 1
    assert detect_prefix_level("C.2 Examples of Simple Polarization") == 2
    assert detect_prefix_level("第1章 光学镜头优化设计概述") == 1
    assert detect_prefix_level("第2节 数学原理") == 2


def test_goodman_layout_wrapped_2_1_6_roman_and_headers() -> None:
    """Reproduces Goodman TOC page 7 & 8 geometry (Contents banner, Roman iv/vi, wrapped 2.1.6, running header)."""
    p7 = [
        _box("Contents", 0.19, 0.16, 0.22, 0.04, page=7),
        _box("Preface", 0.18, 0.47, 0.08, 0.014, page=7),
        _box("iv", 0.86, 0.47, 0.02, 0.014, page=7),
        _box("1", 0.15, 0.52, 0.02, 0.016, page=7),
        _box("Introduction . . . . . . . . . .", 0.19, 0.52, 0.60, 0.016, page=7),
        _box("1", 0.86, 0.52, 0.02, 0.016, page=7),
        _box("1.1", 0.19, 0.55, 0.03, 0.014, page=7),
        _box("Optics, Information, and Communication", 0.24, 0.55, 0.45, 0.014, page=7),
        _box("1", 0.86, 0.55, 0.02, 0.014, page=7),
        _box("2", 0.15, 0.61, 0.02, 0.016, page=7),
        _box("Analysis of Two-Dimensional Signals and Systems", 0.19, 0.61, 0.55, 0.016, page=7),
        _box("5", 0.86, 0.61, 0.02, 0.016, page=7),
        _box("2.1", 0.19, 0.64, 0.03, 0.014, page=7),
        _box("Fourier Analysis in Two Dimensions", 0.24, 0.64, 0.42, 0.014, page=7),
        _box("6", 0.86, 0.64, 0.02, 0.014, page=7),
        _box("2.1.6", 0.24, 0.74, 0.05, 0.014, page=7),
        _box("Some Frequently Used Functions and Some Useful Fourier", 0.30, 0.74, 0.50, 0.014, page=7),
        _box("Transform Pairs . . . . . . . . . .", 0.30, 0.76, 0.48, 0.014, page=7),
        _box("14", 0.85, 0.76, 0.03, 0.014, page=7),
        _box("vi", 0.08, 0.91, 0.02, 0.014, page=7),  # bottom-left footer noise
    ]
    p8 = [
        _box("Contents", 0.72, 0.085, 0.08, 0.014, page=8),  # running header
        _box("vii", 0.87, 0.085, 0.03, 0.014, page=8),  # running header page
        _box("A", 0.15, 0.40, 0.02, 0.016, page=8),
        _box("Delta Functions and Fourier Transform Theorems", 0.19, 0.40, 0.55, 0.016, page=8),
        _box("487", 0.85, 0.40, 0.03, 0.016, page=8),
        _box("A.1", 0.19, 0.43, 0.04, 0.014, page=8),
        _box("Delta Functions", 0.24, 0.43, 0.35, 0.014, page=8),
        _box("487", 0.85, 0.43, 0.03, 0.014, page=8),
        _box("Bibliography", 0.18, 0.50, 0.20, 0.015, page=8),
        _box("517", 0.85, 0.50, 0.03, 0.015, page=8),
    ]

    nodes = parse_toc_boxes({7: p7, 8: p8})
    titles = [n.title for n in nodes]
    assert not any("Contents" in t for t in titles)
    assert not any(t == "vi" for t in titles)

    assert nodes[0].title == "Preface"
    assert nodes[0].is_roman is True
    assert nodes[0].roman_label == "iv"
    assert nodes[0].book_page == 4
    assert nodes[0].level == 1

    sec_216 = next(n for n in nodes if n.title.startswith("2.1.6"))
    assert sec_216.title == "2.1.6 Some Frequently Used Functions and Some Useful Fourier Transform Pairs"
    assert sec_216.book_page == 14
    assert sec_216.level == 3

    app_a = next(n for n in nodes if n.title.startswith("A "))
    app_a1 = next(n for n in nodes if n.title.startswith("A.1 "))
    assert app_a.level == 1 and app_a.book_page == 487
    assert app_a1.level == 2 and app_a1.book_page == 487


def test_mao_two_column_chinese_toc_and_3line_wrap() -> None:
    """Reproduces Mao two-column Chinese TOC (unnumbered 前言, 2-line & 3-line wrapped titles, right column)."""
    p8 = [
        _box("目 录", 0.44, 0.12, 0.12, 0.03, page=8),
        # Left column (x in 0.10..0.47)
        _box("前言", 0.10, 0.20, 0.06, 0.015, page=8),  # unnumbered; must NOT merge into 第1章
        _box("第1章 光学镜头优化设计概述", 0.10, 0.23, 0.28, 0.015, page=8),
        _box("1", 0.45, 0.23, 0.02, 0.015, page=8),
        _box("1.1 引言 ……", 0.12, 0.26, 0.28, 0.014, page=8),
        _box("1", 0.45, 0.26, 0.02, 0.014, page=8),
        _box("1.2 光学镜头设计中常用优化方法的", 0.12, 0.29, 0.30, 0.014, page=8),
        _box("数学原理 …… 3", 0.15, 0.31, 0.32, 0.014, page=8),
        _box("1.2.1 适应法 …… 3", 0.14, 0.34, 0.33, 0.014, page=8),
        _box("第2章 简单镜头设计实例 …… 8", 0.10, 0.38, 0.37, 0.015, page=8),
        # Right column (x in 0.53..0.90)
        _box("5.3 孔径角大于 62°、后工作距大于", 0.55, 0.23, 0.30, 0.014, page=8),
        _box("22mm 的非球面聚光镜优化", 0.58, 0.25, 0.26, 0.014, page=8),
        _box("设计 …… 312", 0.58, 0.27, 0.31, 0.014, page=8),
        _box("5.4 变焦镜头设计 …… 324", 0.55, 0.31, 0.34, 0.014, page=8),
        _box("附录 …… 359", 0.53, 0.35, 0.36, 0.015, page=8),
        _box("附录A 符号表 …… 359", 0.55, 0.38, 0.34, 0.014, page=8),
        _box("参考文献 …… 379", 0.53, 0.42, 0.36, 0.015, page=8),
    ]

    nodes = parse_toc_boxes({8: p8})
    # Reading order: left column before right column
    assert nodes[0].title == "第1章 光学镜头优化设计概述"
    assert nodes[0].level == 1 and nodes[0].book_page == 1

    sec_12 = next(n for n in nodes if n.title.startswith("1.2 "))
    assert sec_12.title == "1.2 光学镜头设计中常用优化方法的数学原理"
    assert sec_12.level == 2 and sec_12.book_page == 3

    sec_53 = next(n for n in nodes if n.title.startswith("5.3 "))
    assert sec_53.title == "5.3 孔径角大于 62°、后工作距大于 22mm 的非球面聚光镜优化设计"
    assert sec_53.level == 2 and sec_53.book_page == 312

    app_a = next(n for n in nodes if n.title.startswith("附录A"))
    assert app_a.level == 2 and app_a.book_page == 359
    assert nodes[-1].title == "参考文献" and nodes[-1].book_page == 379


def test_editable_toc_text_roundtrip_and_absolute_pages() -> None:
    text = """
    # comment line
    Preface @5
    1 Introduction 1
      1.1 Background 1
        1.1.1 Details 3
    2 Methods 10
    """
    nodes = parse_toc_text(text)
    assert len(nodes) == 5
    assert nodes[0].is_absolute is True and nodes[0].pdf_page == 5
    assert nodes[1].level == 1 and nodes[1].book_page == 1
    assert nodes[2].level == 2 and nodes[2].book_page == 1
    assert nodes[3].level == 3 and nodes[3].book_page == 3
    assert nodes[4].level == 1 and nodes[4].book_page == 10

    formatted = format_toc_text(nodes)
    assert "Preface @5" in formatted
    assert "    1.1.1 Details 3" in formatted

    with pytest.raises(ValueError):
        parse_toc_text("Broken line without page number")


def test_normalize_levels_and_compute_spans() -> None:
    nodes = parse_toc_text("  1.1 Start 1\n      1.1.1.1 Deep 2\n2 Next 10\n")
    nodes[0].level = 2
    nodes[1].level = 5
    nodes[2].level = 1
    for n in nodes:
        n.pdf_page = (n.book_page or 1) + 5

    fixes = normalize_toc_levels(nodes)
    assert fixes == 2
    assert [n.level for n in nodes] == [1, 2, 1]

    compute_page_spans(nodes, total_pages=30)
    assert (nodes[0].pdf_page, nodes[0].pdf_end) == (6, 14)
    assert (nodes[1].pdf_page, nodes[1].pdf_end) == (7, 14)
    assert (nodes[2].pdf_page, nodes[2].pdf_end) == (15, 30)


def test_real_ocr_missing_thin_digit_one_and_short_two_column_tail_page() -> None:
    """Covers real Vision OCR edge cases: missed thin '1' on Ch1/1.1, y=0.882 page num, and short 2-col p9."""
    p8 = [
        _box("目", 0.425, 0.138, 0.03, 0.025, page=8),
        _box("录", 0.547, 0.137, 0.04, 0.025, page=8),
        _box("前言", 0.079, 0.205, 0.04, 0.015, page=8),
        _box("第1章", 0.079, 0.224, 0.063, 0.015, page=8),
        _box("光学镜头优化设计概述", 0.160, 0.224, 0.216, 0.015, page=8),
        _box("1.1引言⋯", 0.096, 0.244, 0.112, 0.012, page=8),
        _box("1.2 光学镜头设计中常用优化方法", 0.094, 0.263, 0.304, 0.013, page=8),
        _box("数学原理", 0.140, 0.280, 0.077, 0.015, page=8),
        _box("3", 0.470, 0.282, 0.014, 0.009, page=8),
        _box("1.2.1 适应法", 0.112, 0.299, 0.120, 0.015, page=8),
        _box("•3", 0.457, 0.299, 0.027, 0.010, page=8),
        _box("3.1", 0.092, 0.881, 0.031, 0.012, page=8),
        _box("三片摄影物镜优化设计", 0.138, 0.881, 0.203, 0.013, page=8),
        _box("•74", 0.446, 0.881, 0.035, 0.010, page=8),
        # Right column on page 8 including y=0.882 page number '324'
        _box("3.2", 0.543, 0.315, 0.028, 0.010, page=8),
        _box("三片数码相机物镜的优化设计", 0.586, 0.314, 0.241, 0.013, page=8),
        _box("128", 0.899, 0.315, 0.031, 0.010, page=8),
        _box("第5章", 0.523, 0.730, 0.066, 0.015, page=8),
        _box("非球面镜头设计实例•", 0.608, 0.731, 0.206, 0.015, page=8),
        _box("305", 0.897, 0.733, 0.033, 0.012, page=8),
        _box("5.4", 0.540, 0.863, 0.029, 0.010, page=8),
        _box("非球面光电转换耦合镜头优化", 0.586, 0.862, 0.239, 0.016, page=8),
        _box("设计", 0.586, 0.881, 0.038, 0.013, page=8),
        _box("324", 0.897, 0.882, 0.033, 0.012, page=8),
    ]
    p9 = [
        _box("月", 0.470, 0.065, 0.016, 0.012, page=9),
        _box("录", 0.532, 0.064, 0.024, 0.015, page=9),
        _box("VII", 0.888, 0.068, 0.027, 0.013, page=9),
        _box("5.5 总长短的非球面广角物镜优化", 0.098, 0.095, 0.290, 0.019, page=9),
        _box("设计⋯•", 0.144, 0.118, 0.068, 0.013, page=9),
        _box("331", 0.451, 0.119, 0.037, 0.010, page=9),
        _box("附录", 0.083, 0.154, 0.042, 0.015, page=9),
        _box("• 359", 0.444, 0.158, 0.044, 0.010, page=9),
        _box("附录A 初级像差系数⋯", 0.101, 0.174, 0.201, 0.015, page=9),
        _box("⋯・359", 0.433, 0.177, 0.055, 0.009, page=9),
        _box("附录C 薄透镜初级像差系数 PW", 0.547, 0.100, 0.289, 0.015, page=9),
        _box("•361", 0.888, 0.122, 0.046, 0.010, page=9),
        _box("附录E 双胶薄透镜表.364", 0.547, 0.157, 0.387, 0.020, page=9),
    ]

    nodes = parse_toc_boxes({8: p8, 9: p9})
    assert nodes[0].title == "第1章 光学镜头优化设计概述" and nodes[0].level == 1 and nodes[0].book_page == 1
    assert nodes[1].title == "1.1引言" and nodes[1].level == 2 and nodes[1].book_page == 1
    assert nodes[2].title.startswith("1.2 ") and nodes[2].level == 2 and nodes[2].book_page == 3
    assert nodes[3].title.startswith("1.2.1 ") and nodes[3].level == 3 and nodes[3].book_page == 3
    assert any(n.title.startswith("5.4 ") and n.book_page == 324 and n.level == 2 for n in nodes)
    assert any(n.title.startswith("5.5 ") and n.book_page == 331 and n.level == 2 for n in nodes)
    assert any(n.title == "附录" and n.book_page == 359 and n.level == 1 for n in nodes)
    assert any(n.title.startswith("附录C ") and n.book_page == 361 and n.level == 2 for n in nodes)
    assert any(n.title.startswith("附录E ") and n.book_page == 364 and n.level == 2 for n in nodes)
