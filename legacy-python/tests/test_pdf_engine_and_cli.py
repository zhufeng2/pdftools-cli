"""End-to-end tests for PDF engine, atomic/incremental writes, config security, LLM fallback, and CLI."""
from __future__ import annotations

import json
import os
import stat
from pathlib import Path
from typing import Sequence

import pymupdf
import pytest

from core.cli import main as cli_main
from core.config import get_zhipu_api_key, load_config, save_config
from core.models import LineBox, TocNode
from core.pdf_engine import detect_toc_pages, get_outline, write_bookmarks_and_labels
from core.service import PdfTocService
from tests.test_offset_and_verify import _make_synthetic_digital_book


class _FakeOcrBackend:
    name = "fake_ocr"

    def __init__(self, page_map: dict[int, list[LineBox]]) -> None:
        self._page_map = page_map
        self.calls: list[tuple[list[int], bool]] = []

    def is_available(self) -> bool:
        return True

    def ocr_pages(
        self,
        pdf_path: str | Path,
        pages: Sequence[int],
        *,
        fast: bool = False,
        languages: Sequence[str] | None = None,
        y_max: float | None = None,
    ) -> dict[int, list[LineBox]]:
        del pdf_path, languages
        self.calls.append((list(pages), fast))
        out: dict[int, list[LineBox]] = {}
        for p in pages:
            boxes = self._page_map.get(p, [])
            if y_max is not None and y_max < 0.999:
                boxes = [b for b in boxes if b.y <= y_max]
            out[p] = boxes
        return out


class _FakeLlmBackend:
    name = "fake_deepseek"

    def __init__(self, nodes: list[TocNode]) -> None:
        self._nodes = nodes
        self.called = False

    def is_available(self) -> bool:
        return True

    def refine_toc_lines(
        self,
        lines: Sequence[LineBox],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        del lines, total_pages, hint
        self.called = True
        return [
            TocNode(
                level=n.level,
                title=n.title,
                book_page=n.book_page,
                is_roman=n.is_roman,
                roman_label=n.roman_label,
            )
            for n in self._nodes
        ]

    def polish_toc_nodes(
        self,
        nodes: Sequence[TocNode],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        del total_pages, hint
        self.called = True
        return list(nodes)


def test_config_save_sets_0600_permissions(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    cfg_path = tmp_path / "cfg.json"
    save_config({"zhipu_api_key": "zhipu-test-123"}, path=cfg_path)
    mode = stat.S_IMODE(os.stat(cfg_path).st_mode)
    assert mode == 0o600
    assert load_config(cfg_path)["zhipu_api_key"] == "zhipu-test-123"
    for k in ("ZHIPU_API_KEY", "GLM_API_KEY", "BIGMODEL_API_KEY"):
        monkeypatch.delenv(k, raising=False)
    assert get_zhipu_api_key(cfg_path) == "zhipu-test-123"


def test_full_digital_cli_workflow_auto_outline_read_split_audit_apply(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    pdf_path = _make_synthetic_digital_book(tmp_path / "optics.pdf", offset=8)

    # 1. inspect --json
    rc = cli_main(["inspect", str(pdf_path), "--json"])
    assert rc == 0
    insp = json.loads(capsys.readouterr().out)
    assert insp["total_pages"] == 73
    assert insp["is_scanned"] is False
    assert insp["bookmark_count"] == 0

    # 2. auto --json (in-place write, no *_toc.pdf pollution!)
    rc = cli_main(["auto", str(pdf_path), "--json"])
    assert rc == 0
    auto_res = json.loads(capsys.readouterr().out)
    assert auto_res["status"] == "written"
    assert auto_res["toc_pages"] == [6, 7]
    assert auto_res["offset"]["offset"] == 8
    assert auto_res["verification"]["confidence"] == "high"
    assert auto_res["write"]["save_mode"] in ("incremental", "atomic_replace")
    assert auto_res["write"]["page_labels_written"] is True
    assert list(tmp_path.glob("*_toc.pdf")) == []

    # Verify page labels directly via PyMuPDF
    with pymupdf.open(str(pdf_path)) as doc:
        assert doc[8].get_label() == "1"  # 0-based index 8 == PDF page 9 == book page 1
        assert doc[3].get_label() == "iv"

    # 3. outline --max-level 3 --json (confirm wrapped 2.1.6 merged intact)
    rc = cli_main(["outline", str(pdf_path), "--max-level", "3", "--json"])
    assert rc == 0
    out_res = json.loads(capsys.readouterr().out)
    sec_216 = next(e for e in out_res["entries"] if e["title"].startswith("2.1.6"))
    assert sec_216["title"] == "2.1.6 Some Frequently Used Functions and Some Useful Fourier Transform Pairs"
    assert sec_216["pdf_page"] == 23  # book page 15 + offset 8

    # 4. read --section "2.1.6" --max-pages 2 --json
    rc = cli_main(["read", str(pdf_path), "--section", "2.1.6", "--max-pages", "2", "--json"])
    assert rc == 0
    read_res = json.loads(capsys.readouterr().out)
    assert read_res["pages_read"] == [23, 24]
    assert "rect, sinc, comb" in read_res["pages"][0]["text"]

    # 5. split -L 1 -d chapters --json
    chap_dir = tmp_path / "chapters"
    rc = cli_main(["split", str(pdf_path), "-L", "1", "-d", str(chap_dir), "--json"])
    assert rc == 0
    split_res = json.loads(capsys.readouterr().out)
    assert split_res["chapters_created"] == 7  # Preface + 6 chapters
    ch2 = next(f for f in split_res["files"] if f["title"].startswith("2 "))
    assert ch2["sub_bookmarks"] >= 3  # Chapter 2 + 2.1 + 2.1.6
    # Verify sub-bookmarks shifted properly inside split chapter 2 PDF
    sub_nodes, _ = get_outline(ch2["path"])
    assert sub_nodes[0].pdf_page == 1
    assert any(n.title.startswith("2.1.6") and n.pdf_page == 6 for n in sub_nodes)

    # 6. audit --json
    rc = cli_main(["audit", str(pdf_path), "--json"])
    assert rc == 0
    aud = json.loads(capsys.readouterr().out)
    assert aud["healthy"] is True

    # 7. apply --toc-file --output explicit copy
    toc_file = tmp_path / "custom.txt"
    toc_file.write_text("Cover @1\n1 Start 1\n  1.1 Sub 2\n", encoding="utf-8")
    out_copy = tmp_path / "custom_out.pdf"
    rc = cli_main(["apply", str(pdf_path), "--toc-file", str(toc_file), "--offset", "8", "-o", str(out_copy), "--json"])
    assert rc == 0
    app_res = json.loads(capsys.readouterr().out)
    assert app_res["write"]["save_mode"] == "explicit_output"
    assert out_copy.is_file()


def test_atomic_replace_fallback_when_incremental_save_unavailable(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pdf_path = _make_synthetic_digital_book(tmp_path / "fallback.pdf", offset=8)
    monkeypatch.setattr(pymupdf.Document, "can_save_incrementally", lambda self: False)

    nodes = [TocNode(level=1, title="1 Introduction", book_page=1, pdf_page=9)]
    info = write_bookmarks_and_labels(pdf_path, nodes, offset=8)
    assert info["save_mode"] == "atomic_replace"
    # No leftover hidden temp files
    assert [p.name for p in tmp_path.iterdir()] == ["fallback.pdf"]
    out, _ = get_outline(pdf_path)
    assert len(out) == 1 and out[0].title == "1 Introduction"


def test_scanned_pdf_pipeline_with_mock_ocr_and_llm_fallback(tmp_path: Path) -> None:
    """Tests scanned PDF detection + OCR + consensus voting + LLM fallback path without external network."""
    # Create an image-only (blank text) 30-page PDF
    pdf_path = tmp_path / "scanned.pdf"
    doc = pymupdf.open()
    for _ in range(30):
        doc.new_page(width=595, height=842)
    doc.save(str(pdf_path))
    doc.close()

    # Fake OCR boxes for TOC (pages 3-4) and body chapters (offset = 5)
    page_map: dict[int, list[LineBox]] = {
        3: [
            LineBox("Contents", 0.2, 0.15, 0.2, 0.03, page=3),
            LineBox("1 Fundamentals . . . . 1", 0.15, 0.30, 0.72, 0.015, page=3),
            LineBox("2 Fourier Optics . . . . 5", 0.15, 0.35, 0.72, 0.015, page=3),
            LineBox("3 Diffraction . . . . 10", 0.15, 0.40, 0.72, 0.015, page=3),
            LineBox("4 Imaging Systems . . . . 15", 0.15, 0.45, 0.72, 0.015, page=3),
        ],
        4: [
            LineBox("5 Holography . . . . 20", 0.15, 0.25, 0.72, 0.015, page=4),
            LineBox("6 Conclusion . . . . 23", 0.15, 0.30, 0.72, 0.015, page=4),
        ],
        6: [LineBox("1 Fundamentals", 0.15, 0.12, 0.5, 0.03, page=6)],
        10: [LineBox("2 Fourier Optics", 0.15, 0.12, 0.5, 0.03, page=10)],
        15: [LineBox("3 Diffraction", 0.15, 0.12, 0.5, 0.03, page=15)],
        20: [LineBox("4 Imaging Systems", 0.15, 0.12, 0.5, 0.03, page=20)],
        25: [LineBox("5 Holography", 0.15, 0.12, 0.5, 0.03, page=25)],
        28: [LineBox("6 Conclusion", 0.15, 0.12, 0.5, 0.03, page=28)],
    }
    fake_ocr = _FakeOcrBackend(page_map)
    fake_llm = _FakeLlmBackend(
        [
            TocNode(level=1, title="1 Fundamentals", book_page=1),
            TocNode(level=1, title="2 Fourier Optics", book_page=5),
            TocNode(level=1, title="3 Diffraction", book_page=10),
            TocNode(level=1, title="4 Imaging Systems", book_page=15),
        ]
    )

    svc = PdfTocService(ocr_backend=fake_ocr, llm_backend=fake_llm)
    res = svc.auto(pdf_path, llm_mode="auto")
    assert res["status"] == "written"
    assert res["toc_pages"] == [3, 4]
    assert res["offset"]["offset"] == 5
    assert res["verification"]["confidence"] == "high"
    assert res["llm_used"] is False  # high confidence -> no LLM wasted!

    # Explicit --llm always invokes LLM backend
    res_llm = svc.auto(pdf_path, llm_mode="always", dry_run=True)
    assert res_llm["llm_used"] is True
    assert fake_llm.called is True


def test_detect_toc_pages_native(tmp_path: Path) -> None:
    pdf_path = _make_synthetic_digital_book(tmp_path / "det.pdf", offset=8)
    det = detect_toc_pages(pdf_path)
    assert det["found"] is True
    assert det["start_page"] == 6
    assert det["end_page"] == 7
    assert det["is_scanned"] is False


def test_detect_toc_pages_scanned_early_stop_and_page_cache(tmp_path: Path) -> None:
    """Verifies SEARCHING->IN_TOC->DONE breaks after 2 non-TOC pages without scanning all 25 pages."""
    from core.pdf_engine import PageOcrCache

    pdf_path = tmp_path / "scanned_early.pdf"
    doc = pymupdf.open()
    for _ in range(30):
        doc.new_page(width=595, height=842)
    doc.save(str(pdf_path))
    doc.close()

    probed_seen: list[int] = []

    class _RoiProbeOcr:
        name = "roi_probe_mock"

        def is_available(self) -> bool:
            return True

        def ocr_pages(self, pdf_path, pages, *, fast=False, languages=None, y_max=None, rois=None):  # noqa: ANN001, ANN202
            del pdf_path, fast, languages, y_max, rois
            out: dict[int, list[LineBox]] = {}
            for p in pages:
                probed_seen.append(p)
                if p in (5, 6):
                    # Right-strip monotonic page numbers
                    out[p] = [
                        LineBox("1", 0.88, 0.20, 0.03, 0.015, page=p),
                        LineBox("12", 0.88, 0.35, 0.03, 0.015, page=p),
                        LineBox("25", 0.88, 0.50, 0.03, 0.015, page=p),
                        LineBox("40", 0.88, 0.65, 0.03, 0.015, page=p),
                    ]
                else:
                    out[p] = []
            return out

    cache = PageOcrCache()
    det = detect_toc_pages(pdf_path, ocr_backend=_RoiProbeOcr(), page_cache=cache)
    assert det["found"] is True
    assert (det["start_page"], det["end_page"]) == (5, 6)
    # Stopped cleanly at page 8 (2 consecutive misses: 7, 8) instead of blind-scanning 25 pages
    assert max(probed_seen) <= 12
    assert cache.ocr_page_ops > 0

    # Partial ROI close to 1.0 must never alias full-page cache key
    cache.put(20, [LineBox("partial", 0.1, 0.1, 0.2, 0.02, page=20)], accurate=True, rois=((0.0, 0.0, 1.0, 0.9996),))
    assert cache.get(20, accurate=True) is None
    assert cache.get(20, accurate=True, rois=((0.0, 0.0, 1.0, 0.9996),)) is not None

    # ocr_only=True must bypass native-text cache entries while reusing genuine OCR cache entries
    cache.put(21, [LineBox("native_corrupt", 0.1, 0.1, 0.2, 0.02, page=21)], accurate=True, from_ocr=False)
    assert cache.get(21, accurate=True, ocr_only=False) is not None
    assert cache.get(21, accurate=True, ocr_only=True) is None
    cache.put(22, [LineBox("ocr_clean", 0.1, 0.1, 0.2, 0.02, page=22)], accurate=True, from_ocr=True)
    assert cache.get(22, accurate=True, ocr_only=True) is not None

    # Corrupted / encrypted hidden text layers must fall back to OCR while preserving clean scientific PDFs
    from core.pdf_engine import _is_corrupted_text_layer, _score_toc_page

    assert _is_corrupted_text_layer("\ue5ce祸旋光束\ue5d2传输特性\ue5ce研究\ue5e5") is True
    assert _is_corrupted_text_layer("量子理论认为\x04光是一群\x04光子组成的\x04基本\x04粒子") is True
    # Isolated LaTeX bullet / math delimiter control glyph in a long clean page must NOT trigger false positive
    assert _is_corrupted_text_layer(("Clean scientific paragraph with normal equations and text. " * 25) + "\x02\x12") is False
    assert _is_corrupted_text_layer("Normal\u200b\u200c\u200d\u200b\u200b\u200c\u200d\u200b\u200b\u200c\u200dtext") is True
    assert _is_corrupted_text_layer("$%&*+@#$^~`|\\<>{}[]#$%&*+@#$^~`|\\<>{}[]#$%&*+@#$^~`|\\<>{}[]abc123") is True
    assert _is_corrupted_text_layer("1 Signals and Ampli\ufb01ers with clean digital text") is False
    assert _is_corrupted_text_layer("Schrödinger & Poincaré wave equation: ∫ ψ*(x) ∂²ψ/∂x² dx = λ∑αᵢ") is False

    # Banner anywhere on the page (e.g. y=0.55) must still be recognized without y-coordinate clipping
    low_banner_boxes = [
        LineBox("Table of Contents", 0.30, 0.55, 0.40, 0.04, page=3),
        LineBox("1 Intro", 0.12, 0.65, 0.30, 0.02, page=3),
        LineBox("{1}", 0.85, 0.65, 0.05, 0.02, page=3),
    ]
    sc_low = _score_toc_page(low_banner_boxes, total_pages=100)
    assert sc_low["has_heading"] is True
    assert sc_low["is_toc"] is True

    # Non-TOC list pages (List of Figures / 插图目录) must be rejected
    lof_boxes = [
        LineBox("List of Figures", 0.30, 0.15, 0.40, 0.04, page=4),
        LineBox("Fig 1.1 Beam profile .... 5", 0.12, 0.25, 0.76, 0.02, page=4),
        LineBox("Fig 1.2 Lens .... 12", 0.12, 0.30, 0.76, 0.02, page=4),
        LineBox("Fig 2.1 Grating .... 25", 0.12, 0.35, 0.76, 0.02, page=4),
        LineBox("Fig 2.2 Mirror .... 38", 0.12, 0.40, 0.76, 0.02, page=4),
    ]
    sc_lof = _score_toc_page(lof_boxes, total_pages=100)
    assert sc_lof["is_non_toc_list"] is True
    assert sc_lof["is_toc"] is False


def test_out_of_range_aborts_by_default_and_writes_with_force(tmp_path: Path) -> None:
    """Out-of-range bookmarks abort safely by default, but succeed with clamped pages when --force is passed."""
    pdf_path = _make_synthetic_digital_book(tmp_path / "oor_book.pdf", offset=8)
    # Use a manual oversized offset (50) so late entries exceed 73 pages
    svc = PdfTocService()
    res_abort = svc.auto(pdf_path, offset=50, dry_run=False, force=False, llm_mode="off")
    assert res_abort["status"] == "aborted_out_of_range"
    assert res_abort["verification"]["out_of_range_issues"]
    assert res_abort["write"] is None

    out_copy = tmp_path / "oor_forced.pdf"
    res_force = svc.auto(pdf_path, offset=50, output_path=out_copy, dry_run=False, force=True, llm_mode="off")
    assert res_force["status"] == "written"
    assert res_force["write"] is not None
    assert any("clamped" in w for w in res_force["verification"]["warnings"])
    out_nodes, total_p = get_outline(out_copy)
    assert out_nodes and all(1 <= n.pdf_page <= total_p for n in out_nodes)


def test_extract_native_page_lines_preserves_split_space_spans() -> None:
    """PyMuPDF 2.x emits space-only spans between words; native extraction must preserve word spaces."""
    from core.pdf_engine import extract_native_page_lines

    class _FakePage:
        rect = pymupdf.Rect(0.0, 0.0, 432.0, 648.0)
        rotation = 0
        derotation_matrix = pymupdf.Matrix(1, 1)
        rotation_matrix = pymupdf.Matrix(1, 1)

        def get_text(self, mode: str, clip=None) -> dict:
            assert mode == "dict"
            del clip
            return {
                "blocks": [
                    {
                        "type": 0,
                        "lines": [
                            {
                                "spans": [
                                    {"text": "Preface", "bbox": (101.2, 80.0, 132.5, 90.0), "size": 10.0},
                                    {"text": " ", "bbox": (132.5, 80.0, 135.8, 90.0), "size": 10.0},
                                    {"text": "to", "bbox": (135.8, 80.0, 144.6, 90.0), "size": 10.0},
                                    {"text": " ", "bbox": (144.6, 80.0, 148.0, 90.0), "size": 10.0},
                                    {"text": "the", "bbox": (148.0, 80.0, 161.2, 90.0), "size": 10.0},
                                    {"text": " ", "bbox": (161.2, 80.0, 164.5, 90.0), "size": 10.0},
                                    {"text": "Edition", "bbox": (164.5, 80.0, 196.0, 90.0), "size": 10.0},
                                    {"text": "ix", "bbox": (364.5, 80.0, 372.2, 90.0), "size": 10.0},
                                ]
                            },
                            {
                                "spans": [
                                    {"text": "1.", "bbox": (50.0, 100.0, 58.0, 110.0), "size": 10.0},
                                    {"text": "1", "bbox": (58.2, 100.0, 64.0, 110.0), "size": 10.0},
                                    {"text": "Optics", "bbox": (68.0, 100.0, 100.0, 110.0), "size": 10.0},
                                    {"text": "Basics", "bbox": (103.5, 100.0, 135.0, 110.0), "size": 10.0},
                                ]
                            },
                            {
                                "spans": [
                                    {"text": "第", "bbox": (50.0, 120.0, 62.0, 132.0), "size": 12.0},
                                    {"text": "一", "bbox": (63.5, 120.0, 75.5, 132.0), "size": 12.0},
                                    {"text": "章", "bbox": (77.0, 120.0, 89.0, 132.0), "size": 12.0},
                                ]
                            },
                        ],
                    }
                ]
            }

    class _FakeDoc:
        def __len__(self) -> int:
            return 1

        def __getitem__(self, idx: int) -> _FakePage:
            assert idx == 0
            return _FakePage()

    boxes = extract_native_page_lines(_FakeDoc(), [1])[1]  # type: ignore[arg-type]
    texts = [b.text for b in boxes]
    assert texts == ["Preface to the Edition", "ix", "1.1 Optics Basics", "第一章"]
