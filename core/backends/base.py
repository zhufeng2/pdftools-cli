"""Protocol interfaces for OCR and LLM fallback providers."""
from __future__ import annotations

from pathlib import Path
from typing import Protocol, Sequence, runtime_checkable

from core.models import LineBox, TocNode


@runtime_checkable
class OcrBackend(Protocol):
    """Protocol for local or remote OCR providers returning normalized top-left LineBoxes."""

    name: str

    def is_available(self) -> bool:
        """Return True if this backend can run on the current host."""
        ...

    def ocr_pages(
        self,
        pdf_path: str | Path,
        pages: Sequence[int],
        *,
        fast: bool = False,
        languages: Sequence[str] | None = None,
        y_max: float | None = None,
    ) -> dict[int, list[LineBox]]:
        """Run OCR on 1-based physical PDF pages and return {page_num: [LineBox, ...]}."""
        ...


@runtime_checkable
class LlmFallbackBackend(Protocol):
    """Protocol for text-only LLM fallback parsers operating strictly on TOC lines."""

    name: str

    def is_available(self) -> bool:
        """Return True if credentials/config are available for this LLM provider."""
        ...

    def refine_toc_lines(
        self,
        lines: Sequence[LineBox],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Parse compact TOC coordinate lines into structured TocNodes."""
        ...

    def polish_toc_nodes(
        self,
        nodes: Sequence[TocNode],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Polish OCR typos and minor hierarchy errors while protecting valid page numbers."""
        ...
