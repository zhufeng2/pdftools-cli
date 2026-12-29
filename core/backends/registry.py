"""Platform-aware backend registry for local OCR (Apple Vision on macOS, RapidOCR on Windows/Linux) and opt-in LLM providers."""
from __future__ import annotations

import sys
from typing import Any

from core.backends.apple_vision import AppleVisionOcrBackend
from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.glm_llm import GlmLlmBackend
from core.backends.rapid_ocr import RapidOcrBackend
from core.config import get_ocr_backend

VALID_OCR_BACKENDS = ("auto", "apple", "rapidocr")


def get_default_ocr_backend(*, preferred: str | None = None) -> OcrBackend:
    """Select the local OCR backend (macOS=Apple Vision; Windows/Linux=RapidOCR ONNX)."""
    pref = (preferred or get_ocr_backend(default="auto")).strip().lower()
    if pref not in VALID_OCR_BACKENDS:
        raise ValueError(
            f"Unsupported OCR backend '{pref}'. Choose from: {', '.join(VALID_OCR_BACKENDS)}"
        )

    if pref == "apple":
        vision = AppleVisionOcrBackend()
        if not vision.is_available():
            raise RuntimeError("Apple Vision OCR requires macOS with clang (Xcode Command Line Tools)")
        return vision

    if pref == "rapidocr":
        rapid = RapidOcrBackend()
        if not rapid.is_available():
            raise RuntimeError(
                "RapidOCR-json backend is unavailable. Download RapidOCR-json into ~/.cache/pdftools-cli/rapidocr-json/ "
                "or set PDFTOOLS_RAPIDOCR_EXE."
            )
        return rapid

    if sys.platform == "darwin":
        vision = AppleVisionOcrBackend()
        if vision.is_available():
            return vision
        rapid = RapidOcrBackend()
        if rapid.is_available():
            return rapid
        raise RuntimeError(
            "No local OCR backend available on macOS: install Xcode Command Line Tools for Apple Vision, "
            "or place RapidOCR-json under ~/.cache/pdftools-cli/rapidocr-json/"
        )

    rapid = RapidOcrBackend()
    if rapid.is_available():
        return rapid
    raise RuntimeError(
        "No local OCR backend available on this host. "
        "Native digital PDFs work without OCR; for scanned PDFs on Windows/Linux download RapidOCR-json "
        "into ~/.cache/pdftools-cli/rapidocr-json/ or set PDFTOOLS_RAPIDOCR_EXE."
    )


def list_ocr_capabilities() -> dict[str, Any]:
    """Return a diagnostic summary of local OCR backends on this host."""
    vision = AppleVisionOcrBackend()
    rapid = RapidOcrBackend()
    rapid_desc = rapid.describe()

    active_name: str | None = None
    active_mode: str | None = None
    try:
        chosen = get_default_ocr_backend()
        active_name = chosen.name
        if isinstance(chosen, RapidOcrBackend):
            active_mode = rapid_desc.get("mode")
    except RuntimeError:
        pass

    return {
        "platform": sys.platform,
        "configured_backend": get_ocr_backend(default="auto"),
        "active_backend": active_name,
        "active_mode": active_mode,
        "backends": {
            "apple_vision": {"available": vision.is_available()},
            "rapidocr": rapid_desc,
        },
    }


def get_llm_backend(
    api_key: str | None = None,
    *,
    provider: str | None = None,
    model: str | None = None,
    fallback_model: str | None = None,
    max_input_tokens: int | None = None,
    confirm_callback=None,
) -> LlmFallbackBackend:
    """Return the configured opt-in LLM backend (default: Zhipu glm-4-flash; optional: Qwen/OpenAI)."""
    return GlmLlmBackend(
        api_key=api_key,
        provider=provider,
        model=model,
        fallback_model=fallback_model,
        max_input_tokens=max_input_tokens,
        confirm_callback=confirm_callback,
    )
