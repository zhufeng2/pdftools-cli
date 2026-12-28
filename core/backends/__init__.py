"""Pluggable OCR and LLM backends."""
from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.registry import get_default_ocr_backend, get_llm_backend

__all__ = [
    "OcrBackend",
    "LlmFallbackBackend",
    "get_default_ocr_backend",
    "get_llm_backend",
]
