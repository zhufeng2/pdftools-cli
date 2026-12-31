"""Unit tests for multi-anchor consensus offset voting, Roman resolution, and closed-loop verification."""
from __future__ import annotations

from pathlib import Path

import pymupdf

from core.models import LineBox, OffsetResult, TocNode
from core.offset_verifier import (
    apply_offset_to_nodes,
    auto_detect_offset,
    heading_match_score,
    resolve_roman_pages,
    verify_toc,
)


def _make_synthetic_digital_book(path: Path, *, offset: int = 8) -> Path:
    """Create a realistic digital PDF with cover, Preface (iv), 2-page TOC, and 6 chapters."""
    total_pages = offset + 65
    doc = pymupdf.open()
    for _ in range(total_pages):
        doc.new_page(width=595, height=842)

    # Cover + Preface on PDF page 4 (Roman iv -> roman_offset = 0)
    doc[0].insert_text((180, 300), "Optical Systems Engineering", fontsize=22)
    doc[3].insert_text((72, 120), "Preface", fontsize=20)
    doc[3].insert_text((72, 180), "This book introduces optical systems analysis and design.", fontsize=11)
    doc[3].insert_text((500, 790), "iv", fontsize=10)

    # TOC on PDF pages 6-7 (Roman vi, vii -> roman_offset = 0)
    toc_p6 = [
        (72, 110, "Contents", 20),
        (72, 170, "Preface", 11), (510, 170, "iv", 11),
        (72, 200, "1 Introduction", 12), (510, 200, "1", 12),
        (95, 225, "1.1 Scope and History", 11), (510, 225, "1", 11),
        (72, 255, "2 Two-Dimensional Fourier Analysis", 12), (510, 255, "10", 12),
        (95, 280, "2.1 Linear Shift-Invariant Systems", 11), (510, 280, "12", 11),
        (120, 305, "2.1.6 Some Frequently Used Functions and Some Useful Fourier", 11),
        (120, 323, "Transform Pairs", 11), (510, 323, "15", 11),
        (72, 355, "3 Scalar Diffraction Theory", 12), (510, 355, "25", 12),
        (500, 790, "vi", 10),
    ]
    for x, y, txt, sz in toc_p6:
        doc[5].insert_text((x, y), txt, fontsize=sz)

    toc_p7 = [
        (420, 60, "Contents", 10), (510, 60, "vii", 10),
        (72, 140, "4 Fresnel and Fraunhofer Diffraction", 12), (510, 140, "38", 12),
        (72, 170, "5 Wave-Optics Analysis of Lenses", 12), (510, 170, "50", 12),
        (72, 200, "6 Optical Holography and Imaging", 12), (510, 200, "60", 12),
    ]
    for x, y, txt, sz in toc_p7:
        doc[6].insert_text((x, y), txt, fontsize=sz)

    # Body chapters at pdf_page = book_page + offset
    chapters = [
        (1, "1 Introduction", "1.1 Scope and History"),
        (10, "2 Two-Dimensional Fourier Analysis", ""),
        (12, "2.1 Linear Shift-Invariant Systems", ""),
        (15, "2.1.6 Some Frequently Used Functions and Some Useful Fourier Transform Pairs", "Detailed discussion of rect, sinc, comb, and delta functions."),
        (25, "3 Scalar Diffraction Theory", ""),
        (38, "4 Fresnel and Fraunhofer Diffraction", ""),
        (50, "5 Wave-Optics Analysis of Lenses", ""),
        (60, "6 Optical Holography and Imaging", ""),
    ]
    for bp, heading, sub in chapters:
        p_idx = bp + offset - 1
        doc[p_idx].insert_text((72, 110), heading, fontsize=16)
        if sub:
            doc[p_idx].insert_text((72, 155), sub, fontsize=12)
        doc[p_idx].insert_text((510, 790), str(bp), fontsize=10)

    doc.save(str(path))
    doc.close()
    return path


def test_heading_match_score_en_and_cn() -> None:
    en_boxes = [
        LineBox("2 Analysis of Two-Dimensional Signals and Systems", 0.15, 0.12, 0.70, 0.03, page=20),
        LineBox("5", 0.88, 0.92, 0.02, 0.015, page=20),
    ]
    assert heading_match_score("2 Analysis of Two-Dimensional Signals and Systems", en_boxes, expected_book_page=5) >= 0.9

    cn_boxes = [
        LineBox("第1章 光学镜头优化设计概述", 0.18, 0.14, 0.60, 0.03, page=10),
        LineBox("1.1 引言", 0.18, 0.22, 0.20, 0.02, page=10),
    ]
    assert heading_match_score("第1章 光学镜头优化设计概述", cn_boxes, expected_book_page=1) >= 0.9
    assert heading_match_score("第5章 完全不相关的标题", cn_boxes, expected_book_page=200) < 0.3


def test_consensus_offset_voting_and_roman_resolution(tmp_path: Path) -> None:
    pdf_path = _make_synthetic_digital_book(tmp_path / "book.pdf", offset=8)
    nodes = [
        TocNode(level=1, title="Preface", book_page=4, is_roman=True, roman_label="iv"),
        TocNode(level=1, title="1 Introduction", book_page=1),
        TocNode(level=1, title="2 Two-Dimensional Fourier Analysis", book_page=10),
        TocNode(level=3, title="2.1.6 Some Frequently Used Functions and Some Useful Fourier Transform Pairs", book_page=15),
        TocNode(level=1, title="3 Scalar Diffraction Theory", book_page=25),
        TocNode(level=1, title="4 Fresnel and Fraunhofer Diffraction", book_page=38),
        TocNode(level=1, title="5 Wave-Optics Analysis of Lenses", book_page=50),
        TocNode(level=1, title="6 Optical Holography and Imaging", book_page=60),
    ]

    res = auto_detect_offset(pdf_path, nodes, toc_end=7, total_pages=73)
    assert res.offset == 8
    assert res.confidence == "high"
    assert res.votes[8] >= 2

    roman_start = resolve_roman_pages(pdf_path, nodes, toc_start=6, body_offset=res.offset, roman_anchors={6: 6, 7: 7})
    assert nodes[0].pdf_page == 4
    assert nodes[0].is_absolute is True
    assert roman_start == 1

    apply_offset_to_nodes(nodes, res.offset, total_pages=73)
    report = verify_toc(nodes, offset_result=res, total_pages=73)
    assert report.ok is True
    assert report.confidence == "high"
    assert report.hit_rate >= 0.7
    assert report.level_jumps_fixed == 1  # 1 -> 3 jump fixed to 2


def test_verify_toc_catches_ocr_digit_spike() -> None:
    nodes = [
        TocNode(level=1, title="1 Intro", book_page=1, pdf_page=11),
        TocNode(level=2, title="1.1 Spike", book_page=112, pdf_page=122),  # OCR spike!
        TocNode(level=2, title="1.2 Normal", book_page=5, pdf_page=15),
        TocNode(level=1, title="2 Next", book_page=10, pdf_page=20),
    ]
    off = OffsetResult(offset=10, votes={10: 3}, matched_anchors=[{"a": 1}] * 3, total_anchors=4, confidence="high")
    report = verify_toc(nodes, offset_result=off, total_pages=200)
    assert len(report.monotonicity_issues) == 1
    assert report.monotonicity_issues[0]["kind"] == "ocr_spike_high"
    assert report.monotonicity_issues[0]["index"] == 1


def test_heading_match_rejects_running_header_and_body_prose_bag_of_chars() -> None:
    """Running headers (y<0.075) without matching page num and scattered body prose must NOT pass 0.55."""
    # Dense unrelated numerical-analysis prose sharing many common single CJK characters across lines
    prose_page = [
        LineBox("第2章 方程组", 0.40, 0.04, 0.20, 0.015, page=22),  # running header
        LineBox("在数值计算中为使其有足够效用常需拆分各种求解步骤", 0.12, 0.18, 0.75, 0.02, page=22),
        LineBox("下面讨论不同矩阵算法的返回迭代过程及有效数字的表示", 0.12, 0.24, 0.75, 0.02, page=22),
        LineBox("对于机器处理浮点运算时产生的加法误差进行初步估计", 0.12, 0.30, 0.75, 0.02, page=22),
    ]
    # Wrong-page running header without matching expected_book_page -> capped below 0.55
    assert heading_match_score("第2章 方程组", prose_page, expected_book_page=60) < 0.55
    # Scattered CJK characters across unrelated prose must NOT score >= 0.55
    assert heading_match_score("2.2.2 使用 LU 分解回代", prose_page, expected_book_page=3) < 0.55
    assert heading_match_score("0.3.2 机器表示 0.3.3 浮点数加法", prose_page, expected_book_page=4) < 0.55

    # Genuine chapter heading in body zone (y=0.14) must still score high
    real_page = [
        LineBox("第2章 方程组", 0.40, 0.04, 0.20, 0.015, page=79),
        LineBox("2.2.2 使用 LU 分解回代", 0.12, 0.16, 0.45, 0.025, page=79),
        LineBox("60", 0.88, 0.04, 0.03, 0.015, page=79),
    ]
    assert heading_match_score("2.2.2 使用 LU 分解回代", real_page, expected_book_page=60) >= 0.90

    # Spaceless canonicalization + character n-grams: glued words, letter-spaced headings, and 1-2 OCR typos
    glued_body = [LineBox("1  T H E   W O R K   O F   T H E   L E N S   D E S I G N E R", 0.12, 0.16, 0.70, 0.025, page=21)]
    assert heading_match_score("Chapter1 TheWorkoftheLensDesigner", glued_body, expected_book_page=1) >= 0.90
    typo_body = [LineBox("1 Fundamentals of Optical Wavequides", 0.12, 0.16, 0.70, 0.025, page=17)]
    assert heading_match_score("Chapter1. Fundamentals of Optica1 Waveguides", typo_body, expected_book_page=1) >= 0.65

    # Roman chapter/part prefixes must preserve full numeral boundaries (longest-first, e.g. IV/IX/I)
    from core.offset_verifier import _extract_core_and_prefix

    assert _extract_core_and_prefix("Chapter IV Optics") == ("optics", "chapteriv")
    assert _extract_core_and_prefix("Chapter IX Waves") == ("waves", "chapterix")
    assert _extract_core_and_prefix("Part I Introduction") == ("introduction", "parti")
    assert _extract_core_and_prefix("ChapterI Vision") == ("vision", "chapteri")
    assert _extract_core_and_prefix("ChapterIV. Optics") == ("optics", "chapteriv")


def test_header_footer_offset_voting_and_short_circuit_pruning(tmp_path: Path) -> None:
    """Verifies header+footer integer diff voting ignores chapter/section numbers and short-circuits on 1 strong hit."""
    from core.offset_verifier import _extract_header_footer_integers

    hf_boxes = [
        LineBox("第3章 3.2 标量衍射理论", 0.15, 0.04, 0.50, 0.015, page=45),
        LineBox("35", 0.88, 0.92, 0.04, 0.015, page=45),
    ]
    assert _extract_header_footer_integers(hf_boxes, total_pages=200) == {35}

    # Build a 120-page PDF with consistent offset=12 printed in footers + chapter headings in top 30%
    pdf_path = tmp_path / "hf_book.pdf"
    doc = pymupdf.open()
    for p in range(1, 121):
        page = doc.new_page(width=595, height=842)
        if p >= 13:
            page.insert_text((80, 35), f"Chapter {1 + (p - 13) // 25}  Section 2.3", fontsize=9)
            page.insert_text((510, 790), str(p - 12), fontsize=10)
    doc[12].insert_text((72, 120), "1 Introduction", fontsize=16)
    doc[37].insert_text((72, 120), "2 Fourier Analysis", fontsize=16)
    doc[62].insert_text((72, 120), "3 Diffraction Theory", fontsize=16)
    doc[87].insert_text((72, 120), "4 Imaging Systems", fontsize=16)
    doc.save(str(pdf_path))
    doc.close()

    nodes = [
        TocNode(level=1, title="1 Introduction", book_page=1),
        TocNode(level=1, title="2 Fourier Analysis", book_page=26),
        TocNode(level=1, title="3 Diffraction Theory", book_page=51),
        TocNode(level=1, title="4 Imaging Systems", book_page=76),
    ]
    timings: dict[str, float] = {}
    res = auto_detect_offset(pdf_path, nodes, toc_end=8, total_pages=120, timings_out=timings)
    assert res.offset == 12
    assert res.confidence == "high"
    # High-vote (>=5) candidate short-circuits immediately on 1 strong hit (>=0.85)
    assert res.total_anchors == 1
    assert len(res.matched_anchors) == 1
    assert "offset_sample_ms" in timings and "offset_verify_ms" in timings
