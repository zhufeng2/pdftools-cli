"""Unit tests for OCR and Zhipu GLM backend protocols, Apple Vision compilation, retry/fallback, and anti-tamper polish."""
from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

import pymupdf
import pytest

from core.backends.apple_vision import AppleVisionOcrBackend
from core.backends.base import LlmFallbackBackend, OcrBackend
from core.backends.glm_llm import GlmLlmBackend, TokenBudgetExceededError
from core.backends.registry import get_default_ocr_backend, list_ocr_capabilities
from core.backends.windows_ocr import (
    WindowsWinRtOcrBackend,
    _clean_winrt_text,
    _words_to_line_boxes,
)
from core.models import LineBox, TocNode


def test_backends_satisfy_protocols() -> None:
    assert isinstance(AppleVisionOcrBackend(), OcrBackend)
    assert isinstance(WindowsWinRtOcrBackend(), OcrBackend)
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

    # 3. Unattended heavy full-rewrite (>2200 est output tokens, ~12-15s+) is blocked without confirmation
    unattended = GlmLlmBackend(api_key="sk-test", model="qwen3.8-flash", max_input_tokens=6000)
    heavy_lines = [f"1|1.{i} Section Title  {i}" for i in range(1, 150)]  # 149 * 22 = 3278 est out > 2200
    with pytest.raises(TokenBudgetExceededError, match="slow LLM rewrite"):
        unattended.refine_compact_lines(heavy_lines, total_pages=500)


def test_windows_winrt_text_cleanup_and_two_column_gutter_split() -> None:
    assert _clean_winrt_text("第 1 章 光 学 原 理") == "第1章 光学原理"
    assert _clean_winrt_text("1.2 Wave Optics") == "1.2 Wave Optics"

    # Simulate a WinRT OcrLine where left column + page + right column + page share a y-band
    lines_data = [
        {
            "text": "第 1 章 几何光学 1 第 2 章 波动光学 45",
            "words": [
                {"t": "第", "x": 100, "y": 100, "w": 20, "h": 24},
                {"t": "1", "x": 122, "y": 100, "w": 14, "h": 24},
                {"t": "章", "x": 138, "y": 100, "w": 20, "h": 24},
                {"t": "光", "x": 166, "y": 100, "w": 20, "h": 24},
                {"t": "学", "x": 188, "y": 100, "w": 20, "h": 24},
                {"t": "1", "x": 450, "y": 100, "w": 14, "h": 24},
                {"t": "第", "x": 600, "y": 100, "w": 20, "h": 24},
                {"t": "2", "x": 622, "y": 100, "w": 14, "h": 24},
                {"t": "章", "x": 638, "y": 100, "w": 20, "h": 24},
                {"t": "45", "x": 920, "y": 100, "w": 28, "h": 24},
            ],
        }
    ]
    boxes = _words_to_line_boxes(lines_data, page_num=5, img_w=1000, img_h=1000, actual_y_max=1.0)
    assert [b.text for b in boxes] == ["第1章 光学", "1", "第2章", "45"]
    assert boxes[0].x == pytest.approx(0.1)
    assert boxes[1].x == pytest.approx(0.45)
    assert boxes[2].x == pytest.approx(0.6)
    assert boxes[3].x == pytest.approx(0.92)


def test_windows_winrt_powershell_batch_parser(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    pdf_path = tmp_path / "win_scan.pdf"
    doc = pymupdf.open()
    doc.new_page(width=600, height=800)
    doc.save(str(pdf_path))
    doc.close()

    monkeypatch.setattr("core.backends.windows_ocr._find_powershell5", lambda: "powershell.exe")
    monkeypatch.setattr("core.backends.windows_ocr._detect_winrt_python_flavor", lambda: None)

    fake_stdout = json.dumps(
        {
            "pages": {
                "1": [
                    {
                        "text": "1.1 Intro 12",
                        "words": [
                            {"t": "1.1", "x": 100, "y": 120, "w": 40, "h": 24},
                            {"t": "Intro", "x": 150, "y": 120, "w": 80, "h": 24},
                            {"t": "12", "x": 900, "y": 120, "w": 30, "h": 24},
                        ],
                    }
                ]
            }
        }
    )

    class _FakeProc:
        returncode = 0
        stdout = fake_stdout
        stderr = ""

    monkeypatch.setattr("subprocess.run", lambda *a, **kw: _FakeProc())
    backend = WindowsWinRtOcrBackend(prefer_powershell=True)
    res = backend.ocr_pages(pdf_path, [1], fast=True)
    assert 1 in res and [b.text for b in res[1]] == ["1.1 Intro", "12"]


def test_registry_windows_routing_selects_winrt(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr("core.backends.registry.sys.platform", "win32")
    monkeypatch.setattr(
        "core.backends.windows_ocr._find_powershell5",
        lambda: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
    )
    monkeypatch.setattr(WindowsWinRtOcrBackend, "is_available", lambda self: True)

    assert get_default_ocr_backend().name == "windows_winrt"
    assert get_default_ocr_backend(preferred="winrt").name == "windows_winrt"

    caps = list_ocr_capabilities()
    assert caps["platform"] == "win32"
    assert caps["active_backend"] == "windows_winrt"
    assert caps["active_mode"] == "powershell5_batch"


def test_windows_winrt_fixes_rgba_white_bg_crop_ratio_loop_error_and_partial_binding(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import asyncio
    from unittest.mock import patch

    import core.backends.windows_ocr as win_mod

    # BUG-4: Incomplete winrt namespace install must return None so PowerShell fallback stays usable
    with patch.object(
        win_mod,
        "_has_module",
        side_effect=lambda name: name.startswith("winrt.") and not name.endswith("storage.streams"),
    ):
        assert win_mod._detect_winrt_python_flavor() is None

    # BUG-1 & BUG-2: In-process renderer uses opaque white-composited RGBA and exact integer-rounded crop ratio
    pdf_path = tmp_path / "black_on_unpainted.pdf"
    doc = pymupdf.open()
    page = doc.new_page(width=500, height=720)
    page.insert_text((40, 60), "TEST", fontsize=24)
    doc.save(str(pdf_path))
    doc.close()

    captured: list[tuple[int, bytes, int, int, float]] = []
    backend = WindowsWinRtOcrBackend()
    monkeypatch.setattr(win_mod, "_detect_winrt_python_flavor", lambda: "winrt")
    monkeypatch.setattr(
        backend,
        "_ocr_in_process",
        lambda flavor, rendered, languages=None: (captured.extend(rendered) or {1: []}),
    )
    backend.ocr_pages(pdf_path, [1], fast=False, y_max=0.25025)
    assert len(captured) == 1
    _, rgba_bytes, w, h, actual_y = captured[0]
    assert len(rgba_bytes) == w * h * 4
    # Corner background must be opaque white (255,255,255,255) and text must have black RGB contrast
    assert tuple(rgba_bytes[:4]) == (255, 255, 255, 255)
    assert min(rgba_bytes[0::4]) == 0
    assert min(rgba_bytes[3::4]) == 255
    assert actual_y == pytest.approx(h / 2200.0)
    assert h == 551

    # BUG-3: Worker RuntimeError inside a running event loop must propagate directly, not trigger asyncio.run()
    err_backend = WindowsWinRtOcrBackend()
    monkeypatch.setattr(err_backend, "_load_winrt_modules", lambda _: (None, None, (None, None, None), None))
    monkeypatch.setattr(err_backend, "_create_winrt_engine", lambda *_: None)

    async def _check_propagation() -> None:
        with patch("concurrent.futures.Future.result", side_effect=RuntimeError("worker failure")):
            with pytest.raises(RuntimeError, match="worker failure"):
                err_backend._ocr_in_process("winrt", [])

    asyncio.run(_check_propagation())


def test_windows_winrt_in_process_uses_exclusive_engine_pool(monkeypatch: pytest.MonkeyPatch) -> None:
    import asyncio
    from types import SimpleNamespace

    # Simulate Windows.Media.Ocr.OcrEngine raising WinError -2147467260 if two recognize_async run on the same instance
    class _SingleOpEngine:
        def __init__(self) -> None:
            self.busy = False

        async def recognize_async(self, sbmp: Any) -> Any:
            del sbmp
            if self.busy:
                raise OSError("[WinError -2147467260] Another RecognizeAsync operation is already running!")
            self.busy = True
            try:
                await asyncio.sleep(0.01)
                return SimpleNamespace(
                    lines=[
                        SimpleNamespace(
                            text="Chapter 1",
                            words=[
                                SimpleNamespace(
                                    text="Chapter",
                                    bounding_rect=SimpleNamespace(x=10, y=10, width=50, height=12),
                                ),
                                SimpleNamespace(
                                    text="1",
                                    bounding_rect=SimpleNamespace(x=64, y=10, width=10, height=12),
                                ),
                            ],
                        )
                    ]
                )
            finally:
                self.busy = False

    class _FakeWriter:
        def write_bytes(self, data: bytes) -> None:
            self._data = data

        def detach_buffer(self) -> bytes:
            return self._data

    class _FakeBmp:
        @staticmethod
        def create_copy_from_buffer(buf: Any, fmt: Any, w: int, h: int, alpha: Any) -> Any:
            return (buf, fmt, w, h, alpha)

        @staticmethod
        def convert(sbmp: Any, fmt: Any) -> Any:
            return (sbmp, fmt)

    fmt_enum = SimpleNamespace(RGBA8="rgba", BGRA8="bgra")
    alpha_enum = SimpleNamespace(STRAIGHT="straight")

    created_engines: list[_SingleOpEngine] = []
    backend = WindowsWinRtOcrBackend()
    monkeypatch.setattr(backend, "_load_winrt_modules", lambda _: (None, None, (_FakeBmp, fmt_enum, alpha_enum), _FakeWriter))
    monkeypatch.setattr(backend, "_create_winrt_engine", lambda *_: (created_engines.append(_SingleOpEngine()) or created_engines[-1]))

    # 6 pages dispatched concurrently across pool of 4 independent engines must succeed with 0 WinError
    rendered = [(p, b"\xff" * 16, 2, 2, 1.0) for p in range(1, 7)]
    res = backend._ocr_in_process("winrt", rendered)
    assert len(created_engines) == 4
    assert sorted(res.keys()) == [1, 2, 3, 4, 5, 6]
    assert all(res[p][0].text == "Chapter 1" for p in range(1, 7))


def test_llm_refine_truncation_fails_fast_records_usage_and_qwen_auto_inferred(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from core.config import infer_llm_provider

    # 1. When only Qwen key is set, infer_llm_provider auto-selects qwen instead of unset glm
    monkeypatch.setenv("DASHSCOPE_API_KEY", "sk-qwen-only")
    assert infer_llm_provider() == "qwen"

    # 2. Truncated refine response (finish_reason=length at max_tokens=8192) must fail fast (1 call, 0 blind retries)
    #    and still preserve non-zero usage telemetry.
    calls: list[int] = []

    class _TruncatedResp:
        status_code = 200
        text = ""

        def json(self) -> dict[str, Any]:
            return {
                "choices": [{"finish_reason": "length", "message": {"content": '{"e":[[1,"Ch 1",1]'}}],
                "usage": {"prompt_tokens": 3500, "completion_tokens": 8192, "total_tokens": 11692},
            }

    def _fake_post(url: str, headers: dict, json: dict, timeout: tuple[float, float]):  # noqa: A002
        del url, headers, timeout
        calls.append(int(json["max_tokens"]))
        return _TruncatedResp()

    monkeypatch.setattr("requests.post", _fake_post)
    backend = GlmLlmBackend(api_key="sk-test", model="qwen3.8-flash", max_retries=3)
    with pytest.raises(ValueError, match="truncated"):
        backend.refine_compact_lines(["0|Chapter 1 1"], total_pages=597)

    assert calls == [8192]
    assert backend.last_usage["total_tokens"] == 11692


def test_winrt_words_to_line_boxes_glues_split_digits() -> None:
    from core.backends.windows_ocr import _words_to_line_boxes

    lines_data = [
        {
            "text": "12.2 实数舒尔 4 75",
            "words": [
                {"t": "12", "x": 100.0, "y": 200.0, "w": 22.0, "h": 24.0},
                {"t": ".", "x": 124.0, "y": 200.0, "w": 6.0, "h": 24.0},
                {"t": "2", "x": 132.0, "y": 200.0, "w": 12.0, "h": 24.0},
                {"t": "实", "x": 160.0, "y": 200.0, "w": 24.0, "h": 24.0},
                {"t": "数", "x": 185.0, "y": 200.0, "w": 24.0, "h": 24.0},
                {"t": "舒", "x": 210.0, "y": 200.0, "w": 24.0, "h": 24.0},
                {"t": "尔", "x": 235.0, "y": 200.0, "w": 24.0, "h": 24.0},
                # Tight split page number '4' + '75' (gap=4px <= 0.42*24=10.08px)
                {"t": "4", "x": 850.0, "y": 200.0, "w": 12.0, "h": 24.0},
                {"t": "75", "x": 866.0, "y": 200.0, "w": 24.0, "h": 24.0},
            ],
        }
    ]
    boxes = _words_to_line_boxes(lines_data, page_num=15, img_w=1000.0, img_h=1400.0, actual_y_max=1.0)
    assert len(boxes) == 2
    assert boxes[0].text == "12.2 实数舒尔"
    assert boxes[1].text == "475"


def test_llm_repair_anomalous_nodes_sends_only_window_and_enforces_bounds(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sent_contents: list[str] = []

    class _RepairResp:
        status_code = 200
        text = ""

        def json(self) -> dict[str, Any]:
            # Valid repair for idx 4 (8->3: 281->231) and idx 6 (split 4+65->465),
            # plus an illegal attempt to tamper valid OK anchor idx 3 and out-of-bounds idx 5.
            return {
                "choices": [
                    {
                        "finish_reason": "stop",
                        "message": {
                            "content": '{"p":[[3,999,"TAMPER"],[4,231,""],[5,999,""],[6,465,"12.1 幂迭代方法"]]}'
                        },
                    }
                ],
                "usage": {"prompt_tokens": 210, "completion_tokens": 45, "total_tokens": 255},
            }

    def _fake_post(url: str, headers: dict, json: dict, timeout: tuple[float, float]):  # noqa: A002
        del url, headers, timeout
        sent_contents.append(json["messages"][1]["content"])
        return _RepairResp()

    monkeypatch.setattr("requests.post", _fake_post)
    nodes = [
        TocNode(level=1, title="第0章 远离异常", book_page=1, pdf_page=20),
        TocNode(level=1, title="第1章 远离异常", book_page=20, pdf_page=39),
        TocNode(level=1, title="第4章 锚点前2", book_page=200, pdf_page=219),
        TocNode(level=1, title="第5章 锚点前1", book_page=225, pdf_page=244),
        TocNode(level=2, title="5.2 OCR误识3为8", book_page=281, pdf_page=300),  # anomaly in [225..240]
        TocNode(level=2, title="5.3 锚点后1", book_page=240, pdf_page=259),
        TocNode(level=2, title="12.1 幂迭代方法 · 4", book_page=65, pdf_page=84),  # anomaly in [240..470]
        TocNode(level=2, title="12.2 锚点后2", book_page=470, pdf_page=489),
    ]

    backend = GlmLlmBackend(api_key="sk-test", model="qwen3.8-flash")
    out = backend.repair_anomalous_nodes(nodes, total_pages=597)

    assert len(sent_contents) == 1
    # Distant valid nodes (idx 0, 1) must NOT be sent to save tokens
    assert "第0章 远离异常" not in sent_contents[0]
    assert "第1章 远离异常" not in sent_contents[0]
    assert "FIX 4|" in sent_contents[0] and "[225..240]" in sent_contents[0]
    assert "FIX 6|" in sent_contents[0] and "[240..470]" in sent_contents[0]

    # Valid anchor idx 3 untouched; idx 4 & 6 cleanly repaired
    assert out[3].book_page == 225 and out[3].title == "第5章 锚点前1"
    assert out[4].book_page == 231 and out[4].pdf_page == 0
    assert out[5].book_page == 240
    assert out[6].book_page == 465 and out[6].title == "12.1 幂迭代方法" and out[6].pdf_page == 0
    assert backend.last_usage["total_tokens"] == 255
