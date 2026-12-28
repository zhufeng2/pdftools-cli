"""Platform-aware backend registry."""
from __future__ import annotations

import sys

from core.backends.apple_vision import AppleVisionOcrBackend
from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.glm_llm import GlmLlmBackend
from core.backends.rapid_ocr import RapidOcrBackend


def get_default_ocr_backend() -> OcrBackend:
    """Select the optimal local OCR backend for the host platform."""
    if sys.platform == "darwin":
        vision = AppleVisionOcrBackend()
        if vision.is_available():
            return vision
    rapid = RapidOcrBackend()
    if rapid.is_available():
        return rapid
    if sys.platform == "darwin":
        raise RuntimeError(
            "No local OCR backend available on macOS: clang (Xcode Command Line Tools) is required for Vision.framework"
        )
    raise RuntimeError(
        "No local OCR backend available. Install rapidocr-onnxruntime: pip install 'pdftools-cli[windows]'"
    )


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
