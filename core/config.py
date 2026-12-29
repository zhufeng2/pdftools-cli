"""Local user configuration management (~/.pdftools-cli.json)."""
from __future__ import annotations

import json
import os
import stat
import tempfile
from pathlib import Path
from typing import Any

CONFIG_PATH = Path.home() / ".pdftools-cli.json"


def load_config(path: Path | None = None) -> dict[str, Any]:
    """Load JSON configuration, enforcing owner-only 0600 permissions on POSIX without following symlinks."""
    target = path or CONFIG_PATH
    try:
        if os.name == "posix":
            flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
            fd = os.open(str(target), flags)
            try:
                st = os.fstat(fd)
                if stat.S_IMODE(st.st_mode) != 0o600:
                    os.fchmod(fd, 0o600)
                with os.fdopen(fd, "r", encoding="utf-8") as fh:
                    fd = -1
                    raw = fh.read()
            finally:
                if fd >= 0:
                    os.close(fd)
        else:
            raw = target.read_text(encoding="utf-8")
    except FileNotFoundError:
        return {}
    data = json.loads(raw)
    if not isinstance(data, dict):
        raise ValueError(f"Invalid config format in {target}: expected JSON object")
    return data


def save_config(data: dict[str, Any], path: Path | None = None) -> Path:
    """Atomically write JSON configuration with owner-only permissions (0600)."""
    target = path or CONFIG_PATH
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".pdftools-cli.", suffix=".tmp", dir=str(target.parent))
    tmp_path = Path(tmp_name)
    try:
        os.chmod(tmp_path, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(data, fh, ensure_ascii=False, indent=2)
            fh.write("\n")
        os.replace(tmp_path, target)
        os.chmod(target, 0o600)
    finally:
        if tmp_path.exists():
            tmp_path.unlink()
    return target


PROVIDER_PRESETS: dict[str, dict[str, Any]] = {
    "glm": {
        "base_url": "https://open.bigmodel.cn/api/paas/v4/chat/completions",
        "default_model": "glm-4-flash",
        "env_keys": ("ZHIPU_API_KEY", "GLM_API_KEY", "BIGMODEL_API_KEY"),
        "cfg_keys": ("zhipu_api_key", "glm_api_key"),
    },
    "qwen": {
        "base_url": "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
        "default_model": "qwen3.8-flash",
        "env_keys": ("DASHSCOPE_API_KEY", "QWEN_API_KEY"),
        "cfg_keys": ("dashscope_api_key", "qwen_api_key"),
    },
    "openai": {
        "base_url": "https://api.openai.com/v1/chat/completions",
        "default_model": "gpt-4o-mini",
        "env_keys": ("OPENAI_API_KEY",),
        "cfg_keys": ("openai_api_key", "api_key"),
    },
}


def get_default_llm_mode(default: str = "off", config_path: Path | None = None) -> str:
    """Return personal default LLM mode from PDFTOOLS_LLM_MODE or ~/.pdftools-cli.json (public default: off)."""
    env_mode = os.environ.get("PDFTOOLS_LLM_MODE", "").strip().lower()
    if env_mode:
        return env_mode
    cfg = load_config(config_path)
    val = cfg.get("default_llm_mode")
    if isinstance(val, str) and val.strip():
        return val.strip().lower()
    return default


def get_max_llm_tokens(default: int = 6000, config_path: Path | None = None) -> int:
    """Return soft input-token confirmation threshold (0 disables prompt)."""
    env_val = os.environ.get("PDFTOOLS_MAX_LLM_TOKENS", "").strip()
    if env_val:
        if not env_val.isdecimal():
            raise ValueError(f"Invalid PDFTOOLS_MAX_LLM_TOKENS: {env_val!r}")
        return int(env_val)
    cfg = load_config(config_path)
    if "max_llm_tokens" in cfg and cfg["max_llm_tokens"] is not None:
        val = cfg["max_llm_tokens"]
        if type(val) is not int or val < 0:
            raise ValueError(f"Invalid max_llm_tokens in config: expected non-negative int, got {val!r}")
        return val
    return default


def get_ocr_backend(default: str = "auto", config_path: Path | None = None) -> str:
    """Return preferred OS-native local OCR backend ('auto', 'apple', 'winrt')."""
    env_val = os.environ.get("PDFTOOLS_OCR_BACKEND", "").strip().lower()
    if env_val:
        return env_val
    cfg = load_config(config_path)
    val = cfg.get("ocr_backend")
    if isinstance(val, str) and val.strip():
        return val.strip().lower()
    return default


def infer_llm_provider(
    provider: str | None = None,
    model: str | None = None,
    config_path: Path | None = None,
) -> str:
    """Resolve LLM provider from explicit flag, model prefix, env var, or local config (default: glm)."""
    if provider and provider.strip():
        return provider.strip().lower()
    if model and model.strip():
        low = model.strip().lower()
        if low.startswith("qwen") or low.startswith("qwq"):
            return "qwen"
        if low.startswith("glm"):
            return "glm"
        if low.startswith(("gpt-", "o1", "o3", "o4")):
            return "openai"
    env_prov = os.environ.get("PDFTOOLS_LLM_PROVIDER", "").strip().lower()
    if env_prov:
        return env_prov
    cfg = load_config(config_path)
    val = cfg.get("llm_provider")
    if isinstance(val, str) and val.strip():
        return val.strip().lower()
    # Auto-pick the first provider that actually has a configured key (e.g. user ran `config set-key qwen`)
    for cand in ("glm", "qwen", "openai"):
        if get_provider_api_key(cand, config_path=config_path):
            return cand
    return "glm"


def get_provider_api_key(provider: str = "glm", config_path: Path | None = None) -> str | None:
    """Return API key for the requested provider strictly from local env vars or ~/.pdftools-cli.json."""
    prov_key = provider.strip().lower()
    if prov_key not in PROVIDER_PRESETS:
        raise ValueError(f"Unknown LLM provider {provider!r}; choose from {', '.join(sorted(PROVIDER_PRESETS))}")
    preset = PROVIDER_PRESETS[prov_key]
    for env_name in preset["env_keys"]:
        env_key = os.environ.get(env_name, "").strip()
        if env_key:
            return env_key
    cfg = load_config(config_path)
    for key_name in preset["cfg_keys"]:
        val = cfg.get(key_name)
        if isinstance(val, str) and val.strip():
            return val.strip()
    return None


def get_zhipu_api_key(config_path: Path | None = None) -> str | None:
    """Return Zhipu BigModel (GLM) API key from env vars or local config file."""
    return get_provider_api_key("glm", config_path=config_path)


def get_llm_model(
    default: str | None = None,
    *,
    provider: str = "glm",
    config_path: Path | None = None,
) -> str:
    """Return configured model name for the requested provider."""
    preset = PROVIDER_PRESETS.get(provider.lower(), PROVIDER_PRESETS["glm"])
    if provider.lower() == "qwen":
        env_names = ("DASHSCOPE_MODEL", "QWEN_MODEL", "PDFTOOLS_LLM_MODEL")
        cfg_names = ("qwen_model", "dashscope_model")
    elif provider.lower() == "glm":
        env_names = ("ZHIPU_MODEL", "GLM_MODEL", "PDFTOOLS_LLM_MODEL")
        cfg_names = ("zhipu_model", "llm_model")
    else:
        env_names = ("OPENAI_MODEL", "PDFTOOLS_LLM_MODEL")
        cfg_names = ("openai_model", "llm_model")

    for env_name in env_names:
        val = os.environ.get(env_name, "").strip()
        if val:
            return val
    cfg = load_config(config_path)
    for key_name in cfg_names:
        val = cfg.get(key_name)
        if isinstance(val, str) and val.strip():
            return val.strip()
    return default or str(preset["default_model"])


def get_llm_base_url(
    default: str | None = None,
    *,
    provider: str = "glm",
    config_path: Path | None = None,
) -> str:
    """Return configured OpenAI-compatible chat completions URL for the requested provider."""
    preset = PROVIDER_PRESETS.get(provider.lower(), PROVIDER_PRESETS["glm"])
    if provider.lower() == "qwen":
        env_names = ("DASHSCOPE_BASE_URL", "QWEN_BASE_URL", "PDFTOOLS_LLM_BASE_URL")
        cfg_names = ("qwen_base_url", "dashscope_base_url")
    elif provider.lower() == "glm":
        env_names = ("ZHIPU_BASE_URL", "GLM_BASE_URL", "PDFTOOLS_LLM_BASE_URL")
        cfg_names = ("zhipu_base_url", "llm_base_url")
    else:
        env_names = ("OPENAI_BASE_URL", "PDFTOOLS_LLM_BASE_URL")
        cfg_names = ("openai_base_url", "llm_base_url")

    for env_name in env_names:
        val = os.environ.get(env_name, "").strip()
        if val:
            return val
    cfg = load_config(config_path)
    for key_name in cfg_names:
        val = cfg.get(key_name)
        if isinstance(val, str) and val.strip():
            return val.strip()
    return default or str(preset["base_url"])
