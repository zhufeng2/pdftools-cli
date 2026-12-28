"""OpenAI-compatible opt-in LLM backend (default: Zhipu glm-4-flash; optional paid: Qwen DashScope / OpenAI)."""
from __future__ import annotations

import json
import random
import re
import threading
import time
from typing import Any, Callable, Sequence

import requests

from core.config import (
    PROVIDER_PRESETS,
    get_llm_base_url,
    get_llm_model,
    get_max_llm_tokens,
    get_provider_api_key,
    infer_llm_provider,
)
from core.models import LineBox, TocNode
from core.toc_parser import parse_roman

DEFAULT_BASE_URL = "https://open.bigmodel.cn/api/paas/v4/chat/completions"
DEFAULT_MODEL = "glm-4-flash"

# Default per-model concurrency caps.
MODEL_DEFAULT_CONCURRENCY: dict[str, int] = {
    "glm-4-flash": 5,
    "glm-4-flash-250414": 5,
    "glm-4-air": 5,
    "glm-4-plus": 5,
    "qwen3.8-flash": 5,
    "qwen3.7-flash": 5,
    "qwen-turbo": 5,
    "qwen-plus": 5,
    "qwen-max": 5,
}

# Zhipu BigModel rate-limit / concurrency / transient overload error codes.
_RETRYABLE_ZHIPU_CODES = frozenset({"1302", "1303", "1305", "429", "500", "502", "503", "504"})

_SEMAPHORE_LOCK = threading.Lock()
_MODEL_SEMAPHORES: dict[tuple[str, int], threading.Semaphore] = {}

_REFINE_SYSTEM_PROMPT = (
    "Parse book TOC lines (indent_tier|text or imgP x y xr text) into clean TOC entries.\n"
    "Rules: merge wrapped titles; drop running headers/footers/Contents/目录 banners; fix OCR typos; "
    "level 1=Part/Ch/Preface/Appendix/Ref, 2=1.1/附录A, 3=1.1.1 (no >+1 jump; year ranges like 2020-2025 are NOT section numbers); "
    "keep printed chapter/section numbers; page=int for Arabic (monotonic, <=total_pages, fix OCR spikes/missing '1') or lowercase Roman string like \"iv\".\n"
    "Output minified single-line JSON ONLY: {\"e\":[[level,\"title\",page],...]}"
)

DEFAULT_MAX_INPUT_TOKENS = 6000
_CJK_CHAR_RE = re.compile(r"[\u4e00-\u9fff]")


class TokenBudgetExceededError(RuntimeError):
    """Raised when an LLM request exceeds the configured input token threshold without confirmation."""


def _estimate_tokens(text: str) -> int:
    """CJK-aware token estimate (~1.0 tok/CJK char, ~0.35 tok/ASCII char)."""
    if not text:
        return 0
    cjk = len(_CJK_CHAR_RE.findall(text))
    other = len(text) - cjk
    return max(1, int(cjk * 1.0 + other * 0.35))

_POLISH_SYSTEM_PROMPT = (
    "Proofread book TOC lines (format: id|level|page|title; page prefixed 'r' is Roman).\n"
    "Fix obvious OCR typos (e.g. 买例->实例, 5言->引言, 政计->设计, corrupted math/Greek/optical symbols like μj/φ/P0,Q0/×) "
    "and obvious level jumps (>+1).\n"
    "Do NOT change valid pages; ONLY repair page if it breaks monotonic order or exceeds total_pages.\n"
    "Output minified single-line JSON ONLY containing ONLY modified items (omit unchanged items): "
    "{\"p\":[[id,level,page,\"fixed_title\"],...]} (use {\"p\":[]} if nothing needs fixing)."
)


def _get_model_semaphore(model: str, limit: int) -> threading.Semaphore:
    key = (model.lower(), max(1, limit))
    with _SEMAPHORE_LOCK:
        sem = _MODEL_SEMAPHORES.get(key)
        if sem is None:
            sem = threading.Semaphore(key[1])
            _MODEL_SEMAPHORES[key] = sem
        return sem


def _default_concurrency_for_model(model: str) -> int:
    low = model.strip().lower()
    return MODEL_DEFAULT_CONCURRENCY.get(low, 5)


def _extract_json_object(raw_text: str) -> dict[str, Any]:
    """Parse JSON object from LLM content, tolerating markdown code fences or stray wrapper prose."""
    text = raw_text.strip()
    if not text:
        raise ValueError("Empty LLM response content")

    # Strip ```json ... ``` fences if present
    fence_match = re.search(r"```(?:json)?\s*([\s\S]*?)```", text, re.IGNORECASE)
    if fence_match:
        text = fence_match.group(1).strip()

    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass

    # Fallback: locate outermost {...}
    start = text.find("{")
    end = text.rfind("}")
    if start != -1 and end > start:
        parsed = json.loads(text[start : end + 1])
        if isinstance(parsed, dict):
            return parsed

    raise ValueError(f"Could not extract valid JSON object from LLM response: {raw_text[:200]!r}")


def _extract_zhipu_error_code(resp: requests.Response) -> str | None:
    try:
        payload = resp.json()
    except Exception:
        return None
    if isinstance(payload, dict):
        err = payload.get("error")
        if isinstance(err, dict) and err.get("code") is not None:
            return str(err["code"])
        if payload.get("code") is not None:
            return str(payload["code"])
    return None


def _is_anomaly_node(nodes: Sequence[TocNode], idx: int, total_pages: int) -> bool:
    """Return True if node[idx] has an out-of-range or monotonicity-breaking book_page."""
    cur = nodes[idx]
    if cur.is_roman:
        return False
    bp = cur.book_page
    if bp is None or bp < 1 or bp > total_pages:
        return True
    prev_bp = next(
        (nodes[j].book_page for j in range(idx - 1, -1, -1) if not nodes[j].is_roman and nodes[j].book_page),
        None,
    )
    next_bp = next(
        (nodes[j].book_page for j in range(idx + 1, len(nodes)) if not nodes[j].is_roman and nodes[j].book_page),
        None,
    )
    if prev_bp is not None and bp < prev_bp:
        return True
    if next_bp is not None and bp > next_bp:
        return True
    return False


class GlmLlmBackend:
    """OpenAI-compatible opt-in LLM backend (default: Zhipu glm-4-flash; optional: Qwen DashScope / OpenAI)."""

    name = "glm"

    def __init__(
        self,
        api_key: str | None = None,
        base_url: str | None = None,
        model: str | None = None,
        provider: str | None = None,
        fallback_model: str | None = None,
        timeout: tuple[float, float] = (8.0, 60.0),
        max_concurrency: int | None = None,
        max_retries: int = 3,
        max_input_tokens: int | None = None,
        confirm_callback: Callable[[int, int, str], bool] | None = None,
        thinking: bool = False,
    ) -> None:
        self.provider = infer_llm_provider(provider=provider, model=model)
        self.name = self.provider
        self._api_key = api_key
        self._base_url = base_url or get_llm_base_url(provider=self.provider)
        self.model = (model or get_llm_model(provider=self.provider)).strip()
        self.fallback_model = fallback_model.strip() if fallback_model else None
        self._timeout = timeout
        self._max_concurrency = max_concurrency
        self._max_retries = max(0, int(max_retries))
        self._max_input_tokens = (
            max(0, int(max_input_tokens))
            if max_input_tokens is not None
            else get_max_llm_tokens(default=DEFAULT_MAX_INPUT_TOKENS)
        )
        self._confirm_callback = confirm_callback
        self._thinking = bool(thinking)
        self.last_model_used: str = self.model
        self.last_retry_count: int = 0
        self.last_usage: dict[str, int] = {}

    def _resolve_key(self) -> str | None:
        return self._api_key or get_provider_api_key(self.provider)

    def is_available(self) -> bool:
        return bool(self._resolve_key())

    def _call_chat_json(
        self,
        *,
        system_prompt: str,
        user_content: str,
        model: str,
        max_tokens: int = 4096,
    ) -> dict[str, Any]:
        api_key = self._resolve_key()
        if not api_key:
            preset = PROVIDER_PRESETS.get(self.provider, PROVIDER_PRESETS["glm"])
            env_hint = preset["env_keys"][0]
            cfg_hint = preset["cfg_keys"][0]
            raise RuntimeError(
                f"LLM API key for provider '{self.provider}' not configured. "
                f"Set {env_hint} or save {cfg_hint} in ~/.pdftools-cli.json"
            )

        est_in = _estimate_tokens(system_prompt) + _estimate_tokens(user_content)
        if self._max_input_tokens > 0 and est_in > self._max_input_tokens:
            approved = False
            if self._confirm_callback is not None:
                approved = bool(self._confirm_callback(est_in, self._max_input_tokens, model))
            if not approved:
                raise TokenBudgetExceededError(
                    f"Skipped LLM: estimated ~{est_in} input tokens exceeds threshold {self._max_input_tokens} "
                    f"(approve interactively, or pass --yes / --max-llm-tokens)"
                )

        conc = self._max_concurrency or _default_concurrency_for_model(model)
        sem = _get_model_semaphore(model, conc)

        payload: dict[str, Any] = {
            "model": model,
            "temperature": 0.0,
            "max_tokens": max_tokens,
            "response_format": {"type": "json_object"},
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_content},
            ],
        }
        low_model = model.lower()
        if self.provider == "qwen" and "qwen3" in low_model:
            payload["enable_thinking"] = self._thinking

        headers = {
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
        }

        last_exc: Exception | None = None
        retries = 0

        for attempt in range(self._max_retries + 1):
            with sem:
                try:
                    resp = requests.post(
                        self._base_url,
                        headers=headers,
                        json=payload,
                        timeout=self._timeout,
                    )
                except requests.RequestException as exc:
                    last_exc = exc
                    if attempt < self._max_retries:
                        retries += 1
                        time.sleep(min(8.0, 0.8 * (2**attempt) + random.uniform(0.0, 0.3)))
                        continue
                    raise

            err_code = _extract_zhipu_error_code(resp)
            if resp.status_code in (429, 500, 502, 503, 504) or (err_code in _RETRYABLE_ZHIPU_CODES):
                last_exc = RuntimeError(
                    f"GLM API rate/server limit (status={resp.status_code}, code={err_code}, model={model}): "
                    f"{resp.text[:240]}"
                )
                if attempt < self._max_retries:
                    retries += 1
                    time.sleep(min(10.0, 1.0 * (2**attempt) + random.uniform(0.1, 0.5)))
                    continue
                raise last_exc

            if resp.status_code >= 400:
                raise RuntimeError(
                    f"GLM API request error (status={resp.status_code}, code={err_code}, model={model}): "
                    f"{resp.text[:300]}"
                )

            body = resp.json()
            choices = body.get("choices") or []
            if not choices:
                raise RuntimeError(f"GLM API returned no choices (model={model}): {body}")
            msg = choices[0].get("message") or {}
            content = str(msg.get("content") or "").strip()
            try:
                parsed = _extract_json_object(content)
                self.last_model_used = model
                self.last_retry_count = retries
                raw_usage = body.get("usage") or {}
                if isinstance(raw_usage, dict):
                    self.last_usage = {
                        "prompt_tokens": int(raw_usage.get("prompt_tokens", 0) or 0),
                        "completion_tokens": int(raw_usage.get("completion_tokens", 0) or 0),
                        "total_tokens": int(raw_usage.get("total_tokens", 0) or 0),
                    }
                else:
                    self.last_usage = {}
                return parsed
            except (ValueError, json.JSONDecodeError) as exc:
                last_exc = exc
                if attempt < self._max_retries:
                    retries += 1
                    time.sleep(0.5)
                    continue
                raise

        assert last_exc is not None
        raise last_exc

    def _call_with_optional_fallback(
        self,
        *,
        system_prompt: str,
        user_content: str,
        max_tokens: int = 4096,
    ) -> dict[str, Any]:
        try:
            return self._call_chat_json(
                system_prompt=system_prompt,
                user_content=user_content,
                model=self.model,
                max_tokens=max_tokens,
            )
        except Exception:
            if self.fallback_model and self.fallback_model != self.model:
                return self._call_chat_json(
                    system_prompt=system_prompt,
                    user_content=user_content,
                    model=self.fallback_model,
                    max_tokens=max_tokens,
                )
            raise

    def _decode_refined_payload(self, parsed: dict[str, Any]) -> list[TocNode]:
        nodes: list[TocNode] = []

        # Compact tuple format: {"e": [[level, title, page_or_roman], ...]}
        compact_entries = parsed.get("e")
        if isinstance(compact_entries, list):
            for row in compact_entries:
                if not isinstance(row, list) or len(row) < 3:
                    continue
                try:
                    level = max(1, min(6, int(row[0])))
                except (TypeError, ValueError):
                    level = 1
                title = str(row[1]).strip()
                if not title:
                    continue
                raw_p = row[2]
                book_page: int | None = None
                is_roman = False
                roman_label = ""
                if isinstance(raw_p, int):
                    book_page = raw_p
                elif raw_p is not None:
                    sp = str(raw_p).strip()
                    if sp.isdigit():
                        book_page = int(sp)
                    else:
                        rv = parse_roman(sp)
                        if rv is not None:
                            book_page = rv
                            is_roman = True
                            roman_label = sp.lower()
                nodes.append(
                    TocNode(
                        level=level,
                        title=title,
                        book_page=book_page,
                        is_roman=is_roman,
                        roman_label=roman_label,
                    )
                )
            return nodes

        # Backward-compatible verbose format: {"entries": [{...}]}
        raw_entries = parsed.get("entries", [])
        for item in raw_entries:
            if not isinstance(item, dict):
                continue
            title = str(item.get("title", "")).strip()
            if not title:
                continue
            try:
                level = max(1, min(6, int(item.get("level", 1))))
            except (TypeError, ValueError):
                level = 1
            raw_bp = item.get("book_page")
            book_page = None
            if isinstance(raw_bp, int):
                book_page = raw_bp
            elif raw_bp is not None and str(raw_bp).strip().isdigit():
                book_page = int(str(raw_bp).strip())
            is_roman = bool(item.get("is_roman", False))
            roman_label = str(item.get("roman_label", "")).strip()
            nodes.append(
                TocNode(
                    level=level,
                    title=title,
                    book_page=book_page,
                    is_roman=is_roman,
                    roman_label=roman_label,
                )
            )
        return nodes

    def refine_compact_lines(
        self,
        compact_lines: Sequence[str],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Parse pre-assembled reading-order lines ('indent|text') with ~70% fewer input tokens than raw boxes."""
        user_content = (
            f"total_pages={total_pages}\n"
            + (f"hint={hint}\n" if hint else "")
            + "\n".join(compact_lines)
        )
        parsed = self._call_with_optional_fallback(
            system_prompt=_REFINE_SYSTEM_PROMPT,
            user_content=user_content,
        )
        return self._decode_refined_payload(parsed)

    def refine_toc_lines(
        self,
        lines: Sequence[LineBox],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        compact_lines = [
            f"img{b.page} {b.x:.2f} {b.y:.2f} {b.x_right:.2f} {b.text}"
            for b in lines
        ]
        user_content = (
            f"total_pages={total_pages}\n"
            + (f"hint={hint}\n" if hint else "")
            + "\n".join(compact_lines)
        )
        parsed = self._call_with_optional_fallback(
            system_prompt=_REFINE_SYSTEM_PROMPT,
            user_content=user_content,
        )
        return self._decode_refined_payload(parsed)

    def polish_toc_nodes(
        self,
        nodes: Sequence[TocNode],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Polish OCR typos & anomalous pages via ultra-compact sparse diff patches."""
        if not nodes:
            return []

        compact_rows: list[str] = []
        for idx, n in enumerate(nodes):
            if n.is_roman:
                pg_tok = f"r{n.roman_label or n.book_page or ''}"
            else:
                pg_tok = str(n.book_page if n.book_page is not None else "")
            compact_rows.append(f"{idx}|{n.level}|{pg_tok}|{n.title}")

        user_content = (
            f"total_pages={total_pages}\n"
            + (f"hint={hint}\n" if hint else "")
            + "\n".join(compact_rows)
        )
        parsed = self._call_with_optional_fallback(
            system_prompt=_POLISH_SYSTEM_PROMPT,
            user_content=user_content,
        )

        # Normalize either sparse patch {"p": [[id, level, page, title], ...]}
        # or full {"entries": [{"id": ..., "level": ..., "title": ..., "book_page": ...}]}
        patch_by_id: dict[int, tuple[int | None, Any, str]] = {}

        if isinstance(parsed.get("p"), list):
            for row in parsed["p"]:
                if not isinstance(row, list) or len(row) < 4:
                    continue
                try:
                    rid = int(row[0])
                except (TypeError, ValueError):
                    continue
                if not (0 <= rid < len(nodes)):
                    continue
                try:
                    rlvl: int | None = max(1, min(6, int(row[1])))
                except (TypeError, ValueError):
                    rlvl = None
                patch_by_id[rid] = (rlvl, row[2], str(row[3]).strip())
        elif isinstance(parsed.get("entries"), list):
            raw_entries = parsed["entries"]
            if len(raw_entries) < max(1, int(len(nodes) * 0.85)):
                return list(nodes)
            for item in raw_entries:
                if not isinstance(item, dict):
                    continue
                raw_id = item.get("id")
                try:
                    rid = int(raw_id)  # type: ignore[arg-type]
                except (TypeError, ValueError):
                    continue
                if not (0 <= rid < len(nodes)):
                    continue
                try:
                    rlvl = max(1, min(6, int(item.get("level", nodes[rid].level))))
                except (TypeError, ValueError):
                    rlvl = None
                patch_by_id[rid] = (rlvl, item.get("book_page"), str(item.get("title", "")).strip())
        else:
            return list(nodes)

        polished: list[TocNode] = []
        for idx, orig in enumerate(nodes):
            upd = patch_by_id.get(idx)
            if upd is None:
                polished.append(
                    TocNode(
                        level=orig.level,
                        title=orig.title,
                        book_page=orig.book_page,
                        pdf_page=orig.pdf_page,
                        pdf_end=orig.pdf_end,
                        is_absolute=orig.is_absolute,
                        is_roman=orig.is_roman,
                        roman_label=orig.roman_label,
                        source_page=orig.source_page,
                    )
                )
                continue

            new_lvl, cand_bp, cand_title = upd
            final_title = cand_title or orig.title
            final_level = new_lvl if new_lvl is not None else orig.level

            # Page-number anti-tamper lock: keep original book_page unless original was anomalous
            new_bp = orig.book_page
            if _is_anomaly_node(nodes, idx, total_pages):
                if isinstance(cand_bp, int) and 1 <= cand_bp <= total_pages:
                    new_bp = cand_bp
                elif isinstance(cand_bp, str) and cand_bp.strip().isdigit():
                    iv = int(cand_bp.strip())
                    if 1 <= iv <= total_pages:
                        new_bp = iv

            polished.append(
                TocNode(
                    level=final_level,
                    title=final_title,
                    book_page=new_bp,
                    pdf_page=orig.pdf_page if new_bp == orig.book_page else 0,
                    is_absolute=orig.is_absolute,
                    is_roman=orig.is_roman,
                    roman_label=orig.roman_label,
                    source_page=orig.source_page,
                )
            )
        return polished


OpenAICompatLlmBackend = GlmLlmBackend
