"""OpenAI-compatible opt-in LLM backend (default: Zhipu glm-4-flash; optional paid: Qwen DashScope / OpenAI)."""
from __future__ import annotations

from bisect import bisect_right
import copy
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
from core.toc_parser import parse_roman, valid_monotonic_indices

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
    "keep printed chapter/section numbers; page=int for Arabic (strictly non-decreasing, <=total_pages, fix OCR digit glitches esp. 7<->1 and split digits like '4 65'->465) or lowercase Roman string like \"iv\".\n"
    "Output minified single-line JSON ONLY: {\"e\":[[level,\"title\",page],...]}"
)

DEFAULT_MAX_INPUT_TOKENS = 6000
DEFAULT_MAX_EST_OUTPUT_TOKENS = 1500  # ~8-10s at ~150 tok/s; heavier rewrites require interactive confirmation or --yes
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
    "Fix obvious OCR typos (e.g. 买例->实例, 5言->引言, 政计->设计, corrupted math/Greek/optical symbols like μj/φ/P0,Q0/×), "
    "strip stray trailing page numbers inside titles, and fix obvious level jumps (>+1).\n"
    "Do NOT change valid pages; ONLY repair page if it breaks monotonic order or exceeds total_pages.\n"
    "Output minified single-line JSON ONLY containing ONLY modified items (omit unchanged items): "
    "{\"p\":[[id,level,page,\"fixed_title\"],...]} (use {\"p\":[]} if nothing needs fixing)."
)

_ANOMALY_REPAIR_SYSTEM_PROMPT = (
    "Repair ONLY lines marked FIX in a partial book TOC (OK lines are immutable valid anchors).\n"
    "Format: TAG id|level|page|title [lo..hi]\n"
    "Each FIX line has an OCR page error (misread digit, split leading digit left at end of title, or dropped digit). "
    "Infer the exact printed page inside [lo..hi] (non-decreasing across consecutive FIX lines) and strip any split page digit from title.\n"
    "Output minified single-line JSON ONLY: {\"p\":[[id,page,\"cleaned_title\"],...]} (use \"\" for title if unchanged)."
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

    raise ValueError("Could not extract valid JSON object from LLM response")


def _parse_strict_int(value: Any) -> int | None:
    """Parse strictly non-boolean integer or canonical ASCII decimal string."""
    if type(value) is int:
        return value
    if isinstance(value, str):
        s = value.strip()
        if s and s.isascii() and s.isdecimal():
            try:
                return int(s)
            except ValueError:
                return None
    return None


def _extract_zhipu_error_code(resp: requests.Response) -> str | None:
    try:
        payload = resp.json()
    except Exception:
        return None
    if isinstance(payload, dict):
        raw_code: Any = None
        err = payload.get("error")
        if isinstance(err, dict) and err.get("code") is not None:
            raw_code = err["code"]
        elif payload.get("code") is not None:
            raw_code = payload["code"]
        if raw_code is not None:
            code_str = str(raw_code).strip()
            if code_str.isascii() and code_str.isdecimal() and len(code_str) <= 12:
                return code_str
    return None


_valid_monotonic_indices = valid_monotonic_indices


def _is_anomaly_node(
    nodes: Sequence[TocNode],
    idx: int,
    total_pages: int,
    valid_indices: set[int] | None = None,
) -> bool:
    """Return True if node[idx] has an out-of-range or monotonicity-breaking book_page."""
    cur = nodes[idx]
    if cur.is_roman:
        return False
    bp = cur.book_page
    if bp is None or bp < 1 or bp > total_pages:
        return True
    valid = valid_indices if valid_indices is not None else _valid_monotonic_indices(nodes, total_pages)
    return idx not in valid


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
        est_output_tokens: int = 0,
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
        if any(ord(ch) < 32 or ord(ch) == 127 for ch in api_key):
            raise ValueError(f"Configured API key for provider '{self.provider}' contains invalid control characters")

        est_in = _estimate_tokens(system_prompt) + _estimate_tokens(user_content)
        if self._max_input_tokens > 0:
            out_cap = min(DEFAULT_MAX_EST_OUTPUT_TOKENS, max(600, self._max_input_tokens // 2))
            if est_in > self._max_input_tokens:
                approved = False
                if self._confirm_callback is not None:
                    approved = bool(self._confirm_callback(est_in, self._max_input_tokens, model))
                if not approved:
                    raise TokenBudgetExceededError(
                        f"Skipped LLM: estimated ~{est_in} input tokens exceeds threshold {self._max_input_tokens} "
                        f"(approve interactively, or pass --yes / --max-llm-tokens)"
                    )
            elif est_output_tokens > out_cap:
                approved = False
                if self._confirm_callback is not None:
                    approved = bool(self._confirm_callback(est_output_tokens, out_cap, model))
                if not approved:
                    est_sec = max(1, est_output_tokens // 150)
                    raise TokenBudgetExceededError(
                        f"Skipped slow LLM rewrite: estimated ~{est_output_tokens} output tokens (~{est_sec}s) "
                        f"exceeds unattended limit {out_cap} (approve interactively, or pass --yes)"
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

        parse_retries = 0
        usage_acc = {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0}
        self.last_usage = {}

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
                    if attempt < self._max_retries:
                        time.sleep(min(8.0, 0.8 * (2**attempt) + random.uniform(0.0, 0.3)))
                        continue
                    raise RuntimeError(
                        f"LLM transport error ({type(exc).__name__}) for provider={self.provider}, model={model}"
                    ) from None

            err_code = _extract_zhipu_error_code(resp)
            if resp.status_code in (429, 500, 502, 503, 504) or (err_code in _RETRYABLE_ZHIPU_CODES):
                if attempt < self._max_retries:
                    time.sleep(min(10.0, 1.0 * (2**attempt) + random.uniform(0.1, 0.5)))
                    continue
                raise RuntimeError(
                    f"LLM API rate/server limit (provider={self.provider}, status={resp.status_code}, "
                    f"code={err_code}, model={model})"
                )

            if resp.status_code >= 400:
                raise RuntimeError(
                    f"LLM API request error (provider={self.provider}, status={resp.status_code}, "
                    f"code={err_code}, model={model})"
                )

            body = resp.json()
            raw_usage = body.get("usage") or {}
            if isinstance(raw_usage, dict) and raw_usage:
                usage_acc["prompt_tokens"] += int(raw_usage.get("prompt_tokens", 0) or 0)
                usage_acc["completion_tokens"] += int(raw_usage.get("completion_tokens", 0) or 0)
                usage_acc["total_tokens"] += int(raw_usage.get("total_tokens", 0) or 0)
                self.last_usage = dict(usage_acc)
            self.last_model_used = model
            self.last_retry_count = attempt

            choices = body.get("choices") or []
            if not choices:
                raise RuntimeError(f"LLM API returned no choices (provider={self.provider}, model={model})")
            choice0 = choices[0]
            finish_reason = str(choice0.get("finish_reason") or "").strip().lower()
            msg = choice0.get("message") or {}
            content = str(msg.get("content") or "").strip()
            try:
                return _extract_json_object(content)
            except (ValueError, json.JSONDecodeError):
                if finish_reason == "length":
                    cur_cap = int(payload.get("max_tokens", max_tokens))
                    raise ValueError(
                        f"LLM output truncated at max_tokens={cur_cap} (finish_reason=length, model={model})"
                    ) from None
                if parse_retries < 1 and attempt < self._max_retries:
                    parse_retries += 1
                    time.sleep(0.5)
                    continue
                raise

        raise RuntimeError(f"LLM call exhausted retries (provider={self.provider}, model={model})")

    def _call_with_optional_fallback(
        self,
        *,
        system_prompt: str,
        user_content: str,
        max_tokens: int = 4096,
        est_output_tokens: int = 0,
    ) -> dict[str, Any]:
        try:
            return self._call_chat_json(
                system_prompt=system_prompt,
                user_content=user_content,
                model=self.model,
                max_tokens=max_tokens,
                est_output_tokens=est_output_tokens,
            )
        except TokenBudgetExceededError:
            raise
        except Exception:
            if self.fallback_model and self.fallback_model != self.model:
                return self._call_chat_json(
                    system_prompt=system_prompt,
                    user_content=user_content,
                    model=self.fallback_model,
                    max_tokens=max_tokens,
                    est_output_tokens=est_output_tokens,
                )
            raise

    def _decode_refined_payload(self, parsed: dict[str, Any]) -> list[TocNode]:
        raw_items: list[tuple[Any, Any, Any, bool, str, bool]] = []
        # Compact tuple format: {"e": [[level, title, page_or_roman], ...]}
        compact_entries = parsed.get("e")
        if isinstance(compact_entries, list):
            for row in compact_entries:
                if isinstance(row, list) and len(row) >= 3:
                    raw_items.append((row[0], row[1], row[2], False, "", True))
        else:
            # Backward-compatible verbose format: {"entries": [{...}]}
            for item in parsed.get("entries", []):
                if isinstance(item, dict):
                    raw_items.append(
                        (
                            item.get("level", 1),
                            item.get("title", ""),
                            item.get("book_page"),
                            bool(item.get("is_roman", False)),
                            str(item.get("roman_label", "")).strip(),
                            False,
                        )
                    )

        nodes: list[TocNode] = []
        for raw_lvl, raw_title, raw_p, is_roman, roman_label, infer_roman in raw_items:
            title = str(raw_title).strip()
            if not title:
                continue
            try:
                level = max(1, min(6, int(raw_lvl)))
            except (TypeError, ValueError):
                level = 1
            book_page: int | None = None
            if isinstance(raw_p, int):
                book_page = raw_p
            elif raw_p is not None:
                sp = str(raw_p).strip()
                if sp.isdigit():
                    book_page = int(sp)
                elif infer_roman:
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

    def _refine_lines_common(
        self,
        formatted_lines: Sequence[str],
        *,
        total_pages: int,
        hint: str,
        est_tokens_per_line: int,
    ) -> list[TocNode]:
        self.last_usage = {}
        user_content = (
            f"total_pages={total_pages}\n"
            + (f"hint={hint}\n" if hint else "")
            + "\n".join(formatted_lines)
        )
        parsed = self._call_with_optional_fallback(
            system_prompt=_REFINE_SYSTEM_PROMPT,
            user_content=user_content,
            max_tokens=8192,
            est_output_tokens=len(formatted_lines) * est_tokens_per_line,
        )
        return self._decode_refined_payload(parsed)

    def refine_compact_lines(
        self,
        compact_lines: Sequence[str],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Parse pre-assembled reading-order lines ('indent|text') with ~70% fewer input tokens than raw boxes."""
        return self._refine_lines_common(
            compact_lines,
            total_pages=total_pages,
            hint=hint,
            est_tokens_per_line=22,
        )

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
        return self._refine_lines_common(
            compact_lines,
            total_pages=total_pages,
            hint=hint,
            est_tokens_per_line=18,
        )

    def polish_toc_nodes(
        self,
        nodes: Sequence[TocNode],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Polish OCR typos & anomalous pages via ultra-compact sparse diff patches."""
        self.last_usage = {}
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
            est_output_tokens=len(nodes) * 8,
        )

        # Normalize either sparse patch {"p": [[id, level, page, title], ...]}
        # or full {"entries": [{"id": ..., "level": ..., "title": ..., "book_page": ...}]}
        patch_by_id: dict[int, tuple[int | None, Any, str]] = {}
        raw_patch_rows: list[tuple[Any, Any, Any, Any, bool]] = []
        if isinstance(parsed.get("p"), list):
            for row in parsed["p"]:
                if isinstance(row, list) and len(row) >= 4:
                    raw_patch_rows.append((row[0], row[1], row[2], row[3], False))
        elif isinstance(parsed.get("entries"), list):
            raw_entries = parsed["entries"]
            if len(raw_entries) < max(1, int(len(nodes) * 0.85)):
                return list(nodes)
            for item in raw_entries:
                if isinstance(item, dict):
                    raw_patch_rows.append((item.get("id"), item.get("level"), item.get("book_page"), item.get("title", ""), True))
        else:
            return list(nodes)

        for raw_id, raw_lvl_val, raw_bp_val, raw_title_val, default_orig_lvl in raw_patch_rows:
            rid = _parse_strict_int(raw_id)
            if rid is None or not (0 <= rid < len(nodes)):
                continue
            lvl_in = nodes[rid].level if (default_orig_lvl and raw_lvl_val is None) else raw_lvl_val
            raw_lvl = _parse_strict_int(lvl_in)
            rlvl: int | None = max(1, min(6, raw_lvl)) if raw_lvl is not None else None
            patch_by_id[rid] = (rlvl, raw_bp_val, str(raw_title_val).strip())

        valid_indices = _valid_monotonic_indices(nodes, total_pages)
        polished: list[TocNode] = []
        last_valid_bp: int | None = None
        for idx, orig in enumerate(nodes):
            node_copy = copy.copy(orig)
            upd = patch_by_id.get(idx)
            if upd is None:
                polished.append(node_copy)
                if idx in valid_indices and orig.book_page is not None:
                    last_valid_bp = orig.book_page
                continue

            new_lvl, cand_bp, cand_title = upd
            node_copy.title = cand_title or orig.title
            node_copy.level = new_lvl if new_lvl is not None else orig.level

            # Page-number anti-tamper lock: keep original book_page unless original was anomalous
            new_bp = orig.book_page
            if _is_anomaly_node(nodes, idx, total_pages, valid_indices):
                cand_val = _parse_strict_int(cand_bp)
                if cand_val is not None and 1 <= cand_val <= total_pages:
                    next_valid_bp = next(
                        (
                            nodes[j].book_page
                            for j in range(idx + 1, len(nodes))
                            if j in valid_indices and nodes[j].book_page is not None
                        ),
                        None,
                    )
                    lo = last_valid_bp if last_valid_bp is not None else 1
                    hi = next_valid_bp if next_valid_bp is not None else total_pages
                    if lo <= cand_val <= hi:
                        new_bp = cand_val
                        last_valid_bp = cand_val
            elif idx in valid_indices and orig.book_page is not None:
                last_valid_bp = orig.book_page

            node_copy.book_page = new_bp
            if new_bp != orig.book_page:
                node_copy.pdf_page = 0
                node_copy.pdf_end = 0
            polished.append(node_copy)
        return polished

    def repair_anomalous_nodes(
        self,
        nodes: Sequence[TocNode],
        *,
        total_pages: int,
        hint: str = "",
    ) -> list[TocNode]:
        """Send ONLY non-monotonic / out-of-range TOC rows plus +-2 valid neighbors to LLM for surgical repair."""
        self.last_usage = {}
        if not nodes or total_pages < 1:
            return list(nodes)

        valid_indices = valid_monotonic_indices(nodes, total_pages)
        anchors = sorted(valid_indices)
        bad_indices = [
            idx
            for idx, n in enumerate(nodes)
            if not n.is_roman and not n.is_absolute and (n.book_page is None or idx not in valid_indices)
        ]
        if not bad_indices:
            return list(nodes)

        bounds_by_idx: dict[int, tuple[int, int]] = {}
        selected: set[int] = set(bad_indices)
        for idx in bad_indices:
            pos = bisect_right(anchors, idx)
            lo = nodes[anchors[pos - 1]].book_page if pos > 0 else 1
            hi = nodes[anchors[pos]].book_page if pos < len(anchors) else total_pages
            assert lo is not None and hi is not None
            bounds_by_idx[idx] = (max(1, lo), min(total_pages, hi))
            selected.update(anchors[max(0, pos - 2) : pos + 2])

        rows: list[str] = []
        for idx in sorted(selected):
            n = nodes[idx]
            pg_str = str(n.book_page) if n.book_page is not None else ""
            if idx in valid_indices:
                rows.append(f"OK {idx}|{n.level}|{pg_str}|{n.title}")
            else:
                lo, hi = bounds_by_idx[idx]
                rows.append(f"FIX {idx}|{n.level}|{pg_str}|{n.title} [{lo}..{hi}]")

        user_content = (
            f"total_pages={total_pages}\n"
            + (f"hint={hint}\n" if hint else "")
            + "\n".join(rows)
        )
        parsed = self._call_with_optional_fallback(
            system_prompt=_ANOMALY_REPAIR_SYSTEM_PROMPT,
            user_content=user_content,
            max_tokens=2048,
            est_output_tokens=len(bad_indices) * 25,
        )

        raw_patches = parsed.get("p")
        if not isinstance(raw_patches, list):
            return list(nodes)

        bad_set = set(bad_indices)
        patch_by_id: dict[int, tuple[int | None, str]] = {}
        for row in raw_patches:
            if not isinstance(row, list) or len(row) < 2:
                continue
            rid = _parse_strict_int(row[0])
            if rid is None or rid not in bad_set:
                continue
            cand_bp = _parse_strict_int(row[1])
            cand_title = str(row[2]).strip() if len(row) >= 3 and row[2] is not None else ""
            patch_by_id[rid] = (cand_bp, cand_title)

        repaired: list[TocNode] = []
        last_bp = 1
        for idx, orig in enumerate(nodes):
            node_copy = copy.copy(orig)
            upd = None if idx in valid_indices else patch_by_id.get(idx)
            if upd is None:
                if idx in valid_indices and orig.book_page is not None:
                    last_bp = orig.book_page
                repaired.append(node_copy)
                continue

            cand_bp, cand_title = upd
            anchor_lo, anchor_hi = bounds_by_idx[idx]
            eff_lo = max(anchor_lo, last_bp) if anchor_lo <= last_bp <= anchor_hi else anchor_lo
            new_bp = orig.book_page
            if cand_bp is not None and eff_lo <= cand_bp <= anchor_hi and 1 <= cand_bp <= total_pages:
                new_bp = cand_bp
                last_bp = cand_bp

            if new_bp != orig.book_page:
                node_copy.book_page = new_bp
                node_copy.pdf_page = 0
                node_copy.pdf_end = 0
                if cand_title:
                    node_copy.title = cand_title
            repaired.append(node_copy)
        return repaired


OpenAICompatLlmBackend = GlmLlmBackend
