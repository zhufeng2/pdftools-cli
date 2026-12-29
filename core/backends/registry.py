"""Platform-aware backend registry for ultra-light OS-native OCR and opt-in LLM providers."""
from __future__ import annotations

import sys
from typing import Any

from core.backends.apple_vision import AppleVisionOcrBackend
from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.glm_llm import GlmLlmBackend
from core.backends.windows_ocr import WindowsWinRtOcrBackend
from core.config import get_ocr_backend

VALID_OCR_BACKENDS = ("auto", "apple", "winrt")


def get_default_ocr_backend(*, preferred: str | None = None) -> OcrBackend:
    """Select the OS-native local OCR backend (0 MB model weights)."""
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

    if pref == "winrt":
        winrt = WindowsWinRtOcrBackend()
        if not winrt.is_available():
            raise RuntimeError("Windows WinRT OCR (Windows.Media.Ocr) is only available on Windows 10/11")
        return winrt

    if sys.platform == "darwin":
        vision = AppleVisionOcrBackend()
        if vision.is_available():
            return vision
        raise RuntimeError(
            "No local OCR backend available on macOS: clang (Xcode Command Line Tools) is required for Vision.framework"
        )

    if sys.platform == "win32":
        winrt = WindowsWinRtOcrBackend()
        if winrt.is_available():
            return winrt
        raise RuntimeError(
            "Windows WinRT OCR (Windows.Media.Ocr) is unavailable on this host. "
            "Requires Windows 10/11; for fastest in-process async OCR run: pip install -e '.[windows]'"
        )

    raise RuntimeError(
        "No OS-native local OCR backend is available on this platform "
        "(native digital PDFs work everywhere without OCR; scanned PDFs use Apple Vision on macOS or Windows.Media.Ocr on Windows 10/11)."
    )


def list_ocr_capabilities() -> dict[str, Any]:
    """Return a diagnostic summary of OS-native local OCR backends on this host."""
    vision = AppleVisionOcrBackend()
    winrt = WindowsWinRtOcrBackend()
    winrt_desc = winrt.describe()

    active_name: str | None = None
    active_mode: str | None = None
    try:
        chosen = get_default_ocr_backend()
        active_name = chosen.name
        if isinstance(chosen, WindowsWinRtOcrBackend):
            active_mode = winrt_desc.get("mode")
    except RuntimeError:
        pass

    return {
        "platform": sys.platform,
        "configured_backend": get_ocr_backend(default="auto"),
        "active_backend": active_name,
        "active_mode": active_mode,
        "backends": {
            "apple_vision": {"available": vision.is_available()},
            "windows_winrt": winrt_desc,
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
