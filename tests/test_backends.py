"""Unit tests for OCR and Zhipu GLM backend protocols, Apple Vision compilation, retry/fallback, and anti-tamper polish."""
from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import pytest

from core.backends.apple_vision import AppleVisionOcrBackend
from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.glm_llm import GlmLlmBackend, TokenBudgetExceededError
from core.backends.rapid_ocr import RapidOcrBackend
from core.backends.registry import get_default_ocr_backend
from core.models import LineBox, TocNode


def test_backends_satisfy_protocols() -> None:
    assert isinstance(AppleVisionOcrBackend(), OcrBackend)
    assert isinstance(RapidOcrBackend(), OcrBackend)
    assert isinstance(GlmLlmBackend(), LlmFallbackBackend)


@pytest.mark.skipif(sys.platform != "darwin", reason="macOS Vision helper compilation check")
def test_apple_vision_helper_compiles_and_caches(tmp_path: Path) -> None:
    backend = AppleVisionOcrBackend(cache_dir=tmp_path)
    assert backend.is_available() is True
    binary = backend.ensure_binary()
    assert binary.is_file()
    assert backend.ensure_binary() == binary
    assert get_default_ocr_backend().name == "apple_vision"


def test_glm_backend_sends_compact_payload_and_handles_fences(monkeypatch: pytest.MonkeyPatch) -> None:
    captured: dict[str, Any] = {}

    class _FakeResp:
        status_code = 200
        text = ""

        def json(self) -> dict[str, Any]:
            fenced = (
                "```json\n"
                + json.dumps(
                    {
                        "entries": [
                            {
                                "level": 1,
                                "title": "Preface",
                                "book_page": 4,
                                "is_roman": True,
                                "roman_label": "iv",
                            },
                            {
                                "level": 1,
                                "title": "1 Introduction",
                                "book_page": 1,
                                "is_roman": False,
                                "roman_label": "",
                            },
                        ]
                    }
                )
                + "\n```"
            )
            return {"choices": [{"message": {"content": fenced}}]}

    def _fake_post(url: str, headers: dict, json: dict, timeout: tuple[float, float]):  # noqa: A002
        captured["url"] = url
        captured["headers"] = headers
        captured["json"] = json
        captured["timeout"] = timeout
        return _FakeResp()

    monkeypatch.setattr("requests.post", _fake_post)

    backend = GlmLlmBackend(api_key="zhipu-unit-test", model="glm-4-flash")
    assert backend.is_available() is True
    lines = [
        LineBox("Preface iv", 0.18, 0.45, 0.70, 0.015, page=7),
        LineBox("1 Introduction 1", 0.15, 0.50, 0.73, 0.015, page=7),
    ]
    nodes = backend.refine_toc_lines(lines, total_pages=561)
    assert "open.bigmodel.cn" in captured["url"]
    assert captured["json"]["model"] == "glm-4-flash"
    assert len(nodes) == 2
    assert nodes[0].is_roman is True and nodes[0].roman_label == "iv"
    assert nodes[1].title == "1 Introduction" and nodes[1].book_page == 1


def test_glm_rate_limit_1302_fallback_and_polish_anti_tamper(monkeypatch: pytest.MonkeyPatch) -> None:
    calls: list[str] = []

    class _RateLimitResp:
        status_code = 429
        text = '{"error":{"code":"1302","message":"concurrency limit"}}'

        def json(self) -> dict[str, Any]:
            return {"error": {"code": "1302", "message": "concurrency limit"}}

    class _OkPolishResp:
        status_code = 200
        text = ""

        def json(self) -> dict[str, Any]:
            # LLM fixes typo AND tries to tamper valid book_page=10 -> 999 (must be blocked!)
            # while legitimately repairing anomalous book_page=430 -> 43.
            return {
                "choices": [
                    {
                        "message": {
                            "content": json.dumps(
                                {
                                    "entries": [
                                        {"id": 0, "level": 1, "title": "第4章 中等复杂镜头设计实例", "book_page": 999, "is_roman": False, "roman_label": ""},
                                        {"id": 1, "level": 2, "title": "4.1 引言", "book_page": 43, "is_roman": False, "roman_label": ""},
                                        {"id": 2, "level": 2, "title": "4.2 光学设计", "book_page": 50, "is_roman": False, "roman_label": ""},
                                    ]
                                },
                                ensure_ascii=False,
                            )
                        }
                    }
                ]
            }

    def _fake_post(url: str, headers: dict, json: dict, timeout: tuple[float, float]):  # noqa: A002
        del url, headers, timeout
        calls.append(json["model"])
        if json["model"] == "glm-4-plus":
            return _RateLimitResp()
        return _OkPolishResp()

    monkeypatch.setattr("requests.post", _fake_post)
    monkeypatch.setattr("time.sleep", lambda _: None)

    backend = GlmLlmBackend(
        api_key="zhipu-unit-test",
        model="glm-4-plus",
        fallback_model="glm-4-flash",
        max_retries=1,
    )
    orig = [
        TocNode(level=1, title="第4章 中等复杂镜头设计买例", book_page=10, pdf_page=19),
        TocNode(level=2, title="4.1 5言", book_page=430, pdf_page=0),  # anomalous spike > 50!
        TocNode(level=2, title="4.2 光学政计", book_page=50, pdf_page=59),
    ]
    polished = backend.polish_toc_nodes(orig, total_pages=388)
    assert calls == ["glm-4-plus", "glm-4-plus", "glm-4-flash"]
    assert backend.last_model_used == "glm-4-flash"
    # Typo fixed, tampered valid page 10 -> 999 BLOCKED!
    assert polished[0].title == "第4章 中等复杂镜头设计实例"
    assert polished[0].book_page == 10
    # Anomalous spike 430 -> 43 ALLOWED & repaired!
    assert polished[1].title == "4.1 引言"
    assert polished[1].book_page == 43
    assert polished[2].title == "4.2 光学设计"
    assert polished[2].book_page == 50


def test_qwen_provider_auto_inference_and_dashscope_routing(monkeypatch: pytest.MonkeyPatch) -> None:
    captured: dict[str, Any] = {}

    class _OkResp:
        status_code = 200
        text = ""

        def json(self) -> dict[str, Any]:
            return {
                "choices": [
                    {
                        "message": {
                            "content": json.dumps(
                                {
                                    "p": [
                                        [0, 1, 1, "第1章 引言"]
                                    ]
                                },
                                ensure_ascii=False,
                            )
                        }
                    }
                ],
                "usage": {"prompt_tokens": 120, "completion_tokens": 25, "total_tokens": 145},
            }

    def _fake_post(url: str, headers: dict, json: dict, timeout: tuple[float, float]):  # noqa: A002
        captured["url"] = url
        captured["auth"] = headers["Authorization"]
        captured["json"] = json
        del timeout
        return _OkResp()

    monkeypatch.setattr("requests.post", _fake_post)
    monkeypatch.setenv("DASHSCOPE_API_KEY", "sk-qwen-unit-test")

    backend = GlmLlmBackend(model="qwen-plus")
    assert backend.provider == "qwen"
    assert backend.is_available() is True
    res = backend.polish_toc_nodes([TocNode(level=1, title="第1章 5言", book_page=1)], total_pages=100)
    assert "dashscope.aliyuncs.com" in captured["url"]
    assert captured["auth"] == "Bearer sk-qwen-unit-test"
    assert captured["json"]["model"] == "qwen-plus"
    assert res[0].title == "第1章 引言"


def test_llm_token_budget_guard_prompts_and_respects_confirmation(monkeypatch: pytest.MonkeyPatch) -> None:
    huge_nodes = [
        TocNode(level=2, title=f"1.{i} 光学镜头优化设计测试长标题", book_page=i)
        for i in range(1, 80)
    ]

    # 1. Declined confirmation blocks the API call cleanly
    declined = GlmLlmBackend(
        api_key="sk-test",
        model="qwen3.8-flash",
        max_input_tokens=500,
        confirm_callback=lambda est, cap, m: False,
    )
    with pytest.raises(TokenBudgetExceededError):
        declined.polish_toc_nodes(huge_nodes, total_pages=800)

    # 2. Approved confirmation proceeds cleanly
    seen_prompt: list[tuple[int, int, str]] = []

    class _OkResp:
        status_code = 200
        text = ""

        def json(self) -> dict[str, Any]:
            return {"choices": [{"message": {"content": '{"p":[]}'}}], "usage": {"prompt_tokens": 1000, "completion_tokens": 5, "total_tokens": 1005}}

    monkeypatch.setattr("requests.post", lambda *a, **kw: _OkResp())
    approved = GlmLlmBackend(
        api_key="sk-test",
        model="qwen3.8-flash",
        max_input_tokens=500,
        confirm_callback=lambda est, cap, m: (seen_prompt.append((est, cap, m)) or True),
    )
    out = approved.polish_toc_nodes(huge_nodes, total_pages=800)
    assert len(out) == len(huge_nodes)
    assert len(seen_prompt) == 1 and seen_prompt[0][0] > 500 and seen_prompt[0][2] == "qwen3.8-flash"
