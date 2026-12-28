"""Cross-platform local ONNX OCR backend (RapidOCR) for Windows/Linux."""
from __future__ import annotations

import importlib.util
from pathlib import Path
from typing import Any, Sequence

import pymupdf

from core.models import LineBox


class RapidOcrBackend:
    """Lazy-loaded RapidOCR ONNX backend rendering PDF pages with PyMuPDF."""

    name = "rapid_ocr"

    def __init__(self) -> None:
        self._engine: Any = None

    def is_available(self) -> bool:
        return importlib.util.find_spec("rapidocr_onnxruntime") is not None

    def _ensure_engine(self) -> Any:
        if self._engine is not None:
            return self._engine
        try:
            from rapidocr_onnxruntime import RapidOCR  # type: ignore[import-not-found]
        except ImportError as exc:
            raise RuntimeError(
                "RapidOcrBackend requires 'rapidocr-onnxruntime'. "
                "Install via: pip install 'pdftools-cli[windows]'"
            ) from exc
        self._engine = RapidOCR()
        return self._engine

    def ocr_pages(
        self,
        pdf_path: str | Path,
        pages: Sequence[int],
        *,
        fast: bool = False,
        languages: Sequence[str] | None = None,
        y_max: float | None = None,
    ) -> dict[int, list[LineBox]]:
        del languages  # RapidOCR uses bundled multilingual PP-OCR models
        unique_pages = sorted({int(p) for p in pages if int(p) >= 1})
        if not unique_pages:
            return {}

        engine = self._ensure_engine()
        dpi = 130 if fast else 220
        y_cap = 1.0 if y_max is None else max(0.05, min(1.0, float(y_max)))
        result: dict[int, list[LineBox]] = {}

        with pymupdf.open(str(pdf_path)) as doc:
            total = len(doc)
            for p in unique_pages:
                if p > total:
                    continue
                page = doc[p - 1]
                rect = page.rect
                clip = (
                    pymupdf.Rect(rect.x0, rect.y0, rect.x1, rect.y0 + rect.height * y_cap)
                    if y_cap < 0.999
                    else None
                )
                pix = page.get_pixmap(dpi=dpi, clip=clip, alpha=False)
                img_bytes = pix.tobytes("png")
                ocr_out, _ = engine(img_bytes)
                boxes: list[LineBox] = []
                if ocr_out:
                    img_w = max(1.0, float(pix.width))
                    img_h = max(1.0, float(pix.height))
                    for item in ocr_out:
                        quad, text, conf = item[0], str(item[1]).strip(), float(item[2])
                        if not text:
                            continue
                        xs = [float(pt[0]) for pt in quad]
                        ys = [float(pt[1]) for pt in quad]
                        x0, x1 = min(xs) / img_w, max(xs) / img_w
                        y0 = (min(ys) / img_h) * y_cap
                        y1 = (max(ys) / img_h) * y_cap
                        boxes.append(
                            LineBox(
                                text=text,
                                x=max(0.0, x0),
                                y=max(0.0, y0),
                                w=max(0.0, x1 - x0),
                                h=max(0.0, y1 - y0),
                                page=p,
                                confidence=conf,
                            )
                        )
                boxes.sort(key=lambda b: (round(b.y, 3), b.x))
                result[p] = boxes
        return result
