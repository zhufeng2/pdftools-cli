"""Hermetic test fixtures isolating user-local ~/.pdftools-cli.json and API env vars."""
from __future__ import annotations

from pathlib import Path

import pytest

import core.config as cfg_mod


@pytest.fixture(autouse=True)
def _isolate_local_user_config(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """Ensure unit tests never read personal API keys or personal default_llm_mode from ~/.pdftools-cli.json."""
    monkeypatch.setattr(cfg_mod, "CONFIG_PATH", tmp_path / "isolated_config.json")
    for env_var in (
        "PDFTOOLS_LLM_MODE",
        "PDFTOOLS_LLM_PROVIDER",
        "PDFTOOLS_LLM_MODEL",
        "PDFTOOLS_LLM_BASE_URL",
        "PDFTOOLS_MAX_LLM_TOKENS",
        "PDFTOOLS_OCR_BACKEND",
        "ZHIPU_API_KEY",
        "GLM_API_KEY",
        "BIGMODEL_API_KEY",
        "DASHSCOPE_API_KEY",
        "QWEN_API_KEY",
        "OPENAI_API_KEY",
    ):
        monkeypatch.delenv(env_var, raising=False)
