use crate::config::home_dir;
use crate::models::{LineBox, OcrStatus, Roi, FULL_PAGE_ROI};
use crate::pdf_io::{crop_roi_to_jpeg_base64, encode_image_to_jpeg_base64, PdfDoc};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_OCR_INIT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_OCR_REQ_TIMEOUT_MS: u64 = 60_000;

fn ocr_init_timeout() -> Duration {
    let ms = std::env::var("PDFTOOLS_OCR_INIT_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v >= 50)
        .unwrap_or(DEFAULT_OCR_INIT_TIMEOUT_MS);
    Duration::from_millis(ms)
}

fn ocr_req_timeout() -> Duration {
    let ms = std::env::var("PDFTOOLS_OCR_REQ_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v >= 50)
        .unwrap_or(DEFAULT_OCR_REQ_TIMEOUT_MS);
    Duration::from_millis(ms)
}

pub trait OcrBackend: Send + Sync {
    fn name(&self) -> &str;
    fn is_available(&self) -> bool;
    fn prewarm(&self) {}
    fn ocr_pages(
        &self,
        doc: &PdfDoc,
        pages: &[usize],
        rois: &[Roi],
        fast: bool,
    ) -> Result<HashMap<usize, Vec<LineBox>>, String>;
}

/// Create the preferred platform OCR backend.
/// - macOS: native Apple Vision (`VNRecognizeTextRequest`, zero external deps) unless
///   `PDFTOOLS_RAPIDOCR_EXE` is explicitly overridden and valid.
/// - Windows/Linux: `RapidOcrBackend` (lazy; no subprocess spawned unless `ocr_pages` or `prewarm` runs).
pub fn default_ocr_backend(cancel: Option<Arc<AtomicBool>>) -> Option<Box<dyn OcrBackend>> {
    #[cfg(target_os = "macos")]
    {
        if std::env::var("PDFTOOLS_RAPIDOCR_EXE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            let rapid = RapidOcrBackend::new_with_cancel(None, cancel.clone());
            if rapid.is_available() {
                return Some(Box::new(rapid));
            }
        }
        Some(Box::new(
            crate::macos_vision_ocr::AppleVisionOcrBackend::new(cancel),
        ))
    }

    #[cfg(not(target_os = "macos"))]
    {
        let rapid = RapidOcrBackend::new_with_cancel(None, cancel);
        if rapid.is_available() {
            Some(Box::new(rapid))
        } else {
            None
        }
    }
}

pub fn describe_ocr_status() -> OcrStatus {
    #[cfg(target_os = "macos")]
    {
        if std::env::var("PDFTOOLS_RAPIDOCR_EXE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            let rapid = RapidOcrBackend::new(None);
            if rapid.is_available() {
                return OcrStatus {
                    available: true,
                    active_backend: Some("rapidocr".to_owned()),
                    active_mode: rapid.describe_mode(),
                    exe_path: rapid.resolved_exe().map(|p| p.display().to_string()),
                };
            }
        }
        OcrStatus {
            available: true,
            active_backend: Some("apple_vision".to_owned()),
            active_mode: Some("macos-vision:zh+en".to_owned()),
            exe_path: Some("Vision.framework (built-in)".to_owned()),
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let ocr_backend = RapidOcrBackend::new(None);
        let ocr_exe = ocr_backend.resolved_exe();
        let ocr_avail = ocr_backend.is_available();
        OcrStatus {
            available: ocr_avail,
            active_backend: if ocr_avail {
                Some("rapidocr".to_owned())
            } else {
                None
            },
            active_mode: ocr_backend.describe_mode(),
            exe_path: ocr_exe.map(|p| p.display().to_string()),
        }
    }
}

struct ModelPaths {
    models_dir: PathBuf,
    det: String,
    cls: String,
    rec: String,
    keys: String,
    is_ncnn: bool,
}

fn detect_is_ncnn(exe: &Path) -> bool {
    let fname = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if fname.starts_with("rapidocrncnn") {
        return true;
    }
    let models_dir = exe.parent().unwrap_or_else(|| Path::new(".")).join("models");
    if let Ok(entries) = std::fs::read_dir(&models_dir) {
        let mut has_param = false;
        let mut has_onnx = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".param") {
                has_param = true;
            } else if name.ends_with(".onnx") {
                has_onnx = true;
            }
        }
        return has_param && !has_onnx;
    }
    false
}

fn resolve_models(exe: &Path) -> Result<ModelPaths, String> {
    let models_dir = exe.parent().unwrap_or_else(|| Path::new(".")).join("models");
    if !models_dir.is_dir() {
        return Err(format!("未找到 OCR 模型目录: {}", models_dir.display()));
    }
    let is_ncnn = detect_is_ncnn(exe);
    if is_ncnn {
        let det = "ch_PP-OCRv3_det".to_owned();
        let cls = "cls-sim-op".to_owned();
        let rec = "ch_PP-OCRv3_rec".to_owned();
        let keys = if models_dir.join("paddleocr_keys.txt").is_file() {
            "paddleocr_keys.txt".to_owned()
        } else {
            "ppocr_keys_v1.txt".to_owned()
        };
        for base in [&det, &cls, &rec] {
            for ext in [".param", ".bin"] {
                let p = models_dir.join(format!("{base}{ext}"));
                if !p.is_file() {
                    return Err(format!("缺少 OCR 模型文件: {}", p.display()));
                }
            }
        }
        if !models_dir.join(&keys).is_file() {
            return Err(format!(
                "缺少 OCR 词表文件: {}",
                models_dir.join(&keys).display()
            ));
        }
        Ok(ModelPaths {
            models_dir,
            det,
            cls,
            rec,
            keys,
            is_ncnn: true,
        })
    } else {
        let det = if models_dir.join("ch_PP-OCRv4_det_infer.onnx").is_file() {
            "ch_PP-OCRv4_det_infer.onnx"
        } else {
            "ch_PP-OCRv3_det_infer.onnx"
        }
        .to_owned();
        let rec = if models_dir.join("rec_ch_PP-OCRv4_infer.onnx").is_file() {
            "rec_ch_PP-OCRv4_infer.onnx"
        } else if models_dir.join("ch_PP-OCRv4_rec_infer.onnx").is_file() {
            "ch_PP-OCRv4_rec_infer.onnx"
        } else {
            "ch_PP-OCRv3_rec_infer.onnx"
        }
        .to_owned();
        let cls = "ch_ppocr_mobile_v2.0_cls_infer.onnx".to_owned();
        let keys = if models_dir.join("dict_chinese.txt").is_file() {
            "dict_chinese.txt"
        } else {
            "ppocr_keys_v1.txt"
        }
        .to_owned();
        for fname in [&det, &rec, &cls, &keys] {
            let p = models_dir.join(fname);
            if !p.is_file() {
                return Err(format!("缺少 OCR 模型文件: {}", p.display()));
            }
        }
        Ok(ModelPaths {
            models_dir,
            det,
            cls,
            rec,
            keys,
            is_ncnn: false,
        })
    }
}

fn find_in_dir_shallow(root: &Path, names: &[&str]) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    for name in names {
        let cand = root.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            for name in names {
                let cand = sub.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

pub fn find_rapidocr_exe() -> Option<PathBuf> {
    // 1. Explicit env var
    if let Ok(raw) = std::env::var("PDFTOOLS_RAPIDOCR_EXE") {
        let p = PathBuf::from(raw.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let names: &[&str] = if cfg!(windows) {
        &["RapidOcrNcnn-json.exe", "RapidOCR-json.exe"]
    } else {
        &["RapidOcrNcnn-json", "RapidOCR-json"]
    };

    // 2. Portable sidecar next to current_exe() (plus macOS .app Contents/Resources/)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(p) = find_in_dir_shallow(dir, names) {
                return Some(p);
            }
            if let Some(p) = find_in_dir_shallow(&dir.join("rapidocr-json"), names) {
                return Some(p);
            }
            #[cfg(target_os = "macos")]
            if let Some(contents_dir) = dir.parent() {
                let resources_dir = contents_dir.join("Resources");
                if let Some(p) = find_in_dir_shallow(&resources_dir, names) {
                    return Some(p);
                }
                if let Some(p) = find_in_dir_shallow(&resources_dir.join("rapidocr-json"), names) {
                    return Some(p);
                }
            }
        }
    }

    // 3. Default cache dir (~/.cache/pdftools-cli/rapidocr-json)
    let cache_dir = home_dir()
        .join(".cache")
        .join("pdftools-cli")
        .join("rapidocr-json");
    if let Some(p) = find_in_dir_shallow(&cache_dir, names) {
        return Some(p);
    }

    // 4. PATH lookup
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let cand = dir.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

fn read_line_bytes_lossy<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Result<Option<String>, std::io::Error> {
    buf.clear();
    let n = reader.read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(match std::str::from_utf8(buf) {
        Ok(s) => s.to_owned(),
        Err(_) => String::from_utf8_lossy(buf).into_owned(),
    }))
}

fn spawn_stdout_reader(stdout_raw: ChildStdout) -> mpsc::Receiver<Result<Option<String>, std::io::Error>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout_raw);
        let mut raw_buf = Vec::new();
        loop {
            match read_line_bytes_lossy(&mut reader, &mut raw_buf) {
                Ok(Some(line)) => {
                    if tx.send(Ok(Some(line))).is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = tx.send(Ok(None));
                    break;
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });
    rx
}

fn recv_line_with_deadline(
    rx: &mpsc::Receiver<Result<Option<String>, std::io::Error>>,
    deadline: Instant,
    cancel: Option<&AtomicBool>,
    drop_cancel: Option<&AtomicBool>,
    stage_label: &str,
) -> Result<Option<String>, String> {
    let poll_step = Duration::from_millis(80);
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed))
            || drop_cancel.is_some_and(|c| c.load(Ordering::Relaxed))
        {
            return Err("已取消识别".to_owned());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("OCR {stage_label}超时，已终止无响应子进程"));
        }
        let wait = (deadline - now).min(poll_step);
        match rx.recv_timeout(wait) {
            Ok(Ok(opt_line)) => return Ok(opt_line),
            Ok(Err(e)) => return Err(format!("读取 OCR {stage_label}输出失败: {e}")),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

struct WorkerProc {
    child: Child,
    stdin: ChildStdin,
    stdout_rx: mpsc::Receiver<Result<Option<String>, std::io::Error>>,
    supports_batch: bool,
    supports_dyn_conc: bool,
    max_concurrency: usize,
}

impl WorkerProc {
    fn kill_and_reap(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn launch(
        exe: &Path,
        models: &ModelPaths,
        gpu_index: i32,
        cancel: Option<&AtomicBool>,
        drop_cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        let logical_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let default_conc = if models.is_ncnn && gpu_index >= 0 {
            logical_cpus.clamp(4, 12)
        } else {
            (logical_cpus / 2).clamp(2, 4)
        };
        let concurrency = std::env::var("PDFTOOLS_OCR_CONCURRENCY")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&v| v >= 1)
            .map(|v| v.clamp(1, 32))
            .unwrap_or(default_conc);
        // Benchmark-proven: with Vulkan GPU + high concurrency (8-12), numThread=1 avoids
        // OpenMP thread oversubscription (12x4=48 threads) and cuts wall time by ~11%.
        let default_threads = if models.is_ncnn && gpu_index >= 0 {
            1
        } else {
            logical_cpus.clamp(2, 8)
        };
        let num_threads = std::env::var("PDFTOOLS_OCR_THREADS")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&v| v >= 1)
            .map(|v| v.clamp(1, 16))
            .unwrap_or(default_threads);

        let mut cmd = Command::new(exe);
        cmd.arg(format!("--models={}", models.models_dir.display()))
            .arg(format!("--det={}", models.det))
            .arg(format!("--cls={}", models.cls))
            .arg(format!("--rec={}", models.rec))
            .arg(format!("--keys={}", models.keys))
            .arg("--doAngle=0")
            .arg("--mostAngle=0")
            .arg("--maxSideLen=1280")
            .arg("--boxScoreThresh=0.35")
            .arg("--boxThresh=0.3")
            .arg(format!("--numThread={num_threads}"));
        if models.is_ncnn {
            cmd.arg(format!("--GPU={gpu_index}"))
                .arg(format!("--concurrency={concurrency}"));
        }
        cmd.arg("--ensureAscii=1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 OCR 引擎失败 ({}): {e}", exe.display()))?;
        let stdin = child.stdin.take().ok_or("无法打开 OCR stdin")?;
        let stdout_raw = child.stdout.take().ok_or("无法打开 OCR stdout")?;
        let stdout_rx = spawn_stdout_reader(stdout_raw);

        let deadline = Instant::now() + ocr_init_timeout();
        let mut supports_batch = false;
        let mut supports_dyn_conc = false;
        let mut init_log = Vec::new();
        loop {
            let line = match recv_line_with_deadline(
                &stdout_rx,
                deadline,
                cancel,
                drop_cancel,
                "初始化",
            ) {
                Ok(Some(l)) => l,
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("OCR 引擎初始化失败: {}", init_log.join(" | ")));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            };
            if line.contains("batch=1") {
                supports_batch = true;
            }
            if line.contains("dyn_conc=1") {
                supports_dyn_conc = true;
            }
            let trimmed = line.trim().to_owned();
            if trimmed.contains("OCR init completed.") {
                break;
            }
            if init_log.len() < 8 {
                init_log.push(trimmed);
            }
        }

        Ok(Self {
            child,
            stdin,
            stdout_rx,
            supports_batch,
            supports_dyn_conc,
            max_concurrency: concurrency,
        })
    }

    fn effective_concurrency(&self, item_count: usize, fast: bool) -> Option<usize> {
        if !self.supports_dyn_conc {
            return None;
        }
        let target = match item_count {
            0 => 1,
            1 => if fast { 2 } else { 4 },
            2 => if fast { 4 } else { 8 },
            3 => if fast { 4 } else { 6 },
            _ => self.max_concurrency,
        };
        Some(target.clamp(1, self.max_concurrency))
    }

    fn recognize_b64(
        &mut self,
        img_b64: &str,
        conc: Option<usize>,
        cancel: Option<&AtomicBool>,
        drop_cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Value>, String> {
        let req_val = if let Some(c) = conc {
            json!({ "image_base64": img_b64, "concurrency": c })
        } else {
            json!({ "image_base64": img_b64 })
        };
        let req = req_val.to_string() + "\n";
        if let Err(e) = self
            .stdin
            .write_all(req.as_bytes())
            .and_then(|_| self.stdin.flush())
        {
            self.kill_and_reap();
            return Err(format!("发送 OCR 请求失败: {e}"));
        }

        let deadline = Instant::now() + ocr_req_timeout();
        let line = match recv_line_with_deadline(
            &self.stdout_rx,
            deadline,
            cancel,
            drop_cancel,
            "单页识别",
        ) {
            Ok(Some(l)) => l,
            Ok(None) => {
                self.kill_and_reap();
                return Err("OCR 进程意外退出".to_owned());
            }
            Err(e) => {
                self.kill_and_reap();
                return Err(e);
            }
        };
        let val: Value =
            serde_json::from_str(line.trim()).map_err(|e| format!("解析 OCR JSON 失败: {e}"))?;
        let code = val.get("code").and_then(Value::as_i64).unwrap_or(0);
        match code {
            100 => Ok(val
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()),
            101 => Ok(Vec::new()),
            _ => Err(format!(
                "OCR 错误 (code={code}): {}",
                val.get("data").unwrap_or(&Value::Null)
            )),
        }
    }

    fn recognize_batch_b64(
        &mut self,
        imgs: &[String],
        fast: bool,
        cancel: Option<&AtomicBool>,
        drop_cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Vec<Value>>, String> {
        if imgs.is_empty() {
            return Ok(Vec::new());
        }
        let conc = self.effective_concurrency(imgs.len(), fast);
        if imgs.len() == 1 || !self.supports_batch {
            let mut out = Vec::with_capacity(imgs.len());
            for b64 in imgs {
                out.push(self.recognize_b64(b64, conc, cancel, drop_cancel)?);
            }
            return Ok(out);
        }
        let batch_items: Vec<Value> = imgs.iter().map(|b| json!({ "image_base64": b })).collect();
        let req_val = if let Some(c) = conc {
            json!({ "batch": batch_items, "concurrency": c })
        } else {
            json!({ "batch": batch_items })
        };
        let req = req_val.to_string() + "\n";
        if let Err(e) = self
            .stdin
            .write_all(req.as_bytes())
            .and_then(|_| self.stdin.flush())
        {
            self.kill_and_reap();
            return Err(format!("发送 OCR batch 请求失败: {e}"));
        }

        let per_batch_timeout = ocr_req_timeout()
            .saturating_mul((imgs.len() as u32).clamp(1, 4))
            .min(Duration::from_secs(180));
        let deadline = Instant::now() + per_batch_timeout;
        let line = match recv_line_with_deadline(
            &self.stdout_rx,
            deadline,
            cancel,
            drop_cancel,
            "批量识别",
        ) {
            Ok(Some(l)) => l,
            Ok(None) => {
                self.kill_and_reap();
                return Err("OCR 进程在 batch 识别中退出".to_owned());
            }
            Err(e) => {
                self.kill_and_reap();
                return Err(e);
            }
        };
        let val: Value = serde_json::from_str(line.trim())
            .map_err(|e| format!("解析 OCR batch JSON 失败: {e}"))?;
        let code = val.get("code").and_then(Value::as_i64).unwrap_or(0);
        let arr = val
            .get("batch")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("OCR batch 响应无效 (code={code})"))?;
        if code != 100 || arr.len() != imgs.len() {
            return Err(format!("OCR batch 错误 (code={code})"));
        }
        let mut results = Vec::with_capacity(arr.len());
        for entry in arr {
            let ec = entry.get("code").and_then(Value::as_i64).unwrap_or(0);
            match ec {
                100 => results.push(
                    entry
                        .get("data")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                ),
                101 => results.push(Vec::new()),
                _ => return Err(format!("OCR batch 子项错误 (code={ec})")),
            }
        }
        Ok(results)
    }
}

impl Drop for WorkerProc {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

fn data_to_line_boxes(
    data: &[Value],
    page_num: usize,
    img_w: u32,
    img_h: u32,
    roi: Roi,
) -> Vec<LineBox> {
    let sw = img_w.max(1) as f32;
    let sh = img_h.max(1) as f32;
    let (rx0, ry0, rx1, ry1) = roi;
    let rw = (rx1 - rx0).max(0.0);
    let rh = (ry1 - ry0).max(0.0);

    let mut out = Vec::new();
    for item in data {
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            continue;
        }
        let Some(pts) = item.get("box").and_then(Value::as_array) else {
            continue;
        };
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for pt in pts {
            if let Some(coords) = pt.as_array() {
                if coords.len() >= 2 {
                    let x = coords[0].as_f64().unwrap_or(0.0) as f32;
                    let y = coords[1].as_f64().unwrap_or(0.0) as f32;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        if !min_x.is_finite() {
            continue;
        }
        let x0 = (rx0 + (min_x / sw) * rw).clamp(0.0, 1.0);
        let x1 = (rx0 + (max_x / sw) * rw).clamp(x0, 1.0);
        let y0 = (ry0 + (min_y / sh) * rh).clamp(0.0, 1.0);
        let y1 = (ry0 + (max_y / sh) * rh).clamp(y0, 1.0);
        let conf = item
            .get("score")
            .and_then(Value::as_f64)
            .unwrap_or(0.95) as f32;
        out.push(LineBox {
            text,
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
            page: page_num,
            confidence: conf,
        });
    }
    out.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    out
}

fn spawn_workers_for_exe(
    exe: &Path,
    cancel: Option<&AtomicBool>,
    drop_cancel: Option<&AtomicBool>,
) -> Result<Vec<Arc<Mutex<WorkerProc>>>, String> {
    let models = resolve_models(exe)?;
    let gpu_req = if models.is_ncnn {
        match std::env::var("PDFTOOLS_OCR_GPU")
            .unwrap_or_else(|_| "auto".to_owned())
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "off" | "cpu" | "-1" | "none" | "false" => -1,
            s if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() => {
                s.parse::<i32>().unwrap_or(0)
            }
            _ => 0,
        }
    } else {
        -1
    };

    let worker_count = std::env::var("PDFTOOLS_OCR_WORKERS")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .map(|v| v.clamp(1, 2))
        .unwrap_or(1);

    let launch_one = || -> Result<WorkerProc, String> {
        match WorkerProc::launch(exe, &models, gpu_req, cancel, drop_cancel) {
            Ok(w) => Ok(w),
            Err(e) if gpu_req >= 0
                && !cancel.is_some_and(|c| c.load(Ordering::Relaxed))
                && !drop_cancel.is_some_and(|c| c.load(Ordering::Relaxed)) =>
            {
                WorkerProc::launch(exe, &models, -1, cancel, drop_cancel)
                    .map_err(|e2| format!("{e}; CPU 回退亦失败: {e2}"))
            }
            Err(e) => Err(e),
        }
    };

    if worker_count == 1 {
        return Ok(vec![Arc::new(Mutex::new(launch_one()?))]);
    }

    let mut out = Vec::with_capacity(worker_count);
    let mut first_err = None;
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..worker_count)
            .map(|_| s.spawn(launch_one))
            .collect();
        for h in handles {
            match h.join() {
                Ok(Ok(w)) => out.push(Arc::new(Mutex::new(w))),
                Ok(Err(e)) if first_err.is_none() => first_err = Some(e),
                _ => {}
            }
        }
    });
    if out.is_empty() {
        return Err(first_err.unwrap_or_else(|| "启动并行 OCR worker 失败".to_owned()));
    }
    Ok(out)
}

pub struct RapidOcrBackend {
    explicit_exe: Option<PathBuf>,
    cancel: Option<Arc<AtomicBool>>,
    drop_cancel: Arc<AtomicBool>,
    workers: Arc<Mutex<Vec<Arc<Mutex<WorkerProc>>>>>,
    init_err: Arc<Mutex<Option<String>>>,
    prewarm_done: Arc<(Mutex<bool>, Condvar)>,
    prewarm_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl RapidOcrBackend {
    pub fn new(explicit_exe: Option<PathBuf>) -> Self {
        Self::new_with_cancel(explicit_exe, None)
    }

    pub fn new_with_cancel(explicit_exe: Option<PathBuf>, cancel: Option<Arc<AtomicBool>>) -> Self {
        Self {
            explicit_exe,
            cancel,
            drop_cancel: Arc::new(AtomicBool::new(false)),
            workers: Arc::new(Mutex::new(Vec::new())),
            init_err: Arc::new(Mutex::new(None)),
            prewarm_done: Arc::new((Mutex::new(true), Condvar::new())),
            prewarm_thread: Mutex::new(None),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
            || self.drop_cancel.load(Ordering::Relaxed)
    }

    fn clear_workers(&self) {
        if let Ok(mut guard) = self.workers.lock() {
            guard.clear();
        }
    }

    pub fn resolved_exe(&self) -> Option<PathBuf> {
        if let Some(p) = &self.explicit_exe {
            if p.is_file() {
                return Some(p.clone());
            }
            return None;
        }
        find_rapidocr_exe()
    }

    pub fn describe_mode(&self) -> Option<String> {
        let exe = self.resolved_exe()?;
        resolve_models(&exe).ok().map(|m| {
            if m.is_ncnn {
                "rapidocr_ncnn:ppocrv3".to_owned()
            } else {
                "rapidocr_json:ppocrv4".to_owned()
            }
        })
    }

    /// Spawn background OCR engine startup immediately so Vulkan/model init (~1.5s) overlaps
    /// with initial PDF page rendering/decoding.
    pub fn prewarm(&self) {
        let Ok(mut th_guard) = self.prewarm_thread.lock() else {
            return;
        };
        if th_guard.is_some() {
            return;
        }
        if let Ok(ws) = self.workers.lock() {
            if !ws.is_empty() {
                return;
            }
        }
        let Some(exe) = self.resolved_exe() else {
            return;
        };
        if let Ok(mut done) = self.prewarm_done.0.lock() {
            *done = false;
        }
        let workers_arc = Arc::clone(&self.workers);
        let err_arc = Arc::clone(&self.init_err);
        let cancel_arc = self.cancel.clone();
        let drop_cancel_arc = Arc::clone(&self.drop_cancel);
        let done_pair = Arc::clone(&self.prewarm_done);
        let handle = std::thread::spawn(move || {
            match spawn_workers_for_exe(&exe, cancel_arc.as_deref(), Some(&drop_cancel_arc)) {
                Ok(ws) => {
                    if let Ok(mut guard) = workers_arc.lock() {
                        *guard = ws;
                    }
                }
                Err(e) => {
                    if let Ok(mut guard) = err_arc.lock() {
                        *guard = Some(e);
                    }
                }
            }
            let (lock, cv) = &*done_pair;
            if let Ok(mut done) = lock.lock() {
                *done = true;
                cv.notify_all();
            }
        });
        *th_guard = Some(handle);
    }

    fn ensure_workers(&self) -> Result<Vec<Arc<Mutex<WorkerProc>>>, String> {
        if self.is_cancelled() {
            return Err("已取消识别".to_owned());
        }
        // Wait for background prewarm thread with bounded timeout + cancellation polling
        {
            let (lock, cv) = &*self.prewarm_done;
            let deadline = Instant::now() + ocr_init_timeout() + Duration::from_secs(2);
            let mut done = lock.lock().map_err(|_| "OCR 预热锁异常".to_owned())?;
            while !*done {
                if self.is_cancelled() {
                    return Err("已取消识别".to_owned());
                }
                let now = Instant::now();
                if now >= deadline {
                    self.drop_cancel.store(true, Ordering::Relaxed);
                    return Err("OCR 预热初始化超时，已终止子进程".to_owned());
                }
                let step = (deadline - now).min(Duration::from_millis(80));
                let (next_done, _) = cv
                    .wait_timeout(done, step)
                    .map_err(|_| "OCR 预热等待失败".to_owned())?;
                done = next_done;
            }
        }
        if let Ok(mut th_guard) = self.prewarm_thread.lock() {
            if let Some(handle) = th_guard.take() {
                let _ = handle.join();
            }
        }
        {
            let guard = self.workers.lock().map_err(|_| "OCR 锁异常".to_owned())?;
            if !guard.is_empty() {
                return Ok(guard.clone());
            }
        }
        if let Ok(mut err_guard) = self.init_err.lock() {
            if let Some(e) = err_guard.take() {
                return Err(e);
            }
        }

        let exe = self
            .resolved_exe()
            .ok_or_else(|| "未找到 RapidOcrNcnn-json 或 RapidOCR-json 可执行文件".to_owned())?;
        let ws = spawn_workers_for_exe(&exe, self.cancel.as_deref(), Some(&self.drop_cancel))?;
        let mut guard = self.workers.lock().map_err(|_| "OCR 锁异常".to_owned())?;
        *guard = ws.clone();
        Ok(ws)
    }
}

impl Drop for RapidOcrBackend {
    fn drop(&mut self) {
        self.drop_cancel.store(true, Ordering::Relaxed);
        if let Ok(mut th_guard) = self.prewarm_thread.lock() {
            if let Some(handle) = th_guard.take() {
                let _ = handle.join();
            }
        }
        self.clear_workers();
    }
}

struct PrepJob {
    page: usize,
    roi: Roi,
    b64: String,
    w: u32,
    h: u32,
}

fn prepare_pages_parallel(
    doc: &PdfDoc,
    pages: &[usize],
    eff_rois: &[Roi],
    max_side: u32,
    render_side: u32,
) -> Result<Vec<PrepJob>, String> {
    let single_full = eff_rois.len() == 1 && eff_rois[0] == FULL_PAGE_ROI;
    let single_sub_roi = eff_rois.len() == 1 && eff_rois[0] != FULL_PAGE_ROI;

    let prep_page = |p: usize| -> Result<Vec<PrepJob>, String> {
        // Fast path 1: zero-decode full-page JPEG passthrough
        if single_full {
            if let Some((raw_jpeg, w, h)) = doc.try_get_raw_full_page_jpeg(p) {
                return Ok(vec![PrepJob {
                    page: p,
                    roi: FULL_PAGE_ROI,
                    b64: BASE64_STANDARD.encode(&raw_jpeg),
                    w,
                    h,
                }]);
            }
        }
        // Fast path 2: direct OS-native SourceRect ROI render (Windows.Data.Pdf / macOS CoreGraphics)
        // for non-XObject pages
        if single_sub_roi {
            let roi = eff_rois[0];
            if let Some(roi_res) = doc.try_render_page_roi_direct(p, roi, max_side) {
                let roi_img = roi_res?;
                let (b64, w, h) = encode_image_to_jpeg_base64(&roi_img)?;
                return Ok(vec![PrepJob {
                    page: p,
                    roi,
                    b64,
                    w,
                    h,
                }]);
            }
        }
        let img = doc.render_page_image_cached_sized(p, render_side)?;
        let mut page_jobs = Vec::with_capacity(eff_rois.len());
        for &roi in eff_rois {
            let (b64, w, h) = crop_roi_to_jpeg_base64(&img, roi, max_side)?;
            page_jobs.push(PrepJob {
                page: p,
                roi,
                b64,
                w,
                h,
            });
        }
        Ok(page_jobs)
    };

    let mut jobs = Vec::with_capacity(pages.len() * eff_rois.len());
    if pages.len() >= 2 {
        let logical_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let worker_count = pages.len().min(logical_cpus.clamp(4, 12));
        let chunk_size = pages.len().div_ceil(worker_count);
        let prep_ref = &prep_page;
        let rois_len = eff_rois.len();
        let mut chunk_results: Vec<Result<Vec<PrepJob>, String>> = Vec::with_capacity(worker_count);
        std::thread::scope(|s| {
            let handles: Vec<_> = pages
                .chunks(chunk_size)
                .map(|chunk| {
                    s.spawn(move || -> Result<Vec<PrepJob>, String> {
                        let mut local = Vec::with_capacity(chunk.len() * rois_len);
                        for &p in chunk {
                            local.extend(prep_ref(p)?);
                        }
                        Ok(local)
                    })
                })
                .collect();
            for h in handles {
                match h.join() {
                    Ok(res) => chunk_results.push(res),
                    Err(_) => chunk_results.push(Err("图像预处理线程异常退出".to_owned())),
                }
            }
        });
        for res in chunk_results {
            jobs.extend(res?);
        }
    } else {
        for &p in pages {
            jobs.extend(prep_page(p)?);
        }
    }
    Ok(jobs)
}

fn dispatch_jobs_to_workers(
    workers: &[Arc<Mutex<WorkerProc>>],
    jobs: Vec<PrepJob>,
    fast: bool,
    cancel: Option<&AtomicBool>,
    drop_cancel: Option<&AtomicBool>,
) -> Result<Vec<(PrepJob, Vec<Value>)>, String> {
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    if workers.len() == 1 || jobs.len() < 4 {
        let b64_list: Vec<String> = jobs.iter().map(|j| j.b64.clone()).collect();
        let batch_data = {
            let mut w = workers[0].lock().map_err(|_| "OCR 锁异常".to_owned())?;
            w.recognize_batch_b64(&b64_list, fast, cancel, drop_cancel)?
        };
        return Ok(jobs.into_iter().zip(batch_data).collect());
    }

    // Split across 2 parallel OCR workers
    let mid = jobs.len().div_ceil(2);
    let mut left_jobs = jobs;
    let right_jobs = left_jobs.split_off(mid);
    let left_b64: Vec<String> = left_jobs.iter().map(|j| j.b64.clone()).collect();
    let right_b64: Vec<String> = right_jobs.iter().map(|j| j.b64.clone()).collect();

    let (res_l, res_r) = std::thread::scope(|s| {
        let w0 = Arc::clone(&workers[0]);
        let w1 = Arc::clone(&workers[1]);
        let h0 = s.spawn(move || -> Result<Vec<Vec<Value>>, String> {
            let mut w = w0.lock().map_err(|_| "OCR 锁异常".to_owned())?;
            w.recognize_batch_b64(&left_b64, fast, cancel, drop_cancel)
        });
        let h1 = s.spawn(move || -> Result<Vec<Vec<Value>>, String> {
            let mut w = w1.lock().map_err(|_| "OCR 锁异常".to_owned())?;
            w.recognize_batch_b64(&right_b64, fast, cancel, drop_cancel)
        });
        (
            h0.join().unwrap_or_else(|_| Err("OCR worker 0 异常".to_owned())),
            h1.join().unwrap_or_else(|_| Err("OCR worker 1 异常".to_owned())),
        )
    });

    let mut out = Vec::with_capacity(left_jobs.len() + right_jobs.len());
    out.extend(left_jobs.into_iter().zip(res_l?));
    out.extend(right_jobs.into_iter().zip(res_r?));
    Ok(out)
}

impl OcrBackend for RapidOcrBackend {
    fn name(&self) -> &str {
        "rapidocr"
    }

    fn is_available(&self) -> bool {
        self.resolved_exe()
            .is_some_and(|exe| resolve_models(&exe).is_ok())
    }

    fn prewarm(&self) {
        RapidOcrBackend::prewarm(self);
    }

    fn ocr_pages(
        &self,
        doc: &PdfDoc,
        pages: &[usize],
        rois: &[Roi],
        fast: bool,
    ) -> Result<HashMap<usize, Vec<LineBox>>, String> {
        if pages.is_empty() {
            return Ok(HashMap::new());
        }
        if self.is_cancelled() {
            return Err("已取消识别".to_owned());
        }
        let eff_rois: Vec<Roi> = if rois.is_empty() {
            vec![FULL_PAGE_ROI]
        } else {
            rois.to_vec()
        };
        let max_side = if fast { 960 } else { 1280 };
        let render_side = if fast { 920 } else { 1280 };

        let use_pipeline = std::env::var("PDFTOOLS_OCR_PIPELINE")
            .ok()
            .map(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        let mut paired: Vec<(PrepJob, Vec<Value>)> = Vec::with_capacity(pages.len() * eff_rois.len());
        let cancel_ref = self.cancel.as_deref();
        let drop_cancel_ref = Some(self.drop_cancel.as_ref());

        let run_dispatch = |workers: &[Arc<Mutex<WorkerProc>>],
                            jobs_to_run: Vec<PrepJob>|
         -> Result<Vec<(PrepJob, Vec<Value>)>, String> {
            match dispatch_jobs_to_workers(workers, jobs_to_run, fast, cancel_ref, drop_cancel_ref) {
                Ok(res) => Ok(res),
                Err(e) => {
                    // Drop terminated/timed-out workers so subsequent tasks launch fresh ones
                    self.clear_workers();
                    Err(e)
                }
            }
        };

        if use_pipeline && pages.len() >= 6 {
            // Chunked pipeline: overlap image prep of chunk k+1 with GPU OCR of chunk k
            let chunk_pages = (pages.len() / 2).clamp(3, 6);
            let chunks: Vec<&[usize]> = pages.chunks(chunk_pages).collect();
            let mut cur_jobs =
                prepare_pages_parallel(doc, chunks[0], &eff_rois, max_side, render_side)?;
            let workers = self.ensure_workers()?;
            for next_chunk in chunks.into_iter().skip(1) {
                let jobs_to_run = cur_jobs;
                let (ocr_res, next_prep) = std::thread::scope(|s| {
                    let h_ocr = s.spawn(|| run_dispatch(&workers, jobs_to_run));
                    let h_prep = s.spawn(|| {
                        prepare_pages_parallel(doc, next_chunk, &eff_rois, max_side, render_side)
                    });
                    (
                        h_ocr
                            .join()
                            .unwrap_or_else(|_| Err("OCR 流水线线程异常".to_owned())),
                        h_prep
                            .join()
                            .unwrap_or_else(|_| Err("图像预处理流水线线程异常".to_owned())),
                    )
                });
                paired.extend(ocr_res?);
                cur_jobs = next_prep?;
            }
            paired.extend(run_dispatch(&workers, cur_jobs)?);
        } else {
            // Prepare images BEFORE waiting for prewarmed OCR engine so first-batch render/decode
            // overlaps 100% with RapidOcrNcnn-json Vulkan/model startup!
            let jobs = prepare_pages_parallel(doc, pages, &eff_rois, max_side, render_side)?;
            let workers = self.ensure_workers()?;
            paired = run_dispatch(&workers, jobs)?;
        }

        let mut out: HashMap<usize, Vec<LineBox>> = HashMap::new();
        for (job, data) in paired {
            let boxes = data_to_line_boxes(&data, job.page, job.w, job.h, job.roi);
            out.entry(job.page).or_default().extend(boxes);
        }
        for bs in out.values_mut() {
            bs.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recv_line_with_deadline_respects_timeout_and_cancel() {
        let (_tx, rx) = mpsc::channel::<Result<Option<String>, std::io::Error>>();

        let t0 = Instant::now();
        let err = recv_line_with_deadline(
            &rx,
            Instant::now() + Duration::from_millis(120),
            None,
            None,
            "测试",
        )
        .unwrap_err();
        assert!(err.contains("超时"), "unexpected err: {err}");
        assert!(t0.elapsed() < Duration::from_secs(2));

        let cancel = AtomicBool::new(true);
        let err_cancel = recv_line_with_deadline(
            &rx,
            Instant::now() + Duration::from_secs(10),
            Some(&cancel),
            None,
            "测试",
        )
        .unwrap_err();
        assert!(err_cancel.contains("已取消"), "unexpected err: {err_cancel}");
    }
}
