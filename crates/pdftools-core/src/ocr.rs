use crate::config::home_dir;
use crate::models::{LineBox, Roi, FULL_PAGE_ROI};
use crate::pdf_io::{crop_roi_to_jpeg_base64, encode_image_to_jpeg_base64, PdfDoc};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

pub trait OcrBackend {
    fn name(&self) -> &str;
    fn is_available(&self) -> bool;
    fn ocr_pages(
        &self,
        doc: &PdfDoc,
        pages: &[usize],
        rois: &[Roi],
        fast: bool,
    ) -> Result<HashMap<usize, Vec<LineBox>>, String>;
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

struct WorkerProc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    supports_batch: bool,
    supports_dyn_conc: bool,
    max_concurrency: usize,
}

impl WorkerProc {
    fn launch(exe: &Path, models: &ModelPaths, gpu_index: i32) -> Result<Self, String> {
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
        let mut stdout = BufReader::new(stdout_raw);

        let mut raw_buf = Vec::new();
        let mut supports_batch = false;
        let mut supports_dyn_conc = false;
        let mut init_log = Vec::new();
        loop {
            let Some(line) = read_line_bytes_lossy(&mut stdout, &mut raw_buf)
                .map_err(|e| format!("读取 OCR 初始化输出失败: {e}"))?
            else {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("OCR 引擎初始化失败: {}", init_log.join(" | ")));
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
            stdout,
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

    fn recognize_b64(&mut self, img_b64: &str, conc: Option<usize>) -> Result<Vec<Value>, String> {
        let req_val = if let Some(c) = conc {
            json!({ "image_base64": img_b64, "concurrency": c })
        } else {
            json!({ "image_base64": img_b64 })
        };
        let req = req_val.to_string() + "\n";
        self.stdin
            .write_all(req.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("发送 OCR 请求失败: {e}"))?;

        let mut raw_buf = Vec::new();
        let Some(line) = read_line_bytes_lossy(&mut self.stdout, &mut raw_buf)
            .map_err(|e| format!("读取 OCR 响应失败: {e}"))?
        else {
            return Err("OCR 进程意外退出".to_owned());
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

    fn recognize_batch_b64(&mut self, imgs: &[String], fast: bool) -> Result<Vec<Vec<Value>>, String> {
        if imgs.is_empty() {
            return Ok(Vec::new());
        }
        let conc = self.effective_concurrency(imgs.len(), fast);
        if imgs.len() == 1 || !self.supports_batch {
            let mut out = Vec::with_capacity(imgs.len());
            for b64 in imgs {
                out.push(self.recognize_b64(b64, conc)?);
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
        self.stdin
            .write_all(req.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("发送 OCR batch 请求失败: {e}"))?;

        let mut raw_buf = Vec::new();
        let Some(line) = read_line_bytes_lossy(&mut self.stdout, &mut raw_buf)
            .map_err(|e| format!("读取 OCR batch 响应失败: {e}"))?
        else {
            return Err("OCR 进程在 batch 识别中退出".to_owned());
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
        let _ = self.child.kill();
        let _ = self.child.wait();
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

fn spawn_workers_for_exe(exe: &Path) -> Result<Vec<Arc<Mutex<WorkerProc>>>, String> {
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
        match WorkerProc::launch(exe, &models, gpu_req) {
            Ok(w) => Ok(w),
            Err(e) if gpu_req >= 0 => WorkerProc::launch(exe, &models, -1)
                .map_err(|e2| format!("{e}; CPU 回退亦失败: {e2}")),
            Err(e) => Err(e),
        }
    };

    if worker_count == 1 {
        return Ok(vec![Arc::new(Mutex::new(launch_one()?))]);
    }

    let mut out = Vec::with_capacity(worker_count);
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..worker_count)
            .map(|_| s.spawn(launch_one))
            .collect();
        for h in handles {
            if let Ok(Ok(w)) = h.join() {
                out.push(Arc::new(Mutex::new(w)));
            }
        }
    });
    if out.is_empty() {
        return Err("启动并行 OCR worker 失败".to_owned());
    }
    Ok(out)
}

pub struct RapidOcrBackend {
    explicit_exe: Option<PathBuf>,
    workers: Arc<Mutex<Vec<Arc<Mutex<WorkerProc>>>>>,
    init_err: Arc<Mutex<Option<String>>>,
    prewarm_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl RapidOcrBackend {
    pub fn new(explicit_exe: Option<PathBuf>) -> Self {
        Self {
            explicit_exe,
            workers: Arc::new(Mutex::new(Vec::new())),
            init_err: Arc::new(Mutex::new(None)),
            prewarm_thread: Mutex::new(None),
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
        let workers_arc = Arc::clone(&self.workers);
        let err_arc = Arc::clone(&self.init_err);
        let handle = std::thread::spawn(move || {
            match spawn_workers_for_exe(&exe) {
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
        });
        *th_guard = Some(handle);
    }

    fn ensure_workers(&self) -> Result<Vec<Arc<Mutex<WorkerProc>>>, String> {
        // Join background prewarm thread if active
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
        let ws = spawn_workers_for_exe(&exe)?;
        let mut guard = self.workers.lock().map_err(|_| "OCR 锁异常".to_owned())?;
        *guard = ws.clone();
        Ok(ws)
    }
}

impl Drop for RapidOcrBackend {
    fn drop(&mut self) {
        if let Ok(mut th_guard) = self.prewarm_thread.lock() {
            if let Some(handle) = th_guard.take() {
                let _ = handle.join();
            }
        }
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
) -> Result<Vec<(PrepJob, Vec<Value>)>, String> {
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    if workers.len() == 1 || jobs.len() < 4 {
        let b64_list: Vec<String> = jobs.iter().map(|j| j.b64.clone()).collect();
        let batch_data = {
            let mut w = workers[0].lock().map_err(|_| "OCR 锁异常".to_owned())?;
            w.recognize_batch_b64(&b64_list, fast)?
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
            w.recognize_batch_b64(&left_b64, fast)
        });
        let h1 = s.spawn(move || -> Result<Vec<Vec<Value>>, String> {
            let mut w = w1.lock().map_err(|_| "OCR 锁异常".to_owned())?;
            w.recognize_batch_b64(&right_b64, fast)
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
                    let h_ocr = s.spawn(|| dispatch_jobs_to_workers(&workers, jobs_to_run, fast));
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
            paired.extend(dispatch_jobs_to_workers(&workers, cur_jobs, fast)?);
        } else {
            // Prepare images BEFORE waiting for prewarmed OCR engine so first-batch render/decode
            // overlaps 100% with RapidOcrNcnn-json Vulkan/model startup!
            let jobs = prepare_pages_parallel(doc, pages, &eff_rois, max_side, render_side)?;
            let workers = self.ensure_workers()?;
            paired = dispatch_jobs_to_workers(&workers, jobs, fast)?;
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
