use crate::config::{
    get_api_key_from, get_llm_base_url_from, get_llm_model_from, infer_provider_from, load_config,
};
use crate::models::TocNode;
use crate::toc_parser::parse_roman;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

/// Ensure an OpenAI-compatible Base URL ends with `/chat/completions` (unless it
/// already targets a `/completions` endpoint).
pub fn normalize_chat_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let low = trimmed.to_ascii_lowercase();
    if low.ends_with("/chat/completions") || low.ends_with("/completions") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

fn build_http_agent(connect_secs: u64, read_secs: u64) -> Result<ureq::Agent, String> {
    let builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(connect_secs))
        .timeout_read(Duration::from_secs(read_secs))
        .try_proxy_from_env(true);

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let builder = {
        let tls = native_tls::TlsConnector::new()
            .map_err(|e| format!("初始化系统 TLS 失败: {e}"))?;
        builder.tls_connector(std::sync::Arc::new(tls))
    };

    Ok(builder.build())
}

pub fn format_http_error(code: u16, body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let msg = val
            .pointer("/error/message")
            .and_then(Value::as_str)
            .or_else(|| val.get("message").and_then(Value::as_str))
            .or_else(|| val.get("msg").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let err_code = val
            .pointer("/error/code")
            .and_then(Value::as_str)
            .or_else(|| val.get("code").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(m) = msg {
            let summary: String = m.chars().take(180).collect();
            return match err_code {
                Some(ec) if !summary.contains(ec) => format!("HTTP {code} ({ec}): {summary}"),
                _ => format!("HTTP {code}: {summary}"),
            };
        }
    }
    if trimmed.is_empty() {
        format!("HTTP {code}")
    } else {
        format!("HTTP {code}: {}", trimmed.chars().take(180).collect::<String>())
    }
}

const POLISH_SYSTEM_PROMPT: &str = "Proofread book TOC lines (format: id|level|page|title; page prefixed 'r' is Roman).\n\
Fix obvious OCR typos, strip stray trailing page numbers inside titles, and fix obvious level jumps (>+1).\n\
Do NOT change valid pages; ONLY repair page if it breaks monotonic order or exceeds total_pages.\n\
Output minified single-line JSON ONLY containing ONLY modified items: {\"p\":[[id,level,page,\"fixed_title\"],...]} (use {\"p\":[]} if nothing needs fixing).";

const REFINE_SYSTEM_PROMPT: &str = "Parse book TOC lines (indent_tier|text) into clean TOC entries.\n\
Rules: merge wrapped titles; drop running headers/footers/Contents banners; fix OCR typos; \
level 1=Part/Ch/Preface/Appendix/Ref, 2=1.1, 3=1.1.1 (no >+1 jump; year ranges like 2020-2025 are NOT section numbers); \
page=int for Arabic (strictly non-decreasing, <=total_pages) or lowercase Roman string like \"iv\".\n\
Output minified single-line JSON ONLY: {\"e\":[[level,\"title\",page],...]}";

pub struct LlmClient {
    pub provider: String,
    pub model: String,
    base_url: String,
    api_key: Option<String>,
    pub last_usage: HashMap<String, u64>,
}

impl LlmClient {
    pub fn from_config(provider: Option<&str>, model: Option<&str>) -> Self {
        let cfg = load_config().unwrap_or_default();
        Self::from_config_map(provider, model, &cfg)
    }

    pub fn from_config_map(
        provider: Option<&str>,
        model: Option<&str>,
        cfg: &serde_json::Map<String, Value>,
    ) -> Self {
        let prov = infer_provider_from(provider, model, cfg);
        let mdl = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| get_llm_model_from(&prov, cfg));
        let base_url = normalize_chat_url(&get_llm_base_url_from(&prov, cfg));
        let api_key = get_api_key_from(&prov, cfg);
        Self {
            provider: prov,
            model: mdl,
            base_url,
            api_key,
            last_usage: HashMap::new(),
        }
    }

    pub fn is_available(&self) -> bool {
        self.api_key.as_ref().is_some_and(|k| !k.is_empty())
    }

    pub fn with_override(
        provider: &str,
        base_url: &str,
        model: &str,
        api_key: Option<String>,
    ) -> Self {
        let cfg = load_config().unwrap_or_default();
        let resolved_key = api_key
            .filter(|k| !k.trim().is_empty())
            .or_else(|| get_api_key_from(provider, &cfg));
        let raw_url = if base_url.trim().is_empty() {
            get_llm_base_url_from(provider, &cfg)
        } else {
            base_url.trim().to_owned()
        };
        let resolved_url = normalize_chat_url(&raw_url);
        let resolved_model = if model.trim().is_empty() {
            get_llm_model_from(provider, &cfg)
        } else {
            model.trim().to_owned()
        };
        Self {
            provider: provider.trim().to_ascii_lowercase(),
            model: resolved_model,
            base_url: resolved_url,
            api_key: resolved_key,
            last_usage: HashMap::new(),
        }
    }

    pub fn test_connection(&self) -> Result<String, String> {
        let key = self
            .api_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .ok_or_else(|| format!("未配置 {} API Key", self.provider))?;
        let url = normalize_chat_url(&self.base_url);
        if url.is_empty() {
            return Err("API Base URL 为空".to_owned());
        }

        let mut payload = json!({
            "model": self.model,
            "messages": [
                { "role": "user", "content": "Reply OK" }
            ],
            "max_tokens": 8,
            "temperature": 0.0
        });
        if self.model.to_ascii_lowercase().starts_with("qwen3") {
            payload["enable_thinking"] = Value::Bool(false);
        }

        let agent = build_http_agent(8, 15)?;

        let t0 = std::time::Instant::now();
        let resp = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {key}"))
            .set("Content-Type", "application/json")
            .send_json(payload);

        match resp {
            Ok(r) => {
                let status = r.status();
                let _ = r.into_string();
                Ok(format!(
                    "连接成功 (HTTP {status} · {} · {} ms)",
                    self.model,
                    t0.elapsed().as_millis()
                ))
            }
            Err(ureq::Error::Status(code, r)) => {
                let txt = r.into_string().unwrap_or_default();
                Err(format_http_error(code, &txt))
            }
            Err(e) => Err(format!("连接失败: {e}")),
        }
    }

    fn chat_json(&mut self, system: &str, user: &str) -> Result<Value, String> {
        let key = self
            .api_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .ok_or_else(|| format!("未配置 {} API Key", self.provider))?;
        let url = normalize_chat_url(&self.base_url);
        if url.is_empty() {
            return Err("API Base URL 为空".to_owned());
        }

        let mut payload = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user }
            ],
            "temperature": 0.1
        });
        if self.model.to_ascii_lowercase().starts_with("qwen3") {
            payload["enable_thinking"] = Value::Bool(false);
        }

        let agent = build_http_agent(10, 60)?;

        let mut last_err = String::new();
        for attempt in 0..3 {
            let resp = agent
                .post(&url)
                .set("Authorization", &format!("Bearer {key}"))
                .set("Content-Type", "application/json")
                .send_json(payload.clone());

            match resp {
                Ok(r) => {
                    let body: Value = r
                        .into_json()
                        .map_err(|e| format!("解析 LLM HTTP 响应 JSON 失败: {e}"))?;
                    if let Some(usage) = body.get("usage").and_then(Value::as_object) {
                        for k in ["prompt_tokens", "completion_tokens", "total_tokens"] {
                            if let Some(v) = usage.get(k).and_then(Value::as_u64) {
                                *self.last_usage.entry(k.to_owned()).or_insert(0) += v;
                            }
                        }
                    }
                    let content = body
                        .pointer("/choices/0/message/content")
                        .and_then(Value::as_str)
                        .ok_or_else(|| "LLM 响应缺少 choices[0].message.content".to_owned())?;
                    return extract_json_object(content);
                }
                Err(ureq::Error::Status(code, r)) => {
                    let txt = r.into_string().unwrap_or_default();
                    last_err = format!("LLM {}", format_http_error(code, &txt));
                    let retryable = matches!(code, 429 | 500 | 502 | 503 | 504)
                        || txt.contains("1302")
                        || txt.contains("1303")
                        || txt.contains("1305");
                    if !retryable || attempt == 2 {
                        return Err(last_err);
                    }
                    std::thread::sleep(Duration::from_millis(400 * (1 << attempt)));
                }
                Err(e) => {
                    last_err = format!("LLM 请求失败: {e}");
                    if attempt == 2 {
                        return Err(last_err);
                    }
                    std::thread::sleep(Duration::from_millis(400 * (1 << attempt)));
                }
            }
        }
        Err(last_err)
    }

    pub fn polish_toc_nodes(
        &mut self,
        nodes: &[TocNode],
        total_pages: usize,
        hint: &str,
    ) -> Result<Vec<TocNode>, String> {
        let mut lines = Vec::with_capacity(nodes.len());
        for (i, n) in nodes.iter().enumerate() {
            let p_tok = if n.is_roman {
                format!("r{}", n.roman_label)
            } else {
                n.book_page.map(|v| v.to_string()).unwrap_or_else(|| "1".to_owned())
            };
            lines.push(format!("{i}|{}|{p_tok}|{}", n.level, n.title));
        }
        let user = format!("total_pages={total_pages}; hint={hint}\n{}", lines.join("\n"));
        let obj = self.chat_json(POLISH_SYSTEM_PROMPT, &user)?;
        apply_polish_patch(nodes, &obj, total_pages)
    }

    pub fn refine_compact_lines(
        &mut self,
        compact_lines: &[String],
        total_pages: usize,
        hint: &str,
    ) -> Result<Vec<TocNode>, String> {
        let user = format!(
            "total_pages={total_pages}; hint={hint}\n{}",
            compact_lines.join("\n")
        );
        let obj = self.chat_json(REFINE_SYSTEM_PROMPT, &user)?;
        parse_refine_entries(&obj, total_pages)
    }
}

pub fn extract_json_object(raw: &str) -> Result<Value, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("LLM 返回内容为空".to_owned());
    }
    let stripped = if let Some(start) = text.find("```") {
        let rest = &text[start + 3..];
        let body = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        if let Some(end) = body.find("```") {
            body[..end].trim()
        } else {
            text
        }
    } else {
        text
    };

    if let Ok(v) = serde_json::from_str::<Value>(stripped) {
        if v.is_object() {
            return Ok(v);
        }
    }
    if let (Some(s), Some(e)) = (stripped.find('{'), stripped.rfind('}')) {
        if e > s {
            let v: Value = serde_json::from_str(&stripped[s..=e])
                .map_err(|err| format!("提取 LLM JSON 对象失败: {err}"))?;
            if v.is_object() {
                return Ok(v);
            }
        }
    }
    Err("未能从 LLM 响应中提取有效 JSON 对象".to_owned())
}

pub fn apply_polish_patch(
    nodes: &[TocNode],
    patch_obj: &Value,
    total_pages: usize,
) -> Result<Vec<TocNode>, String> {
    let mut out = nodes.to_vec();
    let Some(items) = patch_obj.get("p").and_then(Value::as_array) else {
        return Ok(out);
    };
    for item in items {
        let Some(arr) = item.as_array() else { continue };
        if arr.len() < 4 {
            continue;
        }
        let Some(idx) = arr[0].as_u64().map(|v| v as usize) else {
            continue;
        };
        if idx >= out.len() {
            continue;
        }
        if let Some(lvl) = arr[1].as_u64() {
            out[idx].level = (lvl as usize).clamp(1, 6);
        }
        if let Some(title) = arr[3].as_str() {
            let clean = title.trim();
            if !clean.is_empty() {
                out[idx].title = clean.to_owned();
            }
        }
        // Only allow LLM page repair if current page is invalid/out-of-range
        let cur_bp = out[idx].book_page.unwrap_or(0);
        let cur_valid = out[idx].is_roman
            || if out[idx].pdf_page != 0 {
                out[idx].pdf_page >= 1 && out[idx].pdf_page as usize <= total_pages
            } else {
                cur_bp >= 1 && cur_bp as usize <= total_pages
            };
        if !cur_valid {
            if let Some(p) = arr[2].as_i64() {
                if (1..=100_000).contains(&p) {
                    out[idx].book_page = Some(p as i32);
                }
            }
        }
    }
    Ok(out)
}

pub fn parse_refine_entries(obj: &Value, _total_pages: usize) -> Result<Vec<TocNode>, String> {
    let Some(items) = obj.get("e").and_then(Value::as_array) else {
        return Err("LLM refine 响应缺少 'e' 数组".to_owned());
    };
    let mut out = Vec::new();
    for item in items {
        let Some(arr) = item.as_array() else { continue };
        if arr.len() < 3 {
            continue;
        }
        let level = arr[0].as_u64().unwrap_or(1).clamp(1, 6) as usize;
        let title = arr[1].as_str().unwrap_or("").trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let (book_page, is_roman, roman_label) = match &arr[2] {
            Value::Number(n) => {
                let Some(p) = n.as_i64() else {
                    continue;
                };
                if !(1..=100_000).contains(&p) {
                    continue;
                }
                (Some(p as i32), false, String::new())
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if let Some(rv) = parse_roman(trimmed, 80) {
                    (Some(rv), true, trimmed.to_ascii_lowercase())
                } else if let Ok(p) = trimmed.parse::<i32>() {
                    if !(1..=100_000).contains(&p) {
                        continue;
                    }
                    (Some(p), false, String::new())
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        out.push(TocNode {
            level,
            title,
            book_page,
            pdf_page: 0,
            pdf_end: 0,
            is_absolute: false,
            is_roman,
            roman_label,
            source_page: 0,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_diff_polish_and_page_lock() {
        let nodes = vec![
            TocNode { level: 1, title: "第1章 5言".into(), book_page: Some(1), ..Default::default() },
            TocNode { level: 2, title: "1.1 买例".into(), book_page: Some(5), ..Default::default() },
            TocNode { level: 2, title: "1.2 越界".into(), book_page: Some(999), ..Default::default() },
        ];
        let raw = "```json\n{\"p\":[[0,1,42,\"第1章 引言\"],[2,2,12,\"1.2 修正\"]]}\n```";
        let obj = extract_json_object(raw).unwrap();
        let patched = apply_polish_patch(&nodes, &obj, 100).unwrap();
        assert_eq!(patched[0].title, "第1章 引言");
        assert_eq!(patched[0].book_page, Some(1), "valid page must stay locked");
        assert_eq!(patched[1].title, "1.1 买例");
        assert_eq!(patched[2].title, "1.2 修正");
        assert_eq!(patched[2].book_page, Some(12), "invalid page should be repaired");
    }

    #[test]
    fn normalize_chat_url_and_http_error_formatting() {
        assert_eq!(
            normalize_chat_url("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_url("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_url("https://open.bigmodel.cn/api/paas/v4/chat/completions/"),
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        assert_eq!(
            normalize_chat_url("https://example.com/v1/completions"),
            "https://example.com/v1/completions"
        );
        assert_eq!(normalize_chat_url("   "), "");

        let err = format_http_error(
            400,
            r#"{"error":{"code":"ModelNotFound","message":"The model `qwen3.8-flash` does not exist."}}"#,
        );
        assert_eq!(
            err,
            "HTTP 400 (ModelNotFound): The model `qwen3.8-flash` does not exist."
        );
    }

    #[test]
    fn parse_refine_entries_preserves_book_page_above_total_pages_for_negative_offset() {
        let obj = json!({
            "e": [
                [1, "Chapter 5 Excerpt", 120],
                [2, "5.1 Sub", "125"],
                [1, "Invalid Zero", 0]
            ]
        });
        let entries = parse_refine_entries(&obj, 100).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].book_page, Some(120));
        assert_eq!(entries[1].book_page, Some(125));
    }
}
