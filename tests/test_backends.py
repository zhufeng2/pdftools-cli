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
from core.backends.rapid_ocr import RapidOcrBackend, _rapidjson_data_to_line_boxes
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

    # 3. Unattended heavy full-rewrite (>2200 est output tokens, ~12-15s+) is blocked without confirmation
    unattended = GlmLlmBackend(api_key="sk-test", model="qwen3.8-flash", max_input_tokens=6000)
    heavy_lines = [f"1|1.{i} Section Title  {i}" for i in range(1, 150)]  # 149 * 22 = 3278 est out > 2200
    with pytest.raises(TokenBudgetExceededError, match="slow LLM rewrite"):
        unattended.refine_compact_lines(heavy_lines, total_pages=500)


def test_rapidocr_json_data_to_line_boxes_and_roi_mapping() -> None:
    data = [
        {"box": [[100, 100], [400, 100], [400, 130], [100, 130]], "text": "  第1章  光学原理  ", "score": 0.99},
        {"box": [[880, 102], [920, 102], [920, 128], [880, 128]], "text": "12", "score": 0.98},
        {"box": [[50, 200], [250, 200], [250, 225], [50, 225]], "text": "   ", "score": 0.50},
    ]

    # Full page mapping
    out = _rapidjson_data_to_line_boxes(
        data,
        page_num=5,
        img_w=1000.0,
        img_h=1000.0,
        roi_bounds=(0.0, 0.0, 1.0, 1.0),
    )
    assert [b.text for b in out] == ["第1章 光学原理", "12"]
    assert out[0].x == pytest.approx(0.1)
    assert out[0].w == pytest.approx(0.3)
    assert out[1].x == pytest.approx(0.88)

    # Sub-ROI mapping (right strip x=0.75..1.0, y=0.2..0.8)
    roi_out = _rapidjson_data_to_line_boxes(
        [{"box": [[50, 100], [100, 100], [100, 150], [50, 150]], "text": "45", "score": 0.97}],
        page_num=6,
        img_w=200.0,
        img_h=600.0,
        roi_bounds=(0.75, 0.20, 0.25, 0.60),
    )
    assert len(roi_out) == 1
    assert roi_out[0].text == "45"
    assert roi_out[0].x == pytest.approx(0.75 + 0.25 * 0.25)
    assert roi_out[0].y == pytest.approx(0.20 + (100 / 600.0) * 0.60)


def test_registry_windows_and_linux_route_to_rapidocr(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr("core.backends.registry.sys.platform", "win32")
    monkeypatch.setattr(RapidOcrBackend, "is_available", lambda self: True)

    assert get_default_ocr_backend().name == "rapidocr"
    assert get_default_ocr_backend(preferred="rapidocr").name == "rapidocr"

    caps = list_ocr_capabilities()
    assert caps["platform"] == "win32"
    assert caps["active_backend"] == "rapidocr"
    assert caps["active_mode"] == "rapidocr_json:ppocrv4_mobile"
    assert "windows_winrt" not in caps["backends"]

    monkeypatch.setattr(RapidOcrBackend, "is_available", lambda self: False)
    with pytest.raises(RuntimeError, match="rapidocr"):
        get_default_ocr_backend()


def test_rapidocr_backend_renders_pdf_and_maps_rois(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    pdf_path = tmp_path / "scan_demo.pdf"
    doc = pymupdf.open()
    page = doc.new_page(width=500, height=700)
    page.insert_text((40, 60), "Chapter 1", fontsize=20)
    doc.save(str(pdf_path))
    doc.close()

    seen_b64: list[str] = []

    class _FakeWorker:
        def recognize_base64(self, img_b64: str) -> list[dict[str, Any]]:
            seen_b64.append(img_b64)
            return [{"box": [[10, 10], [100, 10], [100, 30], [10, 30]], "text": "Chapter 1", "score": 0.99}]

        def close(self) -> None:
            pass

    backend = RapidOcrBackend(max_workers=1)

    def _fake_ensure(desired_count: int) -> None:
        del desired_count
        if not backend._workers:
            w = _FakeWorker()
            backend._workers.append(w)  # type: ignore[arg-type]
            backend._worker_queue.put(w)  # type: ignore[arg-type]

    monkeypatch.setattr(backend, "_ensure_workers", _fake_ensure)
    res = backend.ocr_pages(pdf_path, [1], fast=True, rois=[(0.0, 0.0, 1.0, 0.25)])
    assert len(seen_b64) == 1 and len(seen_b64[0]) > 50
    assert [b.text for b in res[1]] == ["Chapter 1"]
    assert res[1][0].y < 0.25


def test_detect_toc_pages_uses_strip_probe_for_rapidocr_only(tmp_path: Path) -> None:
    from core.pdf_engine import FULL_PAGE_ROI, detect_toc_pages

    pdf_path = tmp_path / "probe_split.pdf"
    doc = pymupdf.open()
    for _ in range(6):
        doc.new_page(width=595, height=842)
    doc.save(str(pdf_path))
    doc.close()

    class _RecordingOcr:
        def __init__(self, name: str) -> None:
            self.name = name
            self.seen_rois: list[Any] = []

        def is_available(self) -> bool:
            return True

        def ocr_pages(self, pdf_path, pages, *, fast=False, languages=None, y_max=None, rois=None):  # noqa: ANN001, ANN202
            del pdf_path, fast, languages, y_max
            self.seen_rois.append(tuple(rois) if rois else None)
            out: dict[int, list[LineBox]] = {}
            for p in pages:
                if p == 3:
                    out[p] = [LineBox("Contents", 0.4, 0.1, 0.2, 0.03, page=p)]
                else:
                    out[p] = []
            return out

    rapid_mock = _RecordingOcr("rapidocr")
    detect_toc_pages(pdf_path, ocr_backend=rapid_mock)
    assert rapid_mock.seen_rois
    assert rapid_mock.seen_rois[0] == ((0.0, 0.0, 1.0, 0.28), (0.68, 0.28, 1.0, 1.0))

    apple_mock = _RecordingOcr("apple_vision")
    detect_toc_pages(pdf_path, ocr_backend=apple_mock)
    assert apple_mock.seen_rois
    assert apple_mock.seen_rois[0] == (FULL_PAGE_ROI,)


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
