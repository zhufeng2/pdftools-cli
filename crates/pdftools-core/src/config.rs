use crate::models::{ConfigSummary, OcrStatus};
use crate::ocr::{OcrBackend, RapidOcrBackend};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_LLM_TOKENS: usize = 6000;

#[derive(Debug, Clone, Copy)]
pub struct ProviderPreset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub env_keys: &'static [&'static str],
    pub cfg_keys: &'static [&'static str],
}

pub const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        name: "glm",
        base_url: "https://open.bigmodel.cn/api/paas/v4/chat/completions",
        default_model: "glm-4-flash",
        env_keys: &["ZHIPU_API_KEY", "GLM_API_KEY", "BIGMODEL_API_KEY"],
        cfg_keys: &["zhipu_api_key", "glm_api_key"],
    },
    ProviderPreset {
        name: "qwen",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
        default_model: "qwen3.8-flash",
        env_keys: &["DASHSCOPE_API_KEY", "QWEN_API_KEY"],
        cfg_keys: &["dashscope_api_key", "qwen_api_key"],
    },
    ProviderPreset {
        name: "openai",
        base_url: "https://api.openai.com/v1/chat/completions",
        default_model: "gpt-4o-mini",
        env_keys: &["OPENAI_API_KEY"],
        cfg_keys: &["openai_api_key", "api_key"],
    },
];

pub fn provider_preset(provider: &str) -> Option<&'static ProviderPreset> {
    let low = provider.trim().to_ascii_lowercase();
    PROVIDER_PRESETS.iter().find(|p| p.name == low)
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(key)?;
    let s = raw.to_string_lossy();
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

pub fn home_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    if let Some(p) = non_empty_env_path("PDFTOOLS_CONFIG_DIR") {
        return p;
    }
    #[cfg(windows)]
    {
        if let Some(p) = non_empty_env_path("USERPROFILE") {
            return p;
        }
        if let (Some(d), Some(p)) = (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
            let mut pb = PathBuf::from(d);
            pb.push(p);
            return pb;
        }
    }
    if let Some(p) = non_empty_env_path("HOME") {
        return p;
    }
    if let Some(p) = non_empty_env_path("PDFTOOLS_CONFIG_DIR") {
        return p;
    }
    PathBuf::from(".")
}

fn resolve_config_path_with(config_dir_override: Option<&str>, home: &Path) -> PathBuf {
    if let Some(dir) = config_dir_override.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join(".pdftools-cli.json");
    }
    home.join(".pdftools-cli.json")
}

pub fn default_config_path() -> PathBuf {
    let override_dir = std::env::var("PDFTOOLS_CONFIG_DIR").ok();
    resolve_config_path_with(override_dir.as_deref(), &home_dir())
}

pub fn load_config_from(path: &Path) -> Result<Map<String, Value>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("读取配置文件失败 ({}): {e}", path.display())),
    };
    let val: Value =
        serde_json::from_str(&raw).map_err(|e| format!("解析配置文件失败 ({}): {e}", path.display()))?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(format!("配置文件格式无效 ({}): 需要 JSON 对象", path.display())),
    }
}

pub fn load_config() -> Result<Map<String, Value>, String> {
    load_config_from(&default_config_path())
}

pub fn save_config_to(data: &Map<String, Value>, path: &Path) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;

    let tmp_name = format!(
        ".pdftools-cli.{}.{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_path = parent.join(tmp_name);
    let body = serde_json::to_string_pretty(data)
        .map_err(|e| format!("序列化配置失败: {e}"))?
        + "\n";

    fs::write(&tmp_path, body).map_err(|e| format!("写入临时配置失败: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }

    #[cfg(windows)]
    {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("原子替换配置文件失败: {e}"));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

pub fn save_config(data: &Map<String, Value>) -> Result<PathBuf, String> {
    let path = default_config_path();
    save_config_to(data, &path)?;
    Ok(path)
}

pub fn get_api_key_from(provider: &str, cfg: &Map<String, Value>) -> Option<String> {
    let preset = provider_preset(provider)?;
    for env_name in preset.env_keys {
        if let Ok(v) = std::env::var(env_name) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    for key_name in preset.cfg_keys {
        if let Some(s) = cfg.get(*key_name).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

pub fn get_api_key(provider: &str) -> Option<String> {
    let cfg = load_config().unwrap_or_default();
    get_api_key_from(provider, &cfg)
}

pub fn get_default_llm_mode_from(cfg: &Map<String, Value>) -> String {
    if let Ok(v) = std::env::var("PDFTOOLS_LLM_MODE") {
        let s = v.trim().to_ascii_lowercase();
        if !s.is_empty() {
            return s;
        }
    }
    if let Some(s) = cfg.get("default_llm_mode").and_then(Value::as_str) {
        let low = s.trim().to_ascii_lowercase();
        if !low.is_empty() {
            return low;
        }
    }
    "off".to_owned()
}

pub fn get_max_llm_tokens_from(cfg: &Map<String, Value>) -> usize {
    if let Ok(v) = std::env::var("PDFTOOLS_MAX_LLM_TOKENS") {
        if let Ok(n) = v.trim().parse::<usize>() {
            return n;
        }
    }
    if let Some(n) = cfg.get("max_llm_tokens").and_then(Value::as_u64) {
        return n as usize;
    }
    DEFAULT_MAX_LLM_TOKENS
}

pub fn infer_provider_from(
    explicit_provider: Option<&str>,
    model: Option<&str>,
    cfg: &Map<String, Value>,
) -> String {
    if let Some(p) = explicit_provider.map(str::trim).filter(|s| !s.is_empty()) {
        return p.to_ascii_lowercase();
    }
    if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
        let low = m.to_ascii_lowercase();
        if low.starts_with("qwen") || low.starts_with("qwq") {
            return "qwen".to_owned();
        }
        if low.starts_with("glm") {
            return "glm".to_owned();
        }
        if low.starts_with("gpt-") || low.starts_with("o1") || low.starts_with("o3") || low.starts_with("o4") {
            return "openai".to_owned();
        }
    }
    if let Ok(env_p) = std::env::var("PDFTOOLS_LLM_PROVIDER") {
        let low = env_p.trim().to_ascii_lowercase();
        if !low.is_empty() {
            return low;
        }
    }
    if let Some(s) = cfg.get("llm_provider").and_then(Value::as_str) {
        let low = s.trim().to_ascii_lowercase();
        if !low.is_empty() {
            return low;
        }
    }
    for cand in ["glm", "qwen", "openai"] {
        if get_api_key_from(cand, cfg).is_some() {
            return cand.to_owned();
        }
    }
    "glm".to_owned()
}

pub fn get_llm_model_from(provider: &str, cfg: &Map<String, Value>) -> String {
    let low = provider.trim().to_ascii_lowercase();
    let (env_keys, cfg_keys): (&[&str], &[&str]) = match low.as_str() {
        "qwen" => (
            &["DASHSCOPE_MODEL", "QWEN_MODEL", "PDFTOOLS_LLM_MODEL"],
            &["qwen_model", "dashscope_model"],
        ),
        "openai" => (
            &["OPENAI_MODEL", "PDFTOOLS_LLM_MODEL"],
            &["openai_model", "llm_model"],
        ),
        _ => (
            &["ZHIPU_MODEL", "GLM_MODEL", "PDFTOOLS_LLM_MODEL"],
            &["zhipu_model", "llm_model"],
        ),
    };
    for e in env_keys {
        if let Ok(v) = std::env::var(e) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    for k in cfg_keys {
        if let Some(s) = cfg.get(*k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    provider_preset(&low)
        .map(|p| p.default_model.to_owned())
        .unwrap_or_else(|| "glm-4-flash".to_owned())
}

pub fn get_llm_base_url_from(provider: &str, cfg: &Map<String, Value>) -> String {
    let low = provider.trim().to_ascii_lowercase();
    let (env_keys, cfg_keys): (&[&str], &[&str]) = match low.as_str() {
        "qwen" => (
            &["DASHSCOPE_BASE_URL", "QWEN_BASE_URL", "PDFTOOLS_LLM_BASE_URL"],
            &["qwen_base_url", "dashscope_base_url"],
        ),
        "openai" => (
            &["OPENAI_BASE_URL", "PDFTOOLS_LLM_BASE_URL"],
            &["openai_base_url", "llm_base_url"],
        ),
        _ => (
            &["ZHIPU_BASE_URL", "GLM_BASE_URL", "PDFTOOLS_LLM_BASE_URL"],
            &["zhipu_base_url", "llm_base_url"],
        ),
    };
    for e in env_keys {
        if let Ok(v) = std::env::var(e) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    for k in cfg_keys {
        if let Some(s) = cfg.get(*k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    provider_preset(&low)
        .map(|p| p.base_url.to_owned())
        .unwrap_or_else(|| "https://open.bigmodel.cn/api/paas/v4/chat/completions".to_owned())
}

pub fn save_full_settings(
    provider: &str,
    api_key: Option<&str>,
    model: Option<&str>,
    base_url: Option<&str>,
    default_llm_mode: Option<&str>,
) -> Result<PathBuf, String> {
    let preset = provider_preset(provider)
        .ok_or_else(|| format!("未知 LLM 提供商: {provider}"))?;
    let mut cfg = load_config()?;
    cfg.insert("llm_provider".to_owned(), Value::String(preset.name.to_owned()));

    if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.insert(preset.cfg_keys[0].to_owned(), Value::String(k.to_owned()));
    }
    if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
        let model_key = match preset.name {
            "qwen" => "qwen_model",
            "openai" => "openai_model",
            _ => "zhipu_model",
        };
        cfg.insert(model_key.to_owned(), Value::String(m.to_owned()));
    }
    if let Some(url) = base_url.map(str::trim).filter(|s| !s.is_empty()) {
        let url_key = match preset.name {
            "qwen" => "qwen_base_url",
            "openai" => "openai_base_url",
            _ => "zhipu_base_url",
        };
        cfg.insert(url_key.to_owned(), Value::String(url.to_owned()));
    }
    if let Some(mode) = default_llm_mode.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.insert(
            "default_llm_mode".to_owned(),
            Value::String(mode.to_ascii_lowercase()),
        );
    }

    save_config(&cfg)
}

pub fn set_provider_config(
    provider: &str,
    api_key: Option<&str>,
    model: Option<&str>,
    default_llm_mode: Option<&str>,
) -> Result<PathBuf, String> {
    save_full_settings(provider, api_key, model, None, default_llm_mode)
}

pub fn summarize_config() -> ConfigSummary {
    let path = default_config_path();
    let cfg = load_config_from(&path).unwrap_or_default();
    let mut configured = HashMap::new();
    for preset in PROVIDER_PRESETS {
        configured.insert(
            preset.name.to_owned(),
            get_api_key_from(preset.name, &cfg).is_some(),
        );
    }
    let prov = infer_provider_from(None, None, &cfg);
    let model = get_llm_model_from(&prov, &cfg);
    let default_base_url = get_llm_base_url_from(&prov, &cfg);
    let ocr_backend = RapidOcrBackend::new(None);
    let ocr_exe = ocr_backend.resolved_exe();
    let ocr_avail = ocr_backend.is_available();
    let ocr = OcrStatus {
        available: ocr_avail,
        active_backend: if ocr_avail {
            Some("rapidocr".to_owned())
        } else {
            None
        },
        active_mode: ocr_backend.describe_mode(),
        exe_path: ocr_exe.map(|p| p.display().to_string()),
    };

    ConfigSummary {
        config_path: path.display().to_string(),
        default_llm_mode: get_default_llm_mode_from(&cfg),
        default_provider: prov,
        default_model: model,
        default_base_url,
        max_llm_tokens: get_max_llm_tokens_from(&cfg),
        configured,
        ocr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_inference() {
        let dir = std::env::temp_dir().join(format!("pdftools_cfg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join(".pdftools-cli.json");

        let mut map = Map::new();
        map.insert("llm_provider".into(), Value::String("qwen".into()));
        map.insert("dashscope_api_key".into(), Value::String("sk-test".into()));
        map.insert("qwen_model".into(), Value::String("qwen3.8-flash".into()));
        map.insert("default_llm_mode".into(), Value::String("polish-scanned".into()));

        save_config_to(&map, &path).unwrap();
        let loaded = load_config_from(&path).unwrap();
        assert_eq!(get_default_llm_mode_from(&loaded), "polish-scanned");
        assert_eq!(infer_provider_from(None, None, &loaded), "qwen");
        assert_eq!(get_llm_model_from("qwen", &loaded), "qwen3.8-flash");
        assert_eq!(loaded.get("dashscope_api_key").and_then(Value::as_str), Some("sk-test"));
        assert!(get_llm_base_url_from("qwen", &loaded).contains("dashscope"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_dir_override_resolves_custom_path() {
        let home = PathBuf::from("/fallback/home");
        assert_eq!(
            resolve_config_path_with(Some("  /data/user/0/com.inkmark.pdf/files  "), &home),
            PathBuf::from("/data/user/0/com.inkmark.pdf/files").join(".pdftools-cli.json")
        );
        assert_eq!(
            resolve_config_path_with(Some("   "), &home),
            home.join(".pdftools-cli.json")
        );
        assert_eq!(
            resolve_config_path_with(None, &home),
            home.join(".pdftools-cli.json")
        );
    }
}
