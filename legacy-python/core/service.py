"""Stateless PdfTocService layer shared by CLI and future Web/FastAPI adapters."""
from __future__ import annotations

import math
import re
import time
from pathlib import Path
from typing import Any, Callable, Sequence

import pymupdf

from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.glm_llm import TokenBudgetExceededError
from core.backends.registry import get_default_ocr_backend, get_llm_backend
from core.config import get_default_llm_mode
from core.models import LineBox, OffsetResult, TocNode, VerifyReport
from core.offset_verifier import (
    apply_offset_to_nodes,
    auto_detect_offset,
    resolve_roman_pages,
    verify_toc,
)
from core.pdf_engine import (
    PageOcrCache,
    audit_pdf,
    detect_toc_pages,
    extract_roman_anchors_from_boxes,
    get_outline,
    get_pages_lines,
    has_native_text_layer,
    read_section_text,
    split_pdf_by_level,
    write_bookmarks_and_labels,
)
from core.toc_parser import (
    build_compact_toc_lines,
    compute_page_spans,
    format_toc_text,
    normalize_toc_levels,
    parse_toc_boxes,
    parse_toc_text,
)

_TRAILING_BARE_PAGE_RE = re.compile(r"\s(\d{2,4})$")


def _structural_red_flags(
    nodes: Sequence[TocNode],
    report: VerifyReport,
    total_pages: int,
) -> list[str]:
    """Detect genuine structural layout failure (requires full LLM refine)."""
    flags: list[str] = []
    if report.confidence == "low":
        flags.append("low_confidence")
    if len(report.monotonicity_issues) >= 2 or report.out_of_range_issues:
        flags.append("page_order_or_bounds")
    if report.level_jumps_fixed >= 5 and (
        report.confidence != "high" or (nodes and report.level_jumps_fixed / len(nodes) >= 0.08)
    ):
        flags.append(f"level_jumps={report.level_jumps_fixed}")
    if nodes:
        max_pdf = max((n.pdf_page for n in nodes if n.pdf_page > 0), default=0)
        if total_pages >= 80 and max_pdf < int(total_pages * 0.65):
            flags.append(f"coverage_cliff={max_pdf}/{total_pages}")
    return flags


def _resolve_pdf_path(pdf_path: str | Path) -> Path:
    """Resolve a PDF file path, handling zotero:<key|query>, ~, single-PDF folders, and soft-wrapped paths."""
    raw = str(pdf_path).strip()
    if not raw:
        raise ValueError("PDF path must not be empty")
    if raw.lower().startswith("zotero:"):
        from core.zotero import resolve_zotero_pdf

        return resolve_zotero_pdf(raw[len("zotero:") :])

    p = Path(raw).expanduser()
    if not p.exists() and ("\n" in raw or "\r" in raw):
        parts = [line.strip() for line in raw.splitlines() if line.strip()]
        for joined in ("".join(parts), " ".join(parts)):
            cand = Path(joined).expanduser()
            if cand.exists():
                p = cand
                break
    if p.is_dir():
        pdfs = sorted(f for f in p.iterdir() if f.is_file() and f.suffix.lower() == ".pdf")
        if len(pdfs) == 1:
            return pdfs[0].resolve()
        raise FileNotFoundError(f"Expected a single PDF in directory {p}, found {len(pdfs)}")
    p = p.resolve()
    if not p.is_file():
        raise FileNotFoundError(f"PDF file not found: {p}")
    return p


class PdfTocService:
    """Stateless orchestrator for PDF TOC extraction, verification, writing, reading, and splitting."""

    def __init__(
        self,
        *,
        ocr_backend: OcrBackend | None = None,
        llm_backend: LlmFallbackBackend | None = None,
    ) -> None:
        self._ocr_backend = ocr_backend
        self._llm_backend = llm_backend

    def _get_ocr(self, *, preferred: str | None = None) -> OcrBackend:
        if self._ocr_backend is not None and preferred is None:
            return self._ocr_backend
        if preferred is None:
            self._ocr_backend = get_default_ocr_backend()
            return self._ocr_backend
        return get_default_ocr_backend(preferred=preferred)

    def _get_llm(
        self,
        *,
        provider: str | None = None,
        model: str | None = None,
        fallback_model: str | None = None,
        max_input_tokens: int | None = None,
        confirm_callback: Callable[[int, int, str], bool] | None = None,
    ) -> LlmFallbackBackend:
        if (
            self._llm_backend is not None
            and provider is None
            and model is None
            and fallback_model is None
            and max_input_tokens is None
            and confirm_callback is None
        ):
            return self._llm_backend
        if (
            provider is None
            and model is None
            and fallback_model is None
            and max_input_tokens is None
            and confirm_callback is None
        ):
            self._llm_backend = get_llm_backend()
            return self._llm_backend
        return get_llm_backend(
            provider=provider,
            model=model,
            fallback_model=fallback_model,
            max_input_tokens=max_input_tokens,
            confirm_callback=confirm_callback,
        )

    def inspect(self, pdf_path: str | Path) -> dict[str, Any]:
        """Inspect PDF metadata, native text availability, existing outline, and page labels."""
        p = _resolve_pdf_path(pdf_path)
        with pymupdf.open(str(p)) as doc:
            total_pages = len(doc)
            native = has_native_text_layer(doc, list(range(1, min(20, total_pages) + 1)))
            raw_toc = doc.get_toc()
            page_labels = doc.get_page_labels()
            can_incr = bool(doc.can_save_incrementally())
            meta = dict(doc.metadata or {})

        return {
            "pdf_path": str(p),
            "file_size_bytes": p.stat().st_size,
            "total_pages": total_pages,
            "is_scanned": not native,
            "can_save_incrementally": can_incr,
            "bookmark_count": len(raw_toc),
            "page_labels": page_labels,
            "title": meta.get("title", ""),
            "author": meta.get("author", ""),
        }

    def outline(self, pdf_path: str | Path, *, max_level: int | None = None) -> dict[str, Any]:
        """Return structured PDF outline with inclusive [pdf_page, pdf_end] spans."""
        p = _resolve_pdf_path(pdf_path)
        nodes, total_pages = get_outline(p, max_level=max_level)
        return {
            "pdf_path": str(p),
            "total_pages": total_pages,
            "max_level": max_level,
            "count": len(nodes),
            "entries": [n.to_dict() for n in nodes],
        }

    def read(
        self,
        pdf_path: str | Path,
        *,
        section: str,
        max_pages: int = 10,
        ocr_backend: str | None = None,
    ) -> dict[str, Any]:
        """Read text only for pages belonging to a matched outline section."""
        p = _resolve_pdf_path(pdf_path)
        with pymupdf.open(str(p)) as doc:
            native = has_native_text_layer(doc, list(range(1, min(15, len(doc)) + 1)))
        ocr = None if native else self._get_ocr(preferred=ocr_backend)
        return read_section_text(p, section, max_pages=max_pages, ocr_backend=ocr)

    def split(
        self,
        pdf_path: str | Path,
        *,
        level: int = 1,
        output_dir: str | Path | None = None,
    ) -> dict[str, Any]:
        """Split PDF into per-chapter PDFs at the requested outline level, preserving sub-bookmarks."""
        p = _resolve_pdf_path(pdf_path)
        return split_pdf_by_level(p, level=level, output_dir=output_dir)

    def apply(
        self,
        pdf_path: str | Path,
        *,
        toc_text: str,
        offset: int = 0,
        output_path: str | Path | None = None,
        write_page_labels: bool = True,
    ) -> dict[str, Any]:
        """Apply manually authored/edited TOC text directly to a PDF."""
        p = _resolve_pdf_path(pdf_path)
        with pymupdf.open(str(p)) as doc:
            total_pages = len(doc)

        nodes = parse_toc_text(toc_text)
        if not nodes:
            raise ValueError("No valid TOC entries found in provided text")

        apply_offset_to_nodes(nodes, offset, total_pages)
        offset_res = OffsetResult(offset=offset, confidence="high", method="manual")
        report = verify_toc(nodes, offset_result=offset_res, total_pages=total_pages)
        if report.out_of_range_issues:
            first = report.out_of_range_issues[0]
            raise ValueError(
                f"Out-of-range page for '{first['title']}': pdf_page={first['pdf_page']} (1..{total_pages})"
            )

        write_info = write_bookmarks_and_labels(
            p,
            nodes,
            offset=offset,
            output_path=output_path,
            write_page_labels=write_page_labels,
        )
        return {
            "status": "written",
            "pdf_path": str(p),
            "offset": offset,
            "entry_count": len(nodes),
            "verification": report.to_dict(),
            "write": write_info,
        }

    def audit(self, target_path: str | Path) -> dict[str, Any]:
        """Audit a single PDF or all PDFs recursively under a directory."""
        raw = str(target_path).strip()
        if not raw:
            raise ValueError("Audit target path must not be empty")
        if raw.lower().startswith("zotero:"):
            return audit_pdf(_resolve_pdf_path(raw))
        p = Path(raw).expanduser().resolve()
        if p.is_file():
            return audit_pdf(p)
        if not p.is_dir():
            raise FileNotFoundError(f"Path not found: {p}")

        pdfs = sorted(f for f in p.rglob("*") if f.is_file() and f.suffix.lower() == ".pdf")
        reports = [audit_pdf(pdf) for pdf in pdfs]
        healthy_count = sum(1 for r in reports if r["healthy"])
        return {
            "directory": str(p),
            "total_pdfs": len(reports),
            "healthy_pdfs": healthy_count,
            "unhealthy_pdfs": len(reports) - healthy_count,
            "results": reports,
        }

    def zotero_list(
        self,
        *,
        query: str | None = None,
        zotero_dir: str | Path | None = None,
        min_pages: int | None = None,
        missing_toc_only: bool = False,
        inspect_pdfs: bool = False,
        limit: int = 50,
    ) -> dict[str, Any]:
        """List or search local Zotero PDF attachments read-only without locking Zotero."""
        from core.zotero import find_zotero_dir, list_zotero_pdfs

        zdir = find_zotero_dir(zotero_dir)
        items = list_zotero_pdfs(
            query=query,
            zotero_dir=zdir,
            min_pages=min_pages,
            missing_toc_only=missing_toc_only,
            inspect_pdfs=inspect_pdfs,
            limit=limit,
        )
        return {
            "zotero_dir": str(zdir),
            "query": query,
            "count": len(items),
            "items": items,
        }

    def auto(
        self,
        pdf_path: str | Path,
        *,
        output_path: str | Path | None = None,
        offset: int | None = None,
        toc_pages: tuple[int, int] | None = None,
        ocr_backend: str | None = None,
        llm_mode: str | None = None,
        llm_provider: str | None = None,
        llm_model: str | None = None,
        llm_fallback_model: str | None = None,
        max_llm_tokens: int | None = None,
        llm_confirm_callback: Callable[[int, int, str], bool] | None = None,
        dry_run: bool = False,
        force: bool = False,
        write_page_labels: bool = True,
        edit_callback: Callable[[str], str] | None = None,
    ) -> dict[str, Any]:
        """End-to-end automated TOC detection, OCR/extraction, offset voting, verification, and write-back."""
        t_start = time.perf_counter()
        p = _resolve_pdf_path(pdf_path)

        with pymupdf.open(str(p)) as doc:
            total_pages = len(doc)
            is_scanned = not has_native_text_layer(doc, list(range(1, min(25, total_pages) + 1)))

        raw_llm_mode = (llm_mode or get_default_llm_mode(default="off")).strip().lower()
        valid_llm_modes = ("off", "never", "polish", "polish-scanned", "auto", "always")
        if raw_llm_mode not in valid_llm_modes:
            raise ValueError(
                f"Invalid LLM mode {raw_llm_mode!r}; choose from: {', '.join(valid_llm_modes)}"
            )
        llm_enabled = raw_llm_mode not in ("off", "never")
        want_polish = raw_llm_mode == "polish" or (raw_llm_mode == "polish-scanned" and is_scanned)

        ocr = self._get_ocr(preferred=ocr_backend) if is_scanned else None
        page_cache = PageOcrCache()
        cached_fast_boxes: dict[int, list[LineBox]] = {}
        roman_anchors: dict[int, int] = {}
        timings_ms: dict[str, float] = {
            "toc_probe_ms": 0.0,
            "toc_ocr_ms": 0.0,
            "offset_sample_ms": 0.0,
            "offset_verify_ms": 0.0,
            "llm_ms": 0.0,
        }

        # Step 1: Locate TOC page range (streaming .fast right-strip probe + early stop)
        if toc_pages is not None:
            toc_start, toc_end = int(toc_pages[0]), int(toc_pages[1])
            if not (1 <= toc_start <= toc_end <= total_pages):
                raise ValueError(f"Invalid --toc-pages range {toc_start}-{toc_end} for {total_pages}-page PDF")
        else:
            det = detect_toc_pages(p, ocr_backend=ocr, page_cache=page_cache)
            timings_ms["toc_probe_ms"] = float(det.get("toc_probe_ms", 0.0))
            if not det["found"]:
                raise RuntimeError(
                    "Could not automatically locate TOC pages in the first 35 pages. "
                    "Pass --toc-pages START-END explicitly."
                )
            toc_start = int(det["start_page"])
            toc_end = int(det["end_page"])
            roman_anchors = dict(det.get("roman_anchors", {}))
            cached_fast_boxes = dict(det.get("cached_fast_boxes", {}))

        # Step 2: Single high-accuracy full-page extraction on TOC pages ONLY (with page cache)
        t_toc_ocr = time.perf_counter()
        toc_page_list = list(range(toc_start, toc_end + 1))
        toc_boxes, extraction_source = get_pages_lines(
            p,
            toc_page_list,
            ocr_backend=ocr,
            fast=False,
            force_ocr=is_scanned,
            page_cache=page_cache,
        )
        timings_ms["toc_ocr_ms"] = round((time.perf_counter() - t_toc_ocr) * 1000.0, 2)
        if not roman_anchors:
            roman_anchors = extract_roman_anchors_from_boxes(toc_boxes)

        # Step 3: Parse TOC geometry -> TocNodes (LLM is opt-in or user-configured via ~/.pdftools-cli.json)
        llm_used = False
        llm_model_used: str | None = None
        llm_usage: dict[str, int] = {}
        orchestration_warnings: list[str] = []

        def _invoke_refine(llm_obj: LlmFallbackBackend, hint_msg: str = "") -> list[TocNode]:
            if hasattr(llm_obj, "refine_compact_lines"):
                compact_lines = build_compact_toc_lines(toc_boxes)
                if compact_lines:
                    return llm_obj.refine_compact_lines(  # type: ignore[attr-defined]
                        compact_lines,
                        total_pages=total_pages,
                        hint=hint_msg,
                    )
            flat_boxes = [b for pg in sorted(toc_boxes.keys()) for b in toc_boxes[pg]]
            return llm_obj.refine_toc_lines(
                flat_boxes,
                total_pages=total_pages,
                hint=hint_msg,
            )

        def _merge_usage(extra: dict[str, Any] | None, model_name: str | None = None) -> None:
            nonlocal llm_model_used
            if not extra:
                return
            for key in ("prompt_tokens", "completion_tokens", "total_tokens"):
                llm_usage[key] = int(llm_usage.get(key, 0)) + int(extra.get(key, 0) or 0)
            if model_name and not llm_model_used:
                llm_model_used = model_name

        def _run_optional_llm(
            llm_obj: LlmFallbackBackend,
            fn: Callable[[], list[TocNode]],
        ) -> list[TocNode]:
            t_llm = time.perf_counter()
            try:
                out = fn()
            except TokenBudgetExceededError as exc:
                orchestration_warnings.append(str(exc))
                return []
            timings_ms["llm_ms"] = round(timings_ms["llm_ms"] + (time.perf_counter() - t_llm) * 1000.0, 2)
            _merge_usage(getattr(llm_obj, "last_usage", {}) or {}, getattr(llm_obj, "last_model_used", llm_obj.name))
            return out

        def _detect_offset(cand_nodes: Sequence[TocNode]) -> OffsetResult:
            return auto_detect_offset(
                p,
                cand_nodes,
                toc_end=toc_end,
                total_pages=total_pages,
                ocr_backend=ocr,
                cached_boxes=cached_fast_boxes,
                update_cache=True,
                page_cache=page_cache,
                timings_out=timings_ms,
                force_ocr=is_scanned,
            )

        def _evaluate_nodes(cand_nodes: list[TocNode], off_res: OffsetResult) -> tuple[int | None, VerifyReport]:
            rom_start = resolve_roman_pages(
                p,
                cand_nodes,
                toc_start=toc_start,
                toc_end=toc_end,
                body_offset=off_res.offset,
                total_pages=total_pages,
                roman_anchors=roman_anchors,
                ocr_backend=ocr,
                cached_boxes=cached_fast_boxes,
                page_cache=page_cache,
                force_ocr=is_scanned,
            )
            apply_offset_to_nodes(cand_nodes, off_res.offset, total_pages)
            return rom_start, verify_toc(cand_nodes, offset_result=off_res, total_pages=total_pages)

        if raw_llm_mode == "always":
            llm = self._get_llm(
                provider=llm_provider,
                model=llm_model,
                fallback_model=llm_fallback_model,
                max_input_tokens=max_llm_tokens,
                confirm_callback=llm_confirm_callback,
            )
            t_llm = time.perf_counter()
            nodes = _invoke_refine(llm)
            timings_ms["llm_ms"] = round(timings_ms["llm_ms"] + (time.perf_counter() - t_llm) * 1000.0, 2)
            llm_used = True
            llm_model_used = getattr(llm, "last_model_used", llm.name)
            _merge_usage(getattr(llm, "last_usage", {}) or {}, llm_model_used)
        else:
            nodes = parse_toc_boxes(toc_boxes)

        # Localized font-encryption / missing-digit fallback: lazily acquire OS OCR when a "digital" PDF
        # yields 0 parseable TOC entries on detected TOC pages.
        if not nodes and not is_scanned:
            if ocr is None:
                ocr = self._get_ocr(preferred=ocr_backend)
            if ocr is not None and ocr.is_available():
                t_reocr = time.perf_counter()
                ocr_toc_boxes, ocr_src = get_pages_lines(
                    p,
                    toc_page_list,
                    ocr_backend=ocr,
                    fast=False,
                    force_ocr=True,
                    page_cache=page_cache,
                )
                timings_ms["toc_ocr_ms"] = round(
                    timings_ms.get("toc_ocr_ms", 0.0) + (time.perf_counter() - t_reocr) * 1000.0,
                    2,
                )
                ocr_nodes = parse_toc_boxes(ocr_toc_boxes)
                if ocr_nodes:
                    toc_boxes = ocr_toc_boxes
                    extraction_source = ocr_src
                    is_scanned = True
                    nodes = ocr_nodes
                    if not roman_anchors:
                        roman_anchors = extract_roman_anchors_from_boxes(toc_boxes)

        if not nodes and llm_enabled and not llm_used:
            llm = self._get_llm(
                provider=llm_provider,
                model=llm_model,
                fallback_model=llm_fallback_model,
                max_input_tokens=max_llm_tokens,
                confirm_callback=llm_confirm_callback,
            )
            if llm.is_available():
                t_llm = time.perf_counter()
                try:
                    nodes = _invoke_refine(llm)
                except TokenBudgetExceededError as exc:
                    raise RuntimeError(
                        f"No TOC entries could be parsed locally from pages {toc_start}-{toc_end} ({exc})"
                    ) from exc
                timings_ms["llm_ms"] = round(timings_ms["llm_ms"] + (time.perf_counter() - t_llm) * 1000.0, 2)
                llm_used = True
                llm_model_used = getattr(llm, "last_model_used", llm.name)
                _merge_usage(getattr(llm, "last_usage", {}) or {}, llm_model_used)

        if not nodes:
            raise RuntimeError(f"No TOC entries could be parsed from pages {toc_start}-{toc_end}")

        # Step 4: Offset candidate sampling + short-circuit verification (or manual override)
        offset_res = (
            OffsetResult(offset=int(offset), confidence="high", method="manual")
            if offset is not None
            else _detect_offset(nodes)
        )
        roman_start_page, report = _evaluate_nodes(nodes, offset_res)

        # 5-signal structural quality gate: escalate messy/unseen publisher layouts to LLM refine
        red_flags = _structural_red_flags(nodes, report, total_pages)
        if llm_enabled and not llm_used and red_flags:
            llm = self._get_llm(
                provider=llm_provider,
                model=llm_model,
                fallback_model=llm_fallback_model,
                max_input_tokens=max_llm_tokens,
                confirm_callback=llm_confirm_callback,
            )
            if llm.is_available():
                refined = _run_optional_llm(
                    llm,
                    lambda: _invoke_refine(
                        llm,
                        hint_msg=f"offset={offset_res.offset}; flags={','.join(red_flags)}",
                    ),
                )
                if refined:
                    refined_offset_res = _detect_offset(refined) if offset is None else offset_res
                    refined_roman_start, refined_report = _evaluate_nodes(refined, refined_offset_res)
                    refined_flags = _structural_red_flags(refined, refined_report, total_pages)
                    no_validity_regression = (
                        not refined_report.out_of_range_issues
                        and len(refined_report.monotonicity_issues) <= len(report.monotonicity_issues)
                        and not (refined_report.confidence == "low" and report.confidence != "low")
                        and (not report.ok or len(refined) >= max(1, math.ceil(len(nodes) * 0.8)))
                    )
                    if no_validity_regression and (
                        len(refined_flags) < len(red_flags)
                        or (refined_report.ok and not report.ok)
                        or len(refined_report.monotonicity_issues) < len(report.monotonicity_issues)
                    ):
                        nodes = refined
                        offset_res = refined_offset_res
                        roman_start_page = refined_roman_start
                        report = refined_report
                        llm_used = True
                        llm_model_used = getattr(llm, "last_model_used", llm.name)

        # Sparse-diff polish mode: fix OCR typos on clean parsed structures with token confirmation guard
        if want_polish and not llm_used:
            llm = self._get_llm(
                provider=llm_provider,
                model=llm_model,
                fallback_model=llm_fallback_model,
                max_input_tokens=max_llm_tokens,
                confirm_callback=llm_confirm_callback,
            )
            if llm.is_available():
                polished = _run_optional_llm(
                    llm,
                    lambda: llm.polish_toc_nodes(
                        nodes,
                        total_pages=total_pages,
                        hint=f"offset={offset_res.offset},scanned={is_scanned}",
                    ),
                )
                if polished and len(polished) == len(nodes):
                    _, pol_report = _evaluate_nodes(polished, offset_res)
                    if not pol_report.out_of_range_issues and len(pol_report.monotonicity_issues) <= len(
                        report.monotonicity_issues
                    ):
                        nodes = polished
                        report = pol_report
                        llm_used = True
                        llm_model_used = getattr(llm, "last_model_used", llm.name)

        # Targeted low-token anomaly repair: if residual non-monotonic/out-of-range pages remain,
        # send ONLY the broken rows + +-2 valid neighbors to LLM (no hardcoded OCR digit rules).
        if llm_enabled and (report.monotonicity_issues or report.out_of_range_issues):
            llm = self._get_llm(
                provider=llm_provider,
                model=llm_model,
                fallback_model=llm_fallback_model,
                max_input_tokens=max_llm_tokens,
                confirm_callback=llm_confirm_callback,
            )
            if llm.is_available() and hasattr(llm, "repair_anomalous_nodes"):
                repaired = _run_optional_llm(
                    llm,
                    lambda: llm.repair_anomalous_nodes(  # type: ignore[attr-defined]
                        nodes,
                        total_pages=total_pages,
                        hint=f"offset={offset_res.offset}",
                    ),
                )
                if repaired and len(repaired) == len(nodes):
                    repaired_offset_res = (
                        _detect_offset(repaired)
                        if offset is None and offset_res.confidence != "high"
                        else offset_res
                    )
                    apply_offset_to_nodes(repaired, repaired_offset_res.offset, total_pages)
                    rep_report = verify_toc(repaired, offset_result=repaired_offset_res, total_pages=total_pages)
                    if len(rep_report.out_of_range_issues) <= len(report.out_of_range_issues) and (
                        len(rep_report.monotonicity_issues) < len(report.monotonicity_issues)
                        or len(rep_report.out_of_range_issues) < len(report.out_of_range_issues)
                        or (rep_report.ok and not report.ok)
                    ):
                        nodes = repaired
                        offset_res = repaired_offset_res
                        report = rep_report
                        llm_used = True
                        llm_model_used = getattr(llm, "last_model_used", llm.name)

        if orchestration_warnings:
            for warn in orchestration_warnings:
                if warn not in report.warnings:
                    report.warnings.append(warn)

        # Step 5: Optional interactive editor hook (--edit)
        if edit_callback is not None:
            header = (
                f"# pdftools-cli editable outline for {p.name}\n"
                f"# TOC pages: {toc_start}-{toc_end}, offset: {offset_res.offset}\n"
                f"# Syntax: indent for level; trailing 'N' adds offset; '@N' is absolute PDF page\n"
            )
            edited_text = edit_callback(header + format_toc_text(nodes))
            nodes = parse_toc_text(edited_text)
            apply_offset_to_nodes(nodes, offset_res.offset, total_pages)
            report = verify_toc(nodes, offset_result=offset_res, total_pages=total_pages)

        normalize_toc_levels(nodes)

        # Step 6: Write back (unless --dry-run or blocked without --force)
        write_info: dict[str, Any] | None = None
        if dry_run:
            status = "dry_run"
        elif report.out_of_range_issues and not force:
            status = "aborted_out_of_range"
        elif not report.ok and not force:
            status = "aborted_low_confidence"
        else:
            clamped = 0
            if report.out_of_range_issues and force:
                for node in nodes:
                    if node.pdf_page < 1:
                        node.pdf_page = 1
                        clamped += 1
                    elif node.pdf_page > total_pages:
                        node.pdf_page = total_pages
                        clamped += 1
                if clamped:
                    compute_page_spans(nodes, total_pages)
                    report.warnings.append(
                        f"Forced write (--force): clamped {clamped} out-of-range bookmark(s) to 1..{total_pages}"
                    )
            write_info = write_bookmarks_and_labels(
                p,
                nodes,
                offset=offset_res.offset,
                output_path=output_path,
                write_page_labels=write_page_labels,
                roman_start_page=roman_start_page,
            )
            status = "written"

        total_ms = round((time.perf_counter() - t_start) * 1000.0, 2)
        timings_ms["total_ms"] = total_ms
        return {
            "status": status,
            "pdf_path": str(p),
            "total_pages": total_pages,
            "is_scanned": is_scanned,
            "extraction_source": extraction_source,
            "llm_used": llm_used,
            "llm_model": llm_model_used,
            "llm_usage": llm_usage,
            "toc_pages": [toc_start, toc_end],
            "entry_count": len(nodes),
            "offset": offset_res.to_dict(),
            "verification": report.to_dict(),
            "write": write_info,
            "elapsed_ms": total_ms,
            "timings_ms": timings_ms,
            "ocr_pages_count": page_cache.ocr_page_ops,
            "sample_entries": [n.to_dict() for n in nodes[:8]],
        }
