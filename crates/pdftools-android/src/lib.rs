use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use pdftools_core::config::{
    get_api_key_from, get_default_llm_mode_from, get_llm_base_url_from, get_llm_model_from,
    get_max_llm_tokens_from, infer_provider_from, load_config_from, provider_preset,
    save_config_to, PROVIDER_PRESETS,
};
use pdftools_core::models::{AutoOptions, ConfigSummary, OcrStatus, TocNode};
use pdftools_core::service::PdfTocService;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
struct BridgeEnvelope<T: Serialize> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AutoOptionsDto {
    pub output_path: Option<String>,
    pub offset: Option<i32>,
    pub toc_pages: Option<[usize; 2]>,
    pub llm_mode: Option<String>,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub max_llm_tokens: Option<usize>,
    pub dry_run: bool,
    pub force: bool,
    pub write_page_labels: bool,
    pub config_dir: Option<String>,
}

#[derive(Debug, Serialize)]
struct SaveConfigPayload {
    config_path: String,
    provider: String,
}

#[derive(Debug, Serialize)]
struct TestLlmPayload {
    message: String,
}

fn ok_json<T: Serialize>(data: T) -> String {
    serde_json::to_string(&BridgeEnvelope {
        ok: true,
        data: Some(data),
        error: None,
    })
    .unwrap_or_else(|e| err_json(format!("JSON serialization failed: {e}")))
}

fn err_json(msg: impl Into<String>) -> String {
    serde_json::to_string(&BridgeEnvelope::<Value> {
        ok: false,
        data: None,
        error: Some(msg.into()),
    })
    .unwrap_or_else(|_| r#"{"ok":false,"error":"internal serialization error"}"#.to_owned())
}

fn opt_non_empty(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn validate_config_dir(raw: Option<&str>) -> Result<Option<&str>, String> {
    let Some(dir) = raw.and_then(opt_non_empty) else {
        return Ok(None);
    };
    if dir.contains('\0') {
        return Err("配置目录包含非法 NUL 字符".to_owned());
    }
    Ok(Some(dir))
}

fn config_file_in_dir(config_dir: &str) -> PathBuf {
    Path::new(config_dir).join(".pdftools-cli.json")
}

// =============================================================================
// Pure-Rust testable JSON dispatchers
// =============================================================================

pub fn dispatch_inspect(path: &str) -> String {
    let Some(p) = opt_non_empty(path) else {
        return err_json("PDF 路径不能为空");
    };
    match PdfTocService::inspect(Path::new(p)) {
        Ok(info) => ok_json(info),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_outline(path: &str, max_level: Option<usize>) -> String {
    let Some(p) = opt_non_empty(path) else {
        return err_json("PDF 路径不能为空");
    };
    match PdfTocService::outline(Path::new(p), max_level) {
        Ok(info) => ok_json(info),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_auto(path: &str, options_json: &str) -> String {
    let Some(p) = opt_non_empty(path) else {
        return err_json("PDF 路径不能为空");
    };
    let dto: AutoOptionsDto = if options_json.trim().is_empty() {
        AutoOptionsDto::default()
    } else {
        match serde_json::from_str(options_json) {
            Ok(v) => v,
            Err(e) => return err_json(format!("解析识别参数失败: {e}")),
        }
    };

    let config_dir = match validate_config_dir(dto.config_dir.as_deref()) {
        Ok(v) => v.map(str::to_owned),
        Err(e) => return err_json(e),
    };

    let opts = AutoOptions {
        output_path: dto.output_path.filter(|s| !s.trim().is_empty()),
        offset: dto.offset,
        toc_pages: dto.toc_pages.map(|[s, e]| (s, e)),
        llm_mode: dto.llm_mode.filter(|s| !s.trim().is_empty()),
        llm_provider: dto.llm_provider.filter(|s| !s.trim().is_empty()),
        llm_model: dto.llm_model.filter(|s| !s.trim().is_empty()),
        max_llm_tokens: dto.max_llm_tokens,
        dry_run: dto.dry_run,
        force: dto.force,
        write_page_labels: dto.write_page_labels,
        config_dir,
    };

    match PdfTocService::auto(Path::new(p), &opts) {
        Ok(report) => ok_json(report),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_write_nodes(
    path: &str,
    output_path: Option<&str>,
    nodes_json: &str,
    offset: i32,
    write_page_labels: bool,
    roman_start: Option<i32>,
) -> String {
    let Some(p) = opt_non_empty(path) else {
        return err_json("PDF 路径不能为空");
    };
    let mut nodes: Vec<TocNode> = match serde_json::from_str(nodes_json) {
        Ok(v) => v,
        Err(e) => return err_json(format!("解析目录节点 JSON 失败: {e}")),
    };
    if nodes.is_empty() {
        return err_json("目录条目不能为空");
    }
    let out = output_path.and_then(opt_non_empty).map(Path::new);
    match PdfTocService::write_nodes_to(
        Path::new(p),
        out,
        &mut nodes,
        offset,
        write_page_labels,
        roman_start,
    ) {
        Ok(info) => ok_json(info),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_audit(path: &str) -> String {
    let Some(p) = opt_non_empty(path) else {
        return err_json("PDF 路径不能为空");
    };
    match PdfTocService::audit_file(Path::new(p)) {
        Ok(report) => ok_json(report),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_split(path: &str, level: usize, out_dir: Option<&str>) -> String {
    let Some(p) = opt_non_empty(path) else {
        return err_json("PDF 路径不能为空");
    };
    let lvl = level.clamp(1, 6);
    let out = out_dir.and_then(opt_non_empty).map(Path::new);
    match PdfTocService::split(Path::new(p), lvl, out) {
        Ok(report) => ok_json(report),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_config_show(config_dir: &str) -> String {
    let dir = match validate_config_dir(Some(config_dir)) {
        Ok(Some(d)) => d,
        Ok(None) => return ok_json(PdfTocService::config_show()),
        Err(e) => return err_json(e),
    };
    let path = config_file_in_dir(dir);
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
    let summary = ConfigSummary {
        config_path: path.display().to_string(),
        default_llm_mode: get_default_llm_mode_from(&cfg),
        default_provider: prov,
        default_model: model,
        default_base_url,
        max_llm_tokens: get_max_llm_tokens_from(&cfg),
        configured,
        ocr: OcrStatus {
            available: false,
            active_backend: None,
            active_mode: Some("android-native".to_owned()),
            exe_path: None,
        },
    };
    ok_json(summary)
}

pub fn dispatch_save_llm_settings(
    config_dir: &str,
    provider: &str,
    api_key: Option<&str>,
    model: Option<&str>,
    base_url: Option<&str>,
    default_llm_mode: Option<&str>,
) -> String {
    let dir = match validate_config_dir(Some(config_dir)) {
        Ok(Some(d)) => d,
        Ok(None) => {
            return match PdfTocService::save_full_llm_settings(
                provider,
                api_key.and_then(opt_non_empty),
                model.and_then(opt_non_empty),
                base_url.and_then(opt_non_empty),
                default_llm_mode.and_then(opt_non_empty),
            ) {
                Ok(saved) => ok_json(SaveConfigPayload {
                    config_path: saved.display().to_string(),
                    provider: provider.trim().to_ascii_lowercase(),
                }),
                Err(e) => err_json(e),
            };
        }
        Err(e) => return err_json(e),
    };

    let Some(preset) = provider_preset(provider) else {
        return err_json(format!("未知 LLM 提供商: {provider}"));
    };
    let path = config_file_in_dir(dir);
    let mut cfg = match load_config_from(&path) {
        Ok(c) => c,
        Err(e) => return err_json(e),
    };

    cfg.insert(
        "llm_provider".to_owned(),
        Value::String(preset.name.to_owned()),
    );
    if let Some(k) = api_key.and_then(opt_non_empty) {
        cfg.insert(preset.cfg_keys[0].to_owned(), Value::String(k.to_owned()));
    }
    if let Some(m) = model.and_then(opt_non_empty) {
        let model_key = match preset.name {
            "qwen" => "qwen_model",
            "openai" => "openai_model",
            _ => "zhipu_model",
        };
        cfg.insert(model_key.to_owned(), Value::String(m.to_owned()));
    }
    if let Some(url) = base_url.and_then(opt_non_empty) {
        let url_key = match preset.name {
            "qwen" => "qwen_base_url",
            "openai" => "openai_base_url",
            _ => "zhipu_base_url",
        };
        cfg.insert(url_key.to_owned(), Value::String(url.to_owned()));
    }
    if let Some(mode) = default_llm_mode.and_then(opt_non_empty) {
        cfg.insert(
            "default_llm_mode".to_owned(),
            Value::String(mode.to_ascii_lowercase()),
        );
    }

    match save_config_to(&cfg, &path) {
        Ok(()) => ok_json(SaveConfigPayload {
            config_path: path.display().to_string(),
            provider: preset.name.to_owned(),
        }),
        Err(e) => err_json(e),
    }
}

pub fn dispatch_test_llm_connection(
    provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
) -> String {
    let key = api_key.and_then(opt_non_empty).map(str::to_owned);
    match PdfTocService::test_llm_connection(provider.trim(), base_url.trim(), model.trim(), key) {
        Ok(message) => ok_json(TestLlmPayload { message }),
        Err(e) => err_json(e),
    }
}

// =============================================================================
// JNI Helpers & Entrypoints (com.inkmark.pdf.engine.NativePdfBridge)
// =============================================================================

fn get_jstring(env: &mut JNIEnv, input: &JString) -> Result<String, String> {
    if input.is_null() {
        return Ok(String::new());
    }
    env.get_string(input)
        .map(Into::into)
        .map_err(|e| format!("JNI 字符串读取失败: {e}"))
}

fn to_jstring(env: &JNIEnv, value: &str) -> jstring {
    env.new_string(value)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn run_jni_json<F>(env: &mut JNIEnv, f: F) -> jstring
where
    F: FnOnce(&mut JNIEnv) -> Result<String, String>,
{
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut *env)));
    let json = match result {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => err_json(e),
        Err(_) => err_json("Native engine panic"),
    };
    to_jstring(env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeInspect<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let path_str = get_jstring(env, &path)?;
        Ok(dispatch_inspect(&path_str))
    })
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeOutline<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    max_level: jint,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let path_str = get_jstring(env, &path)?;
        let lvl = if max_level > 0 {
            Some(max_level as usize)
        } else {
            None
        };
        Ok(dispatch_outline(&path_str, lvl))
    })
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeAuto<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    options_json: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let path_str = get_jstring(env, &path)?;
        let opts_str = get_jstring(env, &options_json)?;
        Ok(dispatch_auto(&path_str, &opts_str))
    })
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeWriteNodes<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    output_path: JString<'local>,
    nodes_json: JString<'local>,
    offset: jint,
    write_page_labels: jboolean,
    roman_start: jint,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let path_str = get_jstring(env, &path)?;
        let out_str = get_jstring(env, &output_path)?;
        let nodes_str = get_jstring(env, &nodes_json)?;
        let roman = if roman_start > 0 {
            Some(roman_start)
        } else {
            None
        };
        Ok(dispatch_write_nodes(
            &path_str,
            opt_non_empty(&out_str),
            &nodes_str,
            offset,
            write_page_labels != 0,
            roman,
        ))
    })
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeAudit<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let path_str = get_jstring(env, &path)?;
        Ok(dispatch_audit(&path_str))
    })
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeSplit<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    level: jint,
    out_dir: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let path_str = get_jstring(env, &path)?;
        let out_str = get_jstring(env, &out_dir)?;
        let lvl = if level > 0 { level as usize } else { 1 };
        Ok(dispatch_split(&path_str, lvl, opt_non_empty(&out_str)))
    })
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeConfigShow<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config_dir: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let dir_str = get_jstring(env, &config_dir)?;
        Ok(dispatch_config_show(&dir_str))
    })
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeSaveLlmSettings<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config_dir: JString<'local>,
    provider: JString<'local>,
    api_key: JString<'local>,
    model: JString<'local>,
    base_url: JString<'local>,
    default_llm_mode: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let dir_str = get_jstring(env, &config_dir)?;
        let prov_str = get_jstring(env, &provider)?;
        let key_str = get_jstring(env, &api_key)?;
        let model_str = get_jstring(env, &model)?;
        let url_str = get_jstring(env, &base_url)?;
        let mode_str = get_jstring(env, &default_llm_mode)?;
        Ok(dispatch_save_llm_settings(
            &dir_str,
            &prov_str,
            opt_non_empty(&key_str),
            opt_non_empty(&model_str),
            opt_non_empty(&url_str),
            opt_non_empty(&mode_str),
        ))
    })
}

#[no_mangle]
pub extern "system" fn Java_com_inkmark_pdf_engine_NativePdfBridge_nativeTestLlmConnection<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    provider: JString<'local>,
    base_url: JString<'local>,
    model: JString<'local>,
    api_key: JString<'local>,
) -> jstring {
    run_jni_json(&mut env, |env| {
        let prov_str = get_jstring(env, &provider)?;
        let url_str = get_jstring(env, &base_url)?;
        let model_str = get_jstring(env, &model)?;
        let key_str = get_jstring(env, &api_key)?;
        Ok(dispatch_test_llm_connection(
            &prov_str,
            &url_str,
            &model_str,
            opt_non_empty(&key_str),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::{Content, Operation};
    use lopdf::{Dictionary, Document, Object, Stream, StringFormat};

    fn make_temp_dir(label: &str) -> PathBuf {
        static TEST_DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TEST_DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "pdftools_android_{label}_{}_{seq}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn create_sample_pdf(path: &Path, page_count: usize) {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ]));
        let resources_id = doc.add_object(Dictionary::from_iter(vec![(
            "Font",
            Object::Dictionary(Dictionary::from_iter(vec![(
                "F1",
                Object::Reference(font_id),
            )])),
        )]));

        let mut kids = Vec::new();
        for p in 1..=page_count {
            let text = format!("Chapter {p} Sample PDF Page Content {p}");
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(14)]),
                    Operation::new("Td", vec![Object::Integer(72), Object::Integer(720)]),
                    Operation::new(
                        "Tj",
                        vec![Object::String(text.into_bytes(), StringFormat::Literal)],
                    ),
                    Operation::new("ET", vec![]),
                ],
            };
            let content_id =
                doc.add_object(Stream::new(Dictionary::new(), content.encode().unwrap()));
            let page_id = doc.add_object(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Page".to_vec())),
                ("Parent", Object::Reference(pages_id)),
                (
                    "MediaBox",
                    Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
                ),
                ("Resources", Object::Reference(resources_id)),
                ("Contents", Object::Reference(content_id)),
            ]));
            kids.push(Object::Reference(page_id));
        }

        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Count", Object::Integer(kids.len() as i64)),
                ("Kids", Object::Array(kids)),
            ])),
        );
        let catalog_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(catalog_id));
        doc.save(path).expect("save sample pdf");
    }

    #[test]
    fn dispatch_inspect_write_outline_audit_and_split_roundtrip() {
        let dir = make_temp_dir("pdf_roundtrip");
        let src_pdf = dir.join("sample.pdf");
        let out_pdf = dir.join("sample_written.pdf");
        let split_dir = dir.join("split_out");
        create_sample_pdf(&src_pdf, 6);

        let inspect_raw = dispatch_inspect(src_pdf.to_str().unwrap());
        let inspect_v: Value = serde_json::from_str(&inspect_raw).unwrap();
        assert_eq!(inspect_v["ok"], Value::Bool(true));
        assert_eq!(inspect_v["data"]["total_pages"], Value::from(6));

        let nodes = vec![
            TocNode {
                level: 1,
                title: "Chapter 1 Intro".to_owned(),
                book_page: Some(1),
                pdf_page: 2,
                pdf_end: 4,
                ..Default::default()
            },
            TocNode {
                level: 2,
                title: "1.1 Details".to_owned(),
                book_page: Some(2),
                pdf_page: 3,
                pdf_end: 4,
                ..Default::default()
            },
            TocNode {
                level: 1,
                title: "Chapter 2 Practice".to_owned(),
                book_page: Some(4),
                pdf_page: 5,
                pdf_end: 6,
                ..Default::default()
            },
        ];
        let nodes_json = serde_json::to_string(&nodes).unwrap();

        let write_raw = dispatch_write_nodes(
            src_pdf.to_str().unwrap(),
            Some(out_pdf.to_str().unwrap()),
            &nodes_json,
            1,
            true,
            None,
        );
        let write_v: Value = serde_json::from_str(&write_raw).unwrap();
        assert_eq!(write_v["ok"], Value::Bool(true), "write failed: {write_raw}");
        assert_eq!(write_v["data"]["bookmark_count"], Value::from(3));

        let outline_raw = dispatch_outline(out_pdf.to_str().unwrap(), None);
        let outline_v: Value = serde_json::from_str(&outline_raw).unwrap();
        assert_eq!(outline_v["ok"], Value::Bool(true));
        assert_eq!(outline_v["data"]["count"], Value::from(3));

        let audit_raw = dispatch_audit(out_pdf.to_str().unwrap());
        let audit_v: Value = serde_json::from_str(&audit_raw).unwrap();
        assert_eq!(audit_v["ok"], Value::Bool(true));
        assert_eq!(audit_v["data"]["healthy"], Value::Bool(true));

        let split_raw = dispatch_split(
            out_pdf.to_str().unwrap(),
            1,
            Some(split_dir.to_str().unwrap()),
        );
        let split_v: Value = serde_json::from_str(&split_raw).unwrap();
        assert_eq!(split_v["ok"], Value::Bool(true), "split failed: {split_raw}");
        assert_eq!(split_v["data"]["chapters_created"], Value::from(2));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_config_save_and_show_roundtrip() {
        let dir = make_temp_dir("config");
        let dir_str = dir.to_str().unwrap();

        let save_raw = dispatch_save_llm_settings(
            dir_str,
            "qwen",
            Some("sk-android-test-key"),
            Some("qwen3.8-flash"),
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"),
            Some("polish-scanned"),
        );
        let save_v: Value = serde_json::from_str(&save_raw).unwrap();
        assert_eq!(save_v["ok"], Value::Bool(true), "save failed: {save_raw}");
        assert_eq!(save_v["data"]["provider"], Value::from("qwen"));

        let show_raw = dispatch_config_show(dir_str);
        let show_v: Value = serde_json::from_str(&show_raw).unwrap();
        assert_eq!(show_v["ok"], Value::Bool(true));
        assert_eq!(show_v["data"]["default_provider"], Value::from("qwen"));
        assert_eq!(show_v["data"]["default_model"], Value::from("qwen3.8-flash"));
        assert_eq!(
            show_v["data"]["default_llm_mode"],
            Value::from("polish-scanned")
        );
        assert_eq!(show_v["data"]["configured"]["qwen"], Value::Bool(true));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_errors_are_structured_json() {
        let bad_inspect: Value = serde_json::from_str(&dispatch_inspect("")).unwrap();
        assert_eq!(bad_inspect["ok"], Value::Bool(false));
        assert!(bad_inspect["error"].as_str().is_some());

        let bad_auto: Value =
            serde_json::from_str(&dispatch_auto("/nonexistent.pdf", "{invalid json")).unwrap();
        assert_eq!(bad_auto["ok"], Value::Bool(false));

        let bad_nodes: Value =
            serde_json::from_str(&dispatch_write_nodes("/a.pdf", None, "[]", 0, false, None))
                .unwrap();
        assert_eq!(bad_nodes["ok"], Value::Bool(false));

        let nul_show: Value = serde_json::from_str(&dispatch_config_show("bad\0dir")).unwrap();
        assert_eq!(nul_show["ok"], Value::Bool(false));

        let nul_save: Value = serde_json::from_str(&dispatch_save_llm_settings(
            "bad\0dir", "qwen", None, None, None, None,
        ))
        .unwrap();
        assert_eq!(nul_save["ok"], Value::Bool(false));

        let nul_auto: Value = serde_json::from_str(&dispatch_auto(
            "/nonexistent.pdf",
            r#"{"config_dir":"bad\u0000dir"}"#,
        ))
        .unwrap();
        assert_eq!(nul_auto["ok"], Value::Bool(false));
    }

    #[test]
    fn dispatch_config_dirs_are_isolated_without_env_mutation() {
        let dir_a = make_temp_dir("iso_a");
        let dir_b = make_temp_dir("iso_b");
        let env_before = std::env::var("PDFTOOLS_CONFIG_DIR").ok();

        let save_a: Value = serde_json::from_str(&dispatch_save_llm_settings(
            dir_a.to_str().unwrap(),
            "qwen",
            Some("test-key-a"),
            Some("qwen-plus"),
            None,
            Some("always"),
        ))
        .unwrap();
        assert_eq!(save_a["ok"], Value::Bool(true));

        let show_b: Value =
            serde_json::from_str(&dispatch_config_show(dir_b.to_str().unwrap())).unwrap();
        assert_eq!(show_b["ok"], Value::Bool(true));
        assert_eq!(show_b["data"]["configured"]["qwen"], Value::Bool(false));
        assert_eq!(std::env::var("PDFTOOLS_CONFIG_DIR").ok(), env_before);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
