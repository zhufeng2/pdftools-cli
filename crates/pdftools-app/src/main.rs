#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod fonts;
mod icons;
mod macos_open_events;
mod screens;
mod theme;

use eframe::egui::{self, Color32, Stroke};
use pdftools_core::models::{
    AuditPdfReport, AuditReport, AutoOptions, AutoProgress, AutoReport, AutoStage, ConfigSummary,
    InspectInfo, OutlineInfo, PagePreview, SplitChapterFile, SplitReport, TocNode, WriteInfo,
    ZoteroListReport, ZoteroPdfItem,
};
use pdftools_core::service::PdfTocService;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub const ZOTERO_SCAN_LIMIT: usize = 80;

pub const MODEL_PRESETS: &[(&str, &str)] = &[
    ("qwen3.8-flash", "qwen3.8-flash (推荐)"),
    ("qwen3.7-flash", "qwen3.7-flash (极速)"),
    ("qwen-flash", "qwen-flash (轻量)"),
    ("qwen-plus", "qwen-plus (高精度)"),
    ("glm-4-flash", "glm-4-flash (智谱免费)"),
    ("gpt-4o-mini", "gpt-4o-mini (OpenAI)"),
    ("", "自定义模型..."),
];

pub const PROVIDERS: &[(&str, &str)] = &[
    ("qwen", "Qwen (DashScope)"),
    ("glm", "GLM (智谱)"),
    ("openai", "OpenAI 兼容"),
];

/// Active (non-off) default trigger strategies shown when the global LLM switch is ON.
pub const SETTINGS_ACTIVE_LLM_MODES: &[(&str, &str)] = &[
    ("polish-scanned", "仅扫描版"),
    ("polish", "全部书籍"),
    ("auto", "异常兜底"),
];

pub fn llm_mode_short_label(mode: &str) -> &'static str {
    match mode {
        "off" => "离线",
        "polish-scanned" => "仅扫描版",
        "polish" => "全部书籍",
        "auto" => "异常兜底",
        _ => "离线",
    }
}

pub fn provider_model_presets(provider: &str) -> &'static [&'static str] {
    match provider {
        "qwen" => &["qwen3.8-flash", "qwen3.7-flash", "qwen-flash", "qwen-plus"],
        "glm" => &["glm-4-flash", "glm-4-air", "glm-4-plus"],
        "openai" => &["gpt-4o-mini", "gpt-4.1-mini", "gpt-4o"],
        _ => &["qwen3.8-flash", "glm-4-flash", "gpt-4o-mini"],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveScreen {
    Toolbox,
    Import,
    Recognizing,
    Compare,
    Batch,
    Settings,
    Split,
    Audit,
    Zotero,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Single,
    Batch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmChoice {
    Default,
    Off,
    Model,
}

#[derive(Debug, Clone)]
pub struct RecentTask {
    pub label: String,
    pub path: String,
    pub status_label: String,
    pub time_label: String,
    pub is_success: bool,
}

#[derive(Debug, Clone)]
pub enum BatchStatus {
    Pending,
    Running,
    Written,
    Skipped,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct BatchItem {
    pub path: PathBuf,
    pub name: String,
    pub status: BatchStatus,
    pub detail: String,
    pub progress: f32,
    pub elapsed_ms: f64,
    pub bookmarks: usize,
    pub llm_tokens: u64,
    pub used_llm: bool,
    pub used_ocr: bool,
    pub confidence: String,
    pub matched_anchors: usize,
    pub sampled_anchors: usize,
    pub has_nested_levels: bool,
    pub max_level: usize,
    pub ocr_pages: usize,
    pub toc_pages: Option<[usize; 2]>,
    pub offset: Option<i32>,
}

enum WorkerMsg {
    Inspected {
        doc_gen: u64,
        inspect: Result<InspectInfo, String>,
        outline: Option<Result<OutlineInfo, String>>,
    },
    PreviewLoaded {
        doc_gen: u64,
        req_id: u64,
        page: usize,
        res: Result<PagePreview, String>,
    },
    AutoProgress {
        job_id: u64,
        progress: AutoProgress,
    },
    AutoFinished {
        job_id: u64,
        res: Box<Result<AutoReport, String>>,
    },
    WriteFinished {
        dest_name: Option<String>,
        res: Result<WriteInfo, String>,
    },
    BatchItemProgress {
        idx: usize,
        percent: f32,
        detail: String,
    },
    BatchItemUpdated {
        idx: usize,
        status: BatchStatus,
        detail: String,
        elapsed_ms: f64,
        bookmarks: usize,
        llm_tokens: u64,
        used_llm: bool,
        used_ocr: bool,
        confidence: String,
        matched_anchors: usize,
        sampled_anchors: usize,
        max_level: usize,
        ocr_pages: usize,
        toc_pages: Option<[usize; 2]>,
        offset: Option<i32>,
    },
    BatchDone,
    ConnTested(Result<String, String>),
    SplitOutlineLoaded {
        path: PathBuf,
        res: Result<OutlineInfo, String>,
    },
    SplitDone(Result<SplitReport, String>),
    AuditDone(Result<AuditReport, String>),
    ZoteroDone {
        job_id: u64,
        res: Result<ZoteroListReport, String>,
    },
}

pub struct InkMarkApp {
    pub screen: ActiveScreen,
    pub prev_screen: ActiveScreen,
    pub import_mode: ImportMode,
    pub dark_mode: bool,

    pub config: ConfigSummary,
    pub llm_choice: LlmChoice,
    pub model_preset_idx: usize,
    pub custom_model_input: String,

    // Single PDF state
    pub inspect: Option<InspectInfo>,
    pub working_nodes: Vec<TocNode>,
    pub working_offset: i32,
    pub roman_start_page: Option<i32>,
    pub last_auto: Option<AutoReport>,
    pub last_error: Option<String>,
    pub write_banner: Option<String>,
    pub toast_msg: Option<String>,
    pub toast_until: Option<f64>,
    pub outline_filter: String,
    pub editing_outline: bool,

    // Left page preview
    pub preview_page_num: usize,
    pub preview_loading: bool,
    pub preview_texture: Option<egui::TextureHandle>,
    pub preview_text_lines: Option<Vec<String>>,
    pub page_jump_editing: bool,
    pub page_jump_just_entered: bool,
    pub page_jump_input: String,
    doc_gen: u64,
    preview_req_id: u64,

    // Recognition progress
    pub progress_pct: f32,
    pub progress_stage: AutoStage,
    pub progress_detail: String,
    pub detected_toc_pages: Option<(usize, usize)>,
    pub detected_offset: Option<i32>,
    pub live_preview_entries: Vec<TocNode>,
    cancel_flag: Arc<AtomicBool>,
    auto_job_id: u64,

    // Advanced / strategy options
    pub toc_pages_input: String,
    pub offset_input: String,
    pub force_write: bool,
    pub no_page_labels: bool,
    pub batch_skip_existing: bool,

    // Settings editor state
    pub cfg_llm_enabled: bool,
    pub cfg_provider_idx: usize,
    pub cfg_api_key: String,
    pub cfg_model: String,
    pub cfg_base_url: String,
    pub cfg_default_mode_idx: usize,
    pub cfg_show_key: bool,
    pub cfg_testing: bool,
    pub cfg_notice: Option<(String, bool)>,

    // Batch & history
    pub batch_items: Vec<BatchItem>,
    pub batch_running: bool,
    pub batch_started_at: Option<std::time::Instant>,
    pub batch_id: String,
    pub batch_retry_count: usize,
    pub batch_notice: Option<(String, bool)>,
    batch_cancel: Arc<AtomicBool>,
    pub recent_tasks: Vec<RecentTask>,

    // Split tool state
    pub split_pdf_path: Option<PathBuf>,
    pub split_outline: Vec<TocNode>,
    pub split_total_pages: usize,
    pub split_level: usize,
    pub split_output_dir: String,
    pub split_running: bool,
    pub split_report: Option<SplitReport>,
    pub split_error: Option<String>,

    // Audit tool state
    pub audit_target: String,
    pub audit_running: bool,
    pub audit_results: Vec<AuditPdfReport>,
    pub audit_error: Option<String>,
    pub audit_notice: Option<String>,

    // Zotero tool state
    pub zotero_dir_input: String,
    pub zotero_detected_dir: String,
    pub zotero_query: String,
    pub zotero_missing_only: bool,
    pub zotero_inspect_pdfs: bool,
    pub zotero_loading: bool,
    pub zotero_items: Vec<ZoteroPdfItem>,
    pub zotero_truncated: bool,
    pub zotero_error: Option<String>,
    pub zotero_notice: Option<String>,
    zotero_job_id: u64,
    zotero_rescan_pending: bool,

    busy: bool,
    tx: Sender<WorkerMsg>,
    rx: Receiver<WorkerMsg>,

    dump_state: Option<ScreenDumpState>,
}

struct ScreenDumpState {
    out_dir: PathBuf,
    step: usize,
    frames_waited: u32,
    requested: bool,
}

const DUMP_SEQUENCE: &[(ActiveScreen, &str)] = &[
    (ActiveScreen::Toolbox, "01_toolbox.png"),
    (ActiveScreen::Import, "02_import.png"),
    (ActiveScreen::Recognizing, "03_recognizing.png"),
    (ActiveScreen::Compare, "04_compare.png"),
    (ActiveScreen::Batch, "05_batch.png"),
    (ActiveScreen::Settings, "06_settings.png"),
    (ActiveScreen::Split, "07_split.png"),
    (ActiveScreen::Audit, "08_audit.png"),
    (ActiveScreen::Zotero, "09_zotero.png"),
];

impl InkMarkApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        dump_dir: Option<PathBuf>,
        force_dark: bool,
    ) -> Self {
        fonts::install_cjk_fonts(&cc.egui_ctx);
        theme::apply_inkmark_theme(&cc.egui_ctx, force_dark);
        macos_open_events::register_repaint_context(&cc.egui_ctx);
        let (tx, rx) = mpsc::channel();
        let config = PdfTocService::config_show();
        let model_preset_idx = MODEL_PRESETS
            .iter()
            .position(|(k, _)| !k.is_empty() && *k == config.default_model)
            .unwrap_or(0);

        let mut app = Self {
            screen: ActiveScreen::Toolbox,
            prev_screen: ActiveScreen::Toolbox,
            import_mode: ImportMode::Single,
            dark_mode: force_dark,
            config,
            llm_choice: LlmChoice::Default,
            model_preset_idx,
            custom_model_input: String::new(),
            inspect: None,
            working_nodes: Vec::new(),
            working_offset: 0,
            roman_start_page: None,
            last_auto: None,
            last_error: None,
            write_banner: None,
            toast_msg: None,
            toast_until: None,
            outline_filter: String::new(),
            editing_outline: false,
            preview_page_num: 1,
            preview_loading: false,
            preview_texture: None,
            preview_text_lines: None,
            page_jump_editing: false,
            page_jump_just_entered: false,
            page_jump_input: String::new(),
            doc_gen: 0,
            preview_req_id: 0,
            progress_pct: 0.0,
            progress_stage: AutoStage::DetectingToc,
            progress_detail: String::new(),
            detected_toc_pages: None,
            detected_offset: None,
            live_preview_entries: Vec::new(),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            auto_job_id: 0,
            toc_pages_input: String::new(),
            offset_input: String::new(),
            force_write: false,
            no_page_labels: false,
            batch_skip_existing: true,
            cfg_llm_enabled: false,
            cfg_provider_idx: 0,
            cfg_api_key: String::new(),
            cfg_model: String::new(),
            cfg_base_url: String::new(),
            cfg_default_mode_idx: 0,
            cfg_show_key: false,
            cfg_testing: false,
            cfg_notice: None,
            batch_items: Vec::new(),
            batch_running: false,
            batch_started_at: None,
            batch_id: String::new(),
            batch_retry_count: 0,
            batch_notice: None,
            batch_cancel: Arc::new(AtomicBool::new(false)),
            recent_tasks: Vec::new(),
            split_pdf_path: None,
            split_outline: Vec::new(),
            split_total_pages: 0,
            split_level: 1,
            split_output_dir: String::new(),
            split_running: false,
            split_report: None,
            split_error: None,
            audit_target: String::new(),
            audit_running: false,
            audit_results: Vec::new(),
            audit_error: None,
            audit_notice: None,
            zotero_dir_input: String::new(),
            zotero_detected_dir: String::new(),
            zotero_query: String::new(),
            zotero_missing_only: false,
            zotero_inspect_pdfs: true,
            zotero_loading: false,
            zotero_items: Vec::new(),
            zotero_truncated: false,
            zotero_error: None,
            zotero_notice: None,
            zotero_job_id: 0,
            zotero_rescan_pending: false,
            busy: false,
            tx,
            rx,
            dump_state: dump_dir.map(|out_dir| ScreenDumpState {
                out_dir,
                step: 0,
                frames_waited: 0,
                requested: false,
            }),
        };
        app.sync_settings_from_config();
        if app.dump_state.is_some() {
            app.populate_demo_state();
            if force_dark {
                app.dark_mode = true;
                theme::apply_inkmark_theme(&cc.egui_ctx, true);
            }
        } else {
            app.load_ui_state(&cc.egui_ctx);
            if force_dark {
                app.dark_mode = true;
                theme::apply_inkmark_theme(&cc.egui_ctx, true);
            }
        }
        app
    }

    fn populate_demo_state(&mut self) {
        self.recent_tasks = vec![
            RecentTask {
                label: "深度学习与计算机视觉实战.pdf".to_owned(),
                path: r"D:\Books\深度学习与计算机视觉实战.pdf".to_owned(),
                status_label: "目录校对".to_owned(),
                time_label: "今天 14:20".to_owned(),
                is_success: false,
            },
            RecentTask {
                label: "算法与编译原理合集 (12 本)".to_owned(),
                path: String::new(),
                status_label: "91.7%".to_owned(),
                time_label: "今天 11:05".to_owned(),
                is_success: true,
            },
            RecentTask {
                label: "现代操作系统原理与实践.pdf".to_owned(),
                path: r"D:\Books\现代操作系统原理与实践.pdf".to_owned(),
                status_label: "已写入".to_owned(),
                time_label: "昨天 19:42".to_owned(),
                is_success: true,
            },
            RecentTask {
                label: "Designing Data-Intensive Applications.pdf".to_owned(),
                path: r"D:\Books\Designing Data-Intensive Applications.pdf".to_owned(),
                status_label: "拆分 12 章".to_owned(),
                time_label: "昨天 16:18".to_owned(),
                is_success: true,
            },
            RecentTask {
                label: "光波导理论与光子晶体基础.pdf".to_owned(),
                path: r"D:\Books\光波导理论与光子晶体基础.pdf".to_owned(),
                status_label: "已写入".to_owned(),
                time_label: "昨天 10:05".to_owned(),
                is_success: true,
            },
        ];

        self.inspect = Some(InspectInfo {
            pdf_path: r"D:\Books\Chen和Wang - 2017 - Theoretical analyses on orbital angular momentum modes in conventional graded-index multimode fibre.pdf".to_owned(),
            file_size_bytes: 28_400_000,
            total_pages: 348,
            is_scanned: false,
            can_save_incrementally: true,
            bookmark_count: 0,
            page_labels_count: 0,
            title: "深度学习与计算机视觉实战".to_owned(),
            author: "InkMark Demo".to_owned(),
        });
        self.working_offset = 12;
        self.preview_page_num = 5;

        let toc_seed: &[(usize, &str, i32)] = &[
            (1, "第 1 章 神经网络基础与反向传播", 1),
            (2, "1.1 感知机与多层网络结构", 3),
            (2, "1.2 梯度下降与链式求导法则", 14),
            (3, "1.2.1 动量法与 Adam 优化器", 20),
            (1, "第 2 章 卷积神经网络 (CNN)", 28),
            (2, "2.1 局部感受野与权值共享", 31),
            (2, "2.2 残差连接与 ResNet 架构", 49),
            (2, "2.3 批归一化与正则化策略", 62),
            (1, "第 3 章 目标检测与语义分割", 76),
            (2, "3.1 R-CNN 系列与单阶段检测", 82),
            (2, "3.2 U-Net 与全景分割实战", 98),
            (1, "第 4 章 循环神经网络与注意力机制", 118),
            (2, "4.1 LSTM 与门控循环单元", 124),
            (2, "4.2 Self-Attention 与 Transformer", 142),
        ];

        self.preview_text_lines = Some(
            toc_seed
                .iter()
                .map(|(lvl, title, bp)| format!("{lvl}\t{title}\t{bp}"))
                .collect(),
        );
        self.working_nodes = toc_seed
            .iter()
            .map(|(lvl, title, bp)| TocNode {
                level: *lvl,
                title: (*title).to_owned(),
                book_page: Some(*bp),
                pdf_page: bp + 12,
                pdf_end: bp + 12,
                is_absolute: false,
                is_roman: false,
                roman_label: String::new(),
                source_page: 5,
            })
            .collect();

        let mut demo_votes = std::collections::HashMap::new();
        demo_votes.insert("12".to_owned(), 11);
        self.last_auto = Some(AutoReport {
            status: "dry_run".to_owned(),
            pdf_path: r"D:\Books\深度学习与计算机视觉实战.pdf".to_owned(),
            total_pages: 348,
            toc_pages: [3, 8],
            entry_count: self.working_nodes.len(),
            llm_used: true,
            elapsed_ms: 420.0,
            offset: pdftools_core::models::OffsetResult {
                offset: 12,
                votes: demo_votes,
                confidence: "high".to_owned(),
                ..Default::default()
            },
            verification: pdftools_core::models::VerifyReport {
                confidence: "high".to_owned(),
                total_nodes: self.working_nodes.len(),
                sampled_anchors: 12,
                matched_anchors: 11,
                hit_rate: 11.0 / 12.0,
                ok: true,
                ..Default::default()
            },
            ..Default::default()
        });

        // Recognizing demo state (68%, step 2 active)
        self.progress_pct = 0.68;
        self.progress_stage = AutoStage::RunningLlm;
        self.progress_detail = "识别中 14/20...".to_owned();
        self.detected_toc_pages = Some((3, 8));
        self.detected_offset = Some(12);
        self.live_preview_entries = self.working_nodes.iter().take(2).cloned().collect();

        // Batch demo state (7 items, showing active progress animation)
        struct BatchSeed {
            name: &'static str,
            status: BatchStatus,
            detail: &'static str,
            progress: f32,
            ms: f64,
            bookmarks: usize,
            tokens: u64,
            used_llm: bool,
            used_ocr: bool,
            confidence: &'static str,
            matched: usize,
            sampled: usize,
            max_level: usize,
            ocr_pages: usize,
            toc_pages: Option<[usize; 2]>,
            offset: Option<i32>,
        }
        let batch_seed = [
            BatchSeed {
                name: "深度学习与计算机视觉实战.pdf",
                status: BatchStatus::Written,
                detail: "348页 · P.3-8 · +12 · 36条",
                progress: 1.0,
                ms: 2100.0,
                bookmarks: 36,
                tokens: 2180,
                used_llm: true,
                used_ocr: false,
                confidence: "high",
                matched: 12,
                sampled: 12,
                max_level: 3,
                ocr_pages: 0,
                toc_pages: Some([3, 8]),
                offset: Some(12),
            },
            BatchSeed {
                name: "Designing Data-Intensive Applications.pdf",
                status: BatchStatus::Written,
                detail: "611页 · P.5-14 · +18 · 54条",
                progress: 1.0,
                ms: 3400.0,
                bookmarks: 54,
                tokens: 2840,
                used_llm: true,
                used_ocr: false,
                confidence: "high",
                matched: 14,
                sampled: 15,
                max_level: 3,
                ocr_pages: 0,
                toc_pages: Some([5, 14]),
                offset: Some(18),
            },
            BatchSeed {
                name: "现代操作系统（原书第4版）.pdf",
                status: BatchStatus::Skipped,
                detail: "780页 · 已有书签 · 跳过",
                progress: 1.0,
                ms: 200.0,
                bookmarks: 0,
                tokens: 0,
                used_llm: false,
                used_ocr: false,
                confidence: "",
                matched: 0,
                sampled: 0,
                max_level: 0,
                ocr_pages: 0,
                toc_pages: None,
                offset: None,
            },
            BatchSeed {
                name: "编译原理（龙书第2版）.pdf",
                status: BatchStatus::Written,
                detail: "632页 · P.4-11 · +16 · 48条",
                progress: 1.0,
                ms: 2600.0,
                bookmarks: 48,
                tokens: 2450,
                used_llm: false,
                used_ocr: false,
                confidence: "high",
                matched: 11,
                sampled: 11,
                max_level: 3,
                ocr_pages: 0,
                toc_pages: Some([4, 11]),
                offset: Some(16),
            },
            BatchSeed {
                name: "计算机网络：自顶向下方法.pdf",
                status: BatchStatus::Written,
                detail: "540页 · P.2-7 · +9 · 29条",
                progress: 1.0,
                ms: 1900.0,
                bookmarks: 29,
                tokens: 1950,
                used_llm: true,
                used_ocr: false,
                confidence: "high",
                matched: 9,
                sampled: 10,
                max_level: 2,
                ocr_pages: 0,
                toc_pages: Some([2, 7]),
                offset: Some(9),
            },
            BatchSeed {
                name: "Rust 编程之道（高清扫描版）.pdf",
                status: BatchStatus::Running,
                detail: "正在校准页码偏移 (3/4)...",
                progress: 0.64,
                ms: 0.0,
                bookmarks: 0,
                tokens: 0,
                used_llm: true,
                used_ocr: true,
                confidence: "",
                matched: 0,
                sampled: 0,
                max_level: 0,
                ocr_pages: 6,
                toc_pages: None,
                offset: None,
            },
            BatchSeed {
                name: "Linear Algebra Done Right 4th.pdf",
                status: BatchStatus::Pending,
                detail: "等待处理",
                progress: 0.0,
                ms: 0.0,
                bookmarks: 0,
                tokens: 0,
                used_llm: false,
                used_ocr: false,
                confidence: "",
                matched: 0,
                sampled: 0,
                max_level: 0,
                ocr_pages: 0,
                toc_pages: None,
                offset: None,
            },
        ];
        self.batch_running = false;
        self.batch_id = "#20261230-0853".to_owned();
        self.batch_started_at = Some(std::time::Instant::now());
        self.batch_items = batch_seed
            .into_iter()
            .map(|s| BatchItem {
                path: PathBuf::from(format!(r"D:\Books\InkMark_Output\{}", s.name)),
                name: s.name.to_owned(),
                status: s.status,
                detail: s.detail.to_owned(),
                progress: s.progress,
                elapsed_ms: s.ms,
                bookmarks: s.bookmarks,
                llm_tokens: s.tokens,
                used_llm: s.used_llm,
                used_ocr: s.used_ocr,
                confidence: s.confidence.to_owned(),
                matched_anchors: s.matched,
                sampled_anchors: s.sampled,
                has_nested_levels: s.max_level >= 2,
                max_level: s.max_level,
                ocr_pages: s.ocr_pages,
                toc_pages: s.toc_pages,
                offset: s.offset,
            })
            .collect();

        // Settings demo state
        self.prev_screen = ActiveScreen::Compare;
        self.cfg_llm_enabled = true;
        self.cfg_default_mode_idx = 0; // polish-scanned
        self.cfg_model = "qwen3.8-flash".to_owned();
        self.cfg_base_url =
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions".to_owned();
        self.toc_pages_input = "3 - 8".to_owned();
        self.offset_input = "+12".to_owned();

        // Split demo state (also exercises long-filename truncation)
        self.split_pdf_path = Some(PathBuf::from(
            r"D:\Books\Chen和Wang - 2017 - Theoretical analyses on orbital angular momentum modes in conventional graded-index multimode fibre.pdf",
        ));
        self.split_outline = self.working_nodes.clone();
        pdftools_core::toc_parser::compute_page_spans(&mut self.split_outline, 348);
        self.split_total_pages = 348;
        self.split_level = 1;
        self.split_output_dir = r"D:\Books\深度学习与计算机视觉实战_chapters".to_owned();
        self.split_report = Some(SplitReport {
            source_pdf: r"D:\Books\深度学习与计算机视觉实战.pdf".to_owned(),
            output_dir: self.split_output_dir.clone(),
            level: 1,
            chapters_created: 4,
            files: vec![
                SplitChapterFile {
                    index: 1,
                    title: "第 1 章 神经网络基础与反向传播".to_owned(),
                    path: r"D:\Books\深度学习与计算机视觉实战_chapters\01_第 1 章 神经网络基础与反向传播.pdf".to_owned(),
                    source_pages: [13, 39],
                    page_count: 27,
                    sub_bookmarks: 4,
                },
                SplitChapterFile {
                    index: 2,
                    title: "第 2 章 卷积神经网络 (CNN)".to_owned(),
                    path: r"D:\Books\深度学习与计算机视觉实战_chapters\02_第 2 章 卷积神经网络 (CNN).pdf".to_owned(),
                    source_pages: [40, 87],
                    page_count: 48,
                    sub_bookmarks: 4,
                },
                SplitChapterFile {
                    index: 3,
                    title: "第 3 章 目标检测与语义分割".to_owned(),
                    path: r"D:\Books\深度学习与计算机视觉实战_chapters\03_第 3 章 目标检测与语义分割.pdf".to_owned(),
                    source_pages: [88, 129],
                    page_count: 42,
                    sub_bookmarks: 3,
                },
                SplitChapterFile {
                    index: 4,
                    title: "第 4 章 循环神经网络与注意力机制".to_owned(),
                    path: r"D:\Books\深度学习与计算机视觉实战_chapters\04_第 4 章 循环神经网络与注意力机制.pdf".to_owned(),
                    source_pages: [130, 348],
                    page_count: 219,
                    sub_bookmarks: 3,
                },
            ],
        });

        // Audit demo state
        self.audit_target = r"D:\Books\CS_Library".to_owned();
        self.audit_results = vec![
            AuditPdfReport {
                pdf_path: r"D:\Books\CS_Library\深度学习与计算机视觉实战.pdf".to_owned(),
                total_pages: 348,
                is_scanned: false,
                bookmark_count: 36,
                levels: vec![1, 2, 3],
                page_label_count: 2,
                invalid_page_targets: 0,
                non_monotonic_entries: 0,
                healthy: true,
                issues: Vec::new(),
            },
            AuditPdfReport {
                pdf_path: r"D:\Books\CS_Library\Rust 编程之道（高清扫描版）.pdf".to_owned(),
                total_pages: 492,
                is_scanned: true,
                bookmark_count: 0,
                levels: Vec::new(),
                page_label_count: 0,
                invalid_page_targets: 0,
                non_monotonic_entries: 0,
                healthy: false,
                issues: vec![
                    "missing_outline".to_owned(),
                    "missing_page_labels".to_owned(),
                ],
            },
            AuditPdfReport {
                pdf_path: r"D:\Books\CS_Library\编译原理（龙书第2版）.pdf".to_owned(),
                total_pages: 632,
                is_scanned: false,
                bookmark_count: 28,
                levels: vec![1],
                page_label_count: 0,
                invalid_page_targets: 0,
                non_monotonic_entries: 2,
                healthy: false,
                issues: vec![
                    "flat_hierarchy_only_level_1".to_owned(),
                    "missing_page_labels".to_owned(),
                    "non_monotonic_entries:2".to_owned(),
                ],
            },
            AuditPdfReport {
                pdf_path: r"D:\Books\CS_Library\Designing Data-Intensive Applications.pdf".to_owned(),
                total_pages: 611,
                is_scanned: false,
                bookmark_count: 54,
                levels: vec![1, 2, 3],
                page_label_count: 2,
                invalid_page_targets: 0,
                non_monotonic_entries: 0,
                healthy: true,
                issues: Vec::new(),
            },
            AuditPdfReport {
                pdf_path: r"D:\Books\CS_Library\Linear Algebra Done Right 4th.pdf".to_owned(),
                total_pages: 390,
                is_scanned: false,
                bookmark_count: 0,
                levels: Vec::new(),
                page_label_count: 0,
                invalid_page_targets: 0,
                non_monotonic_entries: 0,
                healthy: false,
                issues: vec![
                    "missing_outline".to_owned(),
                    "missing_page_labels".to_owned(),
                ],
            },
        ];

        // Zotero demo state
        self.zotero_detected_dir = r"C:\Users\zf\Zotero".to_owned();
        self.zotero_items = vec![
            ZoteroPdfItem {
                key: "WSS39PFH".to_owned(),
                title: "Mathematics for Machine Learning (Deisenroth)".to_owned(),
                pdf_path: r"C:\Users\zf\Zotero\storage\WSS39PFH\mml-book.pdf".to_owned(),
                total_pages: Some(417),
                bookmark_count: Some(0),
                levels: Some(Vec::new()),
                needs_toc: Some(true),
            },
            ZoteroPdfItem {
                key: "8K7T2M9Q".to_owned(),
                title: "概率论与数理统计（第五版·高清扫描）".to_owned(),
                pdf_path: r"C:\Users\zf\Zotero\storage\8K7T2M9Q\概率论与数理统计.pdf".to_owned(),
                total_pages: Some(386),
                bookmark_count: Some(0),
                levels: Some(Vec::new()),
                needs_toc: Some(true),
            },
            ZoteroPdfItem {
                key: "N4RP5X2B".to_owned(),
                title: "Designing Data-Intensive Applications".to_owned(),
                pdf_path: r"C:\Users\zf\Zotero\storage\N4RP5X2B\ddia.pdf".to_owned(),
                total_pages: Some(611),
                bookmark_count: Some(54),
                levels: Some(vec![1, 2, 3]),
                needs_toc: Some(false),
            },
            ZoteroPdfItem {
                key: "J9VQ6C3L".to_owned(),
                title: "Pattern Recognition and Machine Learning (Bishop)".to_owned(),
                pdf_path: r"C:\Users\zf\Zotero\storage\J9VQ6C3L\prml.pdf".to_owned(),
                total_pages: Some(758),
                bookmark_count: Some(12),
                levels: Some(vec![1]),
                needs_toc: Some(true),
            },
            ZoteroPdfItem {
                key: "T2HZ8W4D".to_owned(),
                title: "深入理解计算机系统 (CSAPP 第3版)".to_owned(),
                pdf_path: r"C:\Users\zf\Zotero\storage\T2HZ8W4D\csapp3e.pdf".to_owned(),
                total_pages: Some(737),
                bookmark_count: Some(142),
                levels: Some(vec![1, 2, 3]),
                needs_toc: Some(false),
            },
        ];
        // Settings demo: show clear enabled switch + top connection test success banner
        self.cfg_llm_enabled = true;
        self.cfg_default_mode_idx = 0;
        self.cfg_notice = Some((
            "连接成功 (HTTP 200 · qwen3.8-flash · 485 ms)".to_owned(),
            true,
        ));
    }

    fn tick_screen_dumper(&mut self, ctx: &egui::Context) {
        let Some(ds) = self.dump_state.as_mut() else {
            return;
        };
        if ds.step >= DUMP_SEQUENCE.len() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        // Check if screenshot arrived from previous request
        let shot_image = ctx.input(|i| {
            i.events.iter().find_map(|ev| match ev {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });

        if ds.requested {
            if let Some(img) = shot_image {
                let (_, fname) = DUMP_SEQUENCE[ds.step];
                let _ = std::fs::create_dir_all(&ds.out_dir);
                let out_path = ds.out_dir.join(fname);
                let w = img.size[0] as u32;
                let h = img.size[1] as u32;
                let _ = image::save_buffer_with_format(
                    &out_path,
                    img.as_raw(),
                    w,
                    h,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                );
                ds.step += 1;
                ds.frames_waited = 0;
                ds.requested = false;
                if ds.step >= DUMP_SEQUENCE.len() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    let (next_screen, _) = DUMP_SEQUENCE[ds.step];
                    self.screen = next_screen;
                    self.batch_running = next_screen == ActiveScreen::Batch;
                    if next_screen == ActiveScreen::Settings {
                        self.prev_screen = ActiveScreen::Compare;
                    }
                    ctx.request_repaint();
                }
            } else {
                ctx.request_repaint();
            }
            return;
        }

        let (target_screen, _) = DUMP_SEQUENCE[ds.step];
        if self.screen != target_screen {
            self.screen = target_screen;
            self.batch_running = target_screen == ActiveScreen::Batch;
            if target_screen == ActiveScreen::Settings {
                self.prev_screen = ActiveScreen::Compare;
            }
            ds.frames_waited = 0;
            ctx.request_repaint();
            return;
        }

        ds.frames_waited += 1;
        if ds.frames_waited >= 6 {
            ds.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::UserData::default(),
            ));
        }
        ctx.request_repaint();
    }

    pub fn is_busy(&self) -> bool {
        self.busy || self.batch_running
    }

    pub fn is_demo_mode(&self) -> bool {
        self.dump_state.is_some()
    }

    pub fn show_toast(&mut self, msg: impl Into<String>, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.toast_msg = Some(msg.into());
        self.toast_until = Some(now + 3.5);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(3.5));
    }

    pub fn clear_toast(&mut self) {
        self.toast_msg = None;
        self.toast_until = None;
    }

    pub fn sync_settings_from_config(&mut self) {
        self.cfg_llm_enabled = self.config.default_llm_mode != "off";
        self.cfg_provider_idx = PROVIDERS
            .iter()
            .position(|(k, _)| *k == self.config.default_provider)
            .unwrap_or(0);
        self.cfg_model = self.config.default_model.clone();
        self.cfg_base_url = self.config.default_base_url.clone();
        self.cfg_default_mode_idx = SETTINGS_ACTIVE_LLM_MODES
            .iter()
            .position(|(m, _)| *m == self.config.default_llm_mode)
            .unwrap_or(0);
        if let Some(pos) = MODEL_PRESETS
            .iter()
            .position(|(k, _)| !k.is_empty() && *k == self.config.default_model)
        {
            self.model_preset_idx = pos;
        }
        self.cfg_notice = None;
    }

    pub fn load_provider_defaults_into_settings(&mut self, prov_key: &str) {
        let cfg = pdftools_core::config::load_config().unwrap_or_default();
        self.cfg_base_url = pdftools_core::config::get_llm_base_url_from(prov_key, &cfg);
        self.cfg_model = pdftools_core::config::get_llm_model_from(prov_key, &cfg);
    }

    pub fn effective_llm_summary(&self) -> String {
        match self.llm_choice {
            LlmChoice::Off => "离线".to_owned(),
            LlmChoice::Default => {
                if self.config.default_llm_mode == "off" {
                    "离线".to_owned()
                } else {
                    format!(
                        "{} · {}",
                        llm_mode_short_label(&self.config.default_llm_mode),
                        self.config.default_model
                    )
                }
            }
            LlmChoice::Model => {
                let key = MODEL_PRESETS
                    .get(self.model_preset_idx)
                    .map(|(k, _)| *k)
                    .unwrap_or("");
                let name = if key.is_empty() {
                    let s = self.custom_model_input.trim();
                    if s.is_empty() { "未填写" } else { s }
                } else {
                    key
                };
                name.to_owned()
            }
        }
    }

    fn build_auto_options(&self, dry_run: bool, force_override: Option<bool>) -> Result<AutoOptions, String> {
        let (llm_mode, llm_model) = match self.llm_choice {
            LlmChoice::Default => (None, None),
            LlmChoice::Off => (Some("off".to_owned()), None),
            LlmChoice::Model => {
                let key = MODEL_PRESETS
                    .get(self.model_preset_idx)
                    .map(|(k, _)| *k)
                    .unwrap_or("");
                let chosen = if key.is_empty() {
                    self.custom_model_input.trim().to_owned()
                } else {
                    key.to_owned()
                };
                if chosen.is_empty() {
                    return Err("请输入自定义模型名称或选择预设模型。".to_owned());
                }
                (Some("polish".to_owned()), Some(chosen))
            }
        };

        let toc_pages = {
            let s = self.toc_pages_input.trim();
            if s.is_empty() {
                None
            } else {
                Some(parse_page_range(s)?)
            }
        };
        let offset = {
            let s = self.offset_input.trim().trim_start_matches('+');
            if s.is_empty() {
                None
            } else {
                Some(s.parse::<i32>().map_err(|_| format!("手动偏移必须是整数: {s}"))?)
            }
        };

        Ok(AutoOptions {
            output_path: None,
            offset,
            toc_pages,
            llm_mode,
            llm_provider: None,
            llm_model,
            max_llm_tokens: None,
            dry_run,
            force: force_override.unwrap_or(self.force_write),
            write_page_labels: !self.no_page_labels,
            config_dir: None,
        })
    }

    pub fn load_single_pdf(&mut self, path: PathBuf, ctx: &egui::Context, go_compare: bool) {
        self.doc_gen = self.doc_gen.wrapping_add(1);
        let doc_gen = self.doc_gen;
        self.preview_req_id = self.preview_req_id.wrapping_add(1);
        self.auto_job_id = self.auto_job_id.wrapping_add(1);
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.inspect = None;
        self.last_error = None;
        self.last_auto = None;
        self.write_banner = None;
        self.editing_outline = false;
        self.preview_loading = false;
        self.preview_texture = None;
        self.preview_text_lines = None;
        self.preview_page_num = 1;
        self.working_nodes.clear();
        self.working_offset = 0;
        self.roman_start_page = None;
        if go_compare {
            self.screen = ActiveScreen::Compare;
        }
        self.busy = true;
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let inspect = PdfTocService::inspect(&path);
            let outline = if inspect.is_ok() {
                Some(PdfTocService::outline(&path, None))
            } else {
                None
            };
            let _ = tx.send(WorkerMsg::Inspected {
                doc_gen,
                inspect,
                outline,
            });
            repaint.request_repaint();
        });
    }

    pub fn set_preview_page(&mut self, page: usize, ctx: &egui::Context) {
        if let Some(info) = &self.inspect {
            let clamped = page.clamp(1, info.total_pages.max(1));
            self.preview_page_num = clamped;
            if self.is_demo_mode() {
                return;
            }
            let p = PathBuf::from(&info.pdf_path);
            self.set_preview_page_internal(Some(p), clamped, ctx);
        }
    }

    fn set_preview_page_internal(&mut self, path: Option<PathBuf>, page: usize, ctx: &egui::Context) {
        let Some(p) = path else {
            return;
        };
        self.preview_req_id = self.preview_req_id.wrapping_add(1);
        let req_id = self.preview_req_id;
        let doc_gen = self.doc_gen;
        self.preview_page_num = page;
        self.preview_loading = true;
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = PdfTocService::preview_page(&p, page);
            let _ = tx.send(WorkerMsg::PreviewLoaded {
                doc_gen,
                req_id,
                page,
                res,
            });
            repaint.request_repaint();
        });
    }

    pub fn trigger_auto_recognize(&mut self, ctx: &egui::Context) {
        if self.is_busy() {
            return;
        }
        let Some(info) = &self.inspect else {
            self.last_error = Some("请先打开一个 PDF 文件。".to_owned());
            return;
        };
        let opts = match self.build_auto_options(true, None) {
            Ok(o) => o,
            Err(e) => {
                self.last_error = Some(e);
                return;
            }
        };
        let pdf_path = PathBuf::from(&info.pdf_path);
        self.busy = true;
        self.last_error = None;
        self.write_banner = None;
        self.progress_pct = 0.05;
        self.progress_stage = AutoStage::DetectingToc;
        self.progress_detail = "正在探测目录页...".to_owned();
        self.detected_toc_pages = None;
        self.detected_offset = None;
        self.live_preview_entries.clear();
        self.auto_job_id = self.auto_job_id.wrapping_add(1);
        let job_id = self.auto_job_id;
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.screen = ActiveScreen::Recognizing;

        let cancel = self.cancel_flag.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let tx_p = tx.clone();
            let rp_p = repaint.clone();
            let res = PdfTocService::auto_with_progress_cancellable(
                &pdf_path,
                &opts,
                Some(cancel.clone()),
                move |prog| {
                let _ = tx_p.send(WorkerMsg::AutoProgress {
                    job_id,
                    progress: prog,
                });
                rp_p.request_repaint();
            });
            let _ = tx.send(WorkerMsg::AutoFinished {
                job_id,
                res: Box::new(res),
            });
            repaint.request_repaint();
        });
    }

    pub fn cancel_recognition(&mut self) {
        self.auto_job_id = self.auto_job_id.wrapping_add(1);
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.busy = false;
        self.screen = ActiveScreen::Compare;
    }

    pub fn adjust_working_offset(&mut self, delta: i32) {
        self.working_offset += delta;
        let max_p = self.inspect.as_ref().map(|i| i.total_pages as i32).unwrap_or(9999);
        for node in &mut self.working_nodes {
            if !node.is_absolute && !node.is_roman {
                if let Some(bp) = node.book_page {
                    node.pdf_page = (bp + self.working_offset).clamp(1, max_p.max(1));
                }
            }
        }
    }

    pub fn trigger_write_working_nodes(&mut self, ctx: &egui::Context, force: bool) {
        self.trigger_write_working_nodes_to(ctx, force, None);
    }

    pub fn trigger_write_working_nodes_to(
        &mut self,
        ctx: &egui::Context,
        force: bool,
        save_as: Option<PathBuf>,
    ) {
        if self.is_busy() {
            return;
        }
        let Some(info) = &self.inspect else {
            return;
        };
        if self.working_nodes.is_empty() {
            return;
        }
        let src_path = PathBuf::from(&info.pdf_path);
        let max_p = info.total_pages as i32;
        let mut nodes = self.working_nodes.clone();
        if force {
            for n in &mut nodes {
                n.pdf_page = n.pdf_page.clamp(1, max_p.max(1));
            }
        }
        let offset = self.working_offset;
        let write_labels = !self.no_page_labels;
        let roman_start = self.roman_start_page;
        self.busy = true;
        self.last_error = None;

        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let dest_name = save_as.as_ref().and_then(|d| {
                if d != &src_path {
                    Some(
                        d.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("output.pdf")
                            .to_owned(),
                    )
                } else {
                    None
                }
            });
            let out_opt = save_as.as_deref().filter(|&d| d != src_path.as_path());
            let res = PdfTocService::write_nodes_to(
                &src_path,
                out_opt,
                &mut nodes,
                offset,
                write_labels,
                roman_start,
            );
            let _ = tx.send(WorkerMsg::WriteFinished { dest_name, res });
            repaint.request_repaint();
        });
    }

    pub fn import_toc_txt(&mut self, path: &Path) -> Result<usize, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("读取目录文本失败: {e}"))?;
        let max_p = self.inspect.as_ref().map(|i| i.total_pages as i32).unwrap_or(9999);
        let mut nodes = pdftools_core::toc_parser::parse_toc_text(&text)?;
        if nodes.is_empty() {
            return Err("未在文件中解析到有效目录条目（支持 level\\ttitle\\tpage 或缩进格式）".to_owned());
        }
        for n in &mut nodes {
            if n.pdf_page < 1 {
                if let Some(bp) = n.book_page {
                    n.pdf_page = (bp + self.working_offset).clamp(1, max_p.max(1));
                } else {
                    n.pdf_page = 1;
                }
            } else {
                n.pdf_page = n.pdf_page.clamp(1, max_p.max(1));
            }
        }
        let count = nodes.len();
        self.working_nodes = nodes;
        self.last_error = None;
        self.write_banner = Some(format!("已导入 {count} 条目录"));
        Ok(count)
    }

    pub fn export_toc_txt(&self, path: &Path) -> Result<usize, String> {
        let content = pdftools_core::toc_parser::format_toc_text(&self.working_nodes, true);
        std::fs::write(path, content).map_err(|e| format!("导出目录文本失败: {e}"))?;
        Ok(self.working_nodes.len())
    }

    pub fn load_split_pdf(&mut self, path: PathBuf, ctx: &egui::Context) {
        let default_dir = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!(
                "{}_chapters",
                path.file_stem().and_then(|s| s.to_str()).unwrap_or("book")
            ));
        self.split_pdf_path = Some(path.clone());
        self.split_output_dir = default_dir.display().to_string();
        self.split_outline.clear();
        self.split_total_pages = 0;
        self.split_report = None;
        self.split_error = None;
        self.split_running = true;

        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = PdfTocService::outline(&path, None);
            let _ = tx.send(WorkerMsg::SplitOutlineLoaded { path, res });
            repaint.request_repaint();
        });
    }

    pub fn run_split(&mut self, ctx: &egui::Context) {
        if self.split_running {
            return;
        }
        let Some(path) = self.split_pdf_path.clone() else {
            self.split_error = Some("请先选择一个带有书签目录的 PDF 文件。".to_owned());
            return;
        };
        let level = self.split_level.max(1);
        let out_dir = {
            let s = self.split_output_dir.trim();
            if s.is_empty() {
                None
            } else {
                Some(PathBuf::from(s))
            }
        };
        self.split_running = true;
        self.split_error = None;
        self.split_report = None;

        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = PdfTocService::split(&path, level, out_dir.as_deref());
            let _ = tx.send(WorkerMsg::SplitDone(res));
            repaint.request_repaint();
        });
    }

    pub fn open_folder_in_os(dir: &str) {
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(dir).spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
        }
    }

    pub fn run_audit(&mut self, target: String, ctx: &egui::Context) {
        if self.audit_running || target.trim().is_empty() {
            return;
        }
        self.audit_target = target.clone();
        self.audit_running = true;
        self.audit_error = None;
        self.audit_notice = None;
        self.audit_results.clear();

        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = PdfTocService::audit_path(&target);
            let _ = tx.send(WorkerMsg::AuditDone(res));
            repaint.request_repaint();
        });
    }

    pub fn add_missing_toc_audit_to_batch(&mut self) -> usize {
        let missing: Vec<PathBuf> = self
            .audit_results
            .iter()
            .filter(|r| r.issues.iter().any(|iss| iss == "missing_outline"))
            .map(|r| PathBuf::from(&r.pdf_path))
            .collect();
        let added = self.add_batch_files(missing);
        self.audit_notice = Some(if added > 0 {
            format!("已将 {added} 本缺目录 PDF 加入全自动批量队列")
        } else {
            "缺目录 PDF 已全部在批量队列中".to_owned()
        });
        added
    }

    pub fn trigger_zotero_scan(&mut self, ctx: &egui::Context) {
        if self.zotero_loading {
            self.zotero_job_id = self.zotero_job_id.wrapping_add(1);
            self.zotero_rescan_pending = true;
            return;
        }
        let explicit_dir = {
            let s = self.zotero_dir_input.trim();
            if s.is_empty() {
                None
            } else {
                Some(PathBuf::from(s))
            }
        };
        let query = {
            let s = self.zotero_query.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_owned())
            }
        };
        let missing_only = self.zotero_missing_only;
        let inspect_pdfs = self.zotero_inspect_pdfs;
        self.zotero_job_id = self.zotero_job_id.wrapping_add(1);
        let job_id = self.zotero_job_id;
        self.zotero_rescan_pending = false;
        self.zotero_loading = true;
        self.zotero_error = None;
        self.zotero_notice = None;

        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = PdfTocService::zotero_list(
                query.as_deref(),
                explicit_dir.as_deref(),
                None,
                missing_only,
                inspect_pdfs,
                ZOTERO_SCAN_LIMIT,
            );
            let _ = tx.send(WorkerMsg::ZoteroDone { job_id, res });
            repaint.request_repaint();
        });
    }

    pub fn add_batch_files(&mut self, paths: Vec<PathBuf>) -> usize {
        let mut added = 0;
        for p in paths {
            if self.batch_items.iter().any(|b| b.path == p) {
                continue;
            }
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("book.pdf")
                .to_owned();
            self.batch_items.push(BatchItem {
                path: p,
                name,
                status: BatchStatus::Pending,
                detail: "等待处理".to_owned(),
                progress: 0.0,
                elapsed_ms: 0.0,
                bookmarks: 0,
                llm_tokens: 0,
                used_llm: false,
                used_ocr: false,
                confidence: String::new(),
                matched_anchors: 0,
                sampled_anchors: 0,
                has_nested_levels: false,
                max_level: 0,
                ocr_pages: 0,
                toc_pages: None,
                offset: None,
            });
            added += 1;
        }
        added
    }

    pub fn add_batch_folder(&mut self, dir: &Path) -> usize {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(cur) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&cur) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                {
                    found.push(p);
                }
            }
        }
        found.sort();
        let added = self.add_batch_files(found);
        self.batch_notice = Some((
            if added > 0 {
                format!("已从文件夹导入 {added} 个 PDF 文件")
            } else {
                "所选文件夹下未发现新的 PDF 文件".to_owned()
            },
            added > 0,
        ));
        added
    }

    pub fn start_batch(&mut self, ctx: &egui::Context) {
        if self.batch_running || self.batch_items.is_empty() {
            return;
        }
        for it in &mut self.batch_items {
            reset_batch_item(it);
        }
        self.batch_id = current_batch_id();
        self.batch_retry_count = 0;
        self.batch_notice = None;
        let indices: Vec<usize> = (0..self.batch_items.len()).collect();
        self.spawn_batch_jobs(indices, ctx);
    }

    pub fn retry_failed_batch(&mut self, ctx: &egui::Context) {
        if self.batch_running {
            return;
        }
        let failed_indices: Vec<usize> = self
            .batch_items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| matches!(it.status, BatchStatus::Failed(_)).then_some(i))
            .collect();
        if failed_indices.is_empty() {
            return;
        }
        for &idx in &failed_indices {
            if let Some(it) = self.batch_items.get_mut(idx) {
                reset_batch_item(it);
            }
        }
        if self.batch_id.is_empty() {
            self.batch_id = current_batch_id();
        }
        self.batch_retry_count += 1;
        self.batch_notice = None;
        self.spawn_batch_jobs(failed_indices, ctx);
    }

    fn spawn_batch_jobs(&mut self, indices: Vec<usize>, ctx: &egui::Context) {
        let opts = match self.build_auto_options(false, None) {
            Ok(o) => o,
            Err(e) => {
                self.batch_notice = Some((e, false));
                return;
            }
        };
        let skip_existing = self.batch_skip_existing;
        let jobs: Vec<(usize, PathBuf)> = indices
            .into_iter()
            .filter_map(|i| self.batch_items.get(i).map(|it| (i, it.path.clone())))
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.batch_running = true;
        self.batch_started_at = Some(std::time::Instant::now());
        self.batch_cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.batch_cancel.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();

        std::thread::spawn(move || {
            for (idx, path) in jobs {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let _ = tx.send(WorkerMsg::BatchItemUpdated {
                    idx,
                    status: BatchStatus::Running,
                    detail: "正在检查 PDF...".to_owned(),
                    elapsed_ms: 0.0,
                    bookmarks: 0,
                    llm_tokens: 0,
                    used_llm: false,
                    used_ocr: false,
                    confidence: String::new(),
                    matched_anchors: 0,
                    sampled_anchors: 0,
                    max_level: 0,
                    ocr_pages: 0,
                    toc_pages: None,
                    offset: None,
                });
                let _ = tx.send(WorkerMsg::BatchItemProgress {
                    idx,
                    percent: 0.05,
                    detail: "正在检查 PDF...".to_owned(),
                });
                repaint.request_repaint();

                if skip_existing {
                    match PdfTocService::inspect(&path) {
                        Ok(info) => {
                            if info.bookmark_count > 0 {
                                let _ = tx.send(WorkerMsg::BatchItemUpdated {
                                    idx,
                                    status: BatchStatus::Skipped,
                                    detail: format!(
                                        "{} 页 · 已有 {} 条书签，跳过",
                                        info.total_pages, info.bookmark_count
                                    ),
                                    elapsed_ms: 50.0,
                                    bookmarks: 0,
                                    llm_tokens: 0,
                                    used_llm: false,
                                    used_ocr: false,
                                    confidence: String::new(),
                                    matched_anchors: 0,
                                    sampled_anchors: 0,
                                    max_level: 0,
                                    ocr_pages: 0,
                                    toc_pages: None,
                                    offset: None,
                                });
                                repaint.request_repaint();
                                continue;
                            }
                        }
                        Err(e) => {
                            let msg = format!("预检书签失败，已跳过保护原件: {e}");
                            let _ = tx.send(WorkerMsg::BatchItemUpdated {
                                idx,
                                status: BatchStatus::Failed(msg.clone()),
                                detail: msg,
                                elapsed_ms: 0.0,
                                bookmarks: 0,
                                llm_tokens: 0,
                                used_llm: false,
                                used_ocr: false,
                                confidence: String::new(),
                                matched_anchors: 0,
                                sampled_anchors: 0,
                                max_level: 0,
                                ocr_pages: 0,
                                toc_pages: None,
                                offset: None,
                            });
                            repaint.request_repaint();
                            continue;
                        }
                    }
                }

                let tx_p = tx.clone();
                let rp_p = repaint.clone();
                match PdfTocService::auto_with_progress_cancellable(
                    &path,
                    &opts,
                    Some(cancel.clone()),
                    move |prog| {
                    let _ = tx_p.send(WorkerMsg::BatchItemProgress {
                        idx,
                        percent: prog.percent.clamp(0.05, 0.98),
                        detail: prog.detail,
                    });
                    rp_p.request_repaint();
                }) {
                    Ok(rep) => {
                        let tok = rep.llm_usage.get("total_tokens").copied().unwrap_or(0);
                        let is_written = rep.status == "written";
                        let status = if is_written {
                            BatchStatus::Written
                        } else {
                            BatchStatus::Failed(rep.status.clone())
                        };
                        let max_level = rep.entries.iter().map(|n| n.level).max().unwrap_or(0);
                        let sign = if rep.offset.offset >= 0 { "+" } else { "" };
                        let _ = tx.send(WorkerMsg::BatchItemUpdated {
                            idx,
                            status,
                            detail: format!(
                                "{}页 · P.{}-{} · {sign}{} · {}条",
                                rep.total_pages,
                                rep.toc_pages[0],
                                rep.toc_pages[1],
                                rep.offset.offset,
                                rep.entry_count
                            ),
                            elapsed_ms: rep.elapsed_ms,
                            bookmarks: if is_written { rep.entry_count } else { 0 },
                            llm_tokens: tok,
                            used_llm: rep.llm_used,
                            used_ocr: rep.ocr_pages_count > 0,
                            confidence: rep.verification.confidence.clone(),
                            matched_anchors: rep.verification.matched_anchors,
                            sampled_anchors: rep.verification.sampled_anchors,
                            max_level,
                            ocr_pages: rep.ocr_pages_count,
                            toc_pages: Some(rep.toc_pages),
                            offset: Some(rep.offset.offset),
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerMsg::BatchItemUpdated {
                            idx,
                            status: BatchStatus::Failed(e.clone()),
                            detail: e,
                            elapsed_ms: 0.0,
                            bookmarks: 0,
                            llm_tokens: 0,
                            used_llm: false,
                            used_ocr: false,
                            confidence: String::new(),
                            matched_anchors: 0,
                            sampled_anchors: 0,
                            max_level: 0,
                            ocr_pages: 0,
                            toc_pages: None,
                            offset: None,
                        });
                    }
                }
                repaint.request_repaint();
            }
            let _ = tx.send(WorkerMsg::BatchDone);
            repaint.request_repaint();
        });
    }

    pub fn export_batch_report(&self, out_path: &Path) -> Result<(), String> {
        let total = self.batch_items.len();
        let written = self
            .batch_items
            .iter()
            .filter(|i| matches!(i.status, BatchStatus::Written))
            .count();
        let skipped = self
            .batch_items
            .iter()
            .filter(|i| matches!(i.status, BatchStatus::Skipped))
            .count();
        let failed = self
            .batch_items
            .iter()
            .filter(|i| matches!(i.status, BatchStatus::Failed(_)))
            .count();
        let total_bookmarks: usize = self.batch_items.iter().map(|i| i.bookmarks).sum();
        let total_tokens: u64 = self.batch_items.iter().map(|i| i.llm_tokens).sum();
        let total_elapsed_ms: f64 = self.batch_items.iter().map(|i| i.elapsed_ms).sum();
        let total_matched: usize = self.batch_items.iter().map(|i| i.matched_anchors).sum();
        let total_sampled: usize = self.batch_items.iter().map(|i| i.sampled_anchors).sum();
        let nested_books = self
            .batch_items
            .iter()
            .filter(|i| matches!(i.status, BatchStatus::Written) && i.has_nested_levels)
            .count();

        let items_json: Vec<serde_json::Value> = self
            .batch_items
            .iter()
            .map(|it| {
                let status_str = match &it.status {
                    BatchStatus::Pending => "pending",
                    BatchStatus::Running => "running",
                    BatchStatus::Written => "written",
                    BatchStatus::Skipped => "skipped",
                    BatchStatus::Failed(_) => "failed",
                };
                serde_json::json!({
                    "name": it.name,
                    "path": it.path.to_string_lossy(),
                    "status": status_str,
                    "detail": it.detail,
                    "elapsed_ms": it.elapsed_ms,
                    "bookmarks": it.bookmarks,
                    "llm_tokens": it.llm_tokens,
                    "used_llm": it.used_llm,
                    "used_ocr": it.used_ocr,
                    "ocr_pages": it.ocr_pages,
                    "confidence": it.confidence,
                    "matched_anchors": it.matched_anchors,
                    "sampled_anchors": it.sampled_anchors,
                    "has_nested_levels": it.has_nested_levels,
                    "max_level": it.max_level,
                    "toc_pages": it.toc_pages,
                    "offset": it.offset,
                })
            })
            .collect();

        let report = serde_json::json!({
            "batch_id": if self.batch_id.is_empty() { "unstarted" } else { self.batch_id.as_str() },
            "execution_mode": "sequential",
            "summary": {
                "total": total,
                "written": written,
                "skipped": skipped,
                "failed": failed,
                "retries": self.batch_retry_count,
                "total_bookmarks": total_bookmarks,
                "total_tokens": total_tokens,
                "total_elapsed_ms": total_elapsed_ms,
                "matched_anchors": total_matched,
                "sampled_anchors": total_sampled,
                "anchor_hit_rate": if total_sampled > 0 { total_matched as f64 / total_sampled as f64 } else { 0.0 },
                "nested_books": nested_books,
                "nested_rate": if written > 0 { nested_books as f64 / written as f64 } else { 0.0 },
            },
            "items": items_json,
        });
        let pretty = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("序列化报告失败: {e}"))?;
        std::fs::write(out_path, pretty).map_err(|e| format!("写入报告文件失败: {e}"))
    }

    pub fn set_dark_mode(&mut self, dark: bool, ctx: &egui::Context) {
        self.dark_mode = dark;
        theme::apply_inkmark_theme(ctx, dark);
        self.save_ui_state();
    }

    pub fn remove_recent_task(&mut self, idx: usize) {
        if idx < self.recent_tasks.len() {
            self.recent_tasks.remove(idx);
            self.save_ui_state();
        }
    }

    pub fn refresh_config(&mut self) {
        self.config = PdfTocService::config_show();
        self.sync_settings_from_config();
    }

    fn load_ui_state(&mut self, ctx: &egui::Context) {
        let Some(path) = ui_state_path() else {
            return;
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return;
        };
        if let Some(dark) = val.get("dark_mode").and_then(|v| v.as_bool()) {
            self.dark_mode = dark;
            theme::apply_inkmark_theme(ctx, dark);
        }
        if let Some(arr) = val.get("recent_tasks").and_then(|v| v.as_array()) {
            let mut tasks = Vec::new();
            for item in arr.iter().take(8) {
                let Some(label) = item.get("label").and_then(|v| v.as_str()) else {
                    continue;
                };
                let path_s = item
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                let status_label = item
                    .get("status_label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                let time_label = item
                    .get("time_label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                let is_success = item
                    .get("is_success")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                tasks.push(RecentTask {
                    label: label.to_owned(),
                    path: path_s,
                    status_label,
                    time_label,
                    is_success,
                });
            }
            self.recent_tasks = tasks;
        }
    }

    fn save_ui_state(&self) {
        if self.is_demo_mode() {
            return;
        }
        let Some(path) = ui_state_path() else {
            return;
        };
        let tasks_json: Vec<serde_json::Value> = self
            .recent_tasks
            .iter()
            .take(8)
            .map(|t| {
                serde_json::json!({
                    "label": t.label,
                    "path": t.path,
                    "status_label": t.status_label,
                    "time_label": t.time_label,
                    "is_success": t.is_success,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "dark_mode": self.dark_mode,
            "recent_tasks": tasks_json,
        });
        if let Ok(s) = serde_json::to_string_pretty(&payload) {
            let _ = std::fs::write(path, s);
        }
    }

    pub fn cancel_batch(&mut self) {
        self.batch_cancel.store(true, Ordering::Relaxed);
        self.batch_running = false;
    }

    pub fn trigger_test_connection(&mut self, ctx: &egui::Context) {
        let prov = PROVIDERS
            .get(self.cfg_provider_idx)
            .unwrap_or(&PROVIDERS[0])
            .0
            .to_owned();
        let url = self.cfg_base_url.clone();
        let model = self.cfg_model.clone();
        let key = if self.cfg_api_key.trim().is_empty() {
            None
        } else {
            Some(self.cfg_api_key.trim().to_owned())
        };
        self.cfg_testing = true;
        self.cfg_notice = None;
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let res = PdfTocService::test_llm_connection(&prov, &url, &model, key);
            let _ = tx.send(WorkerMsg::ConnTested(res));
            repaint.request_repaint();
        });
    }

    fn record_recent(&mut self, label: String, path: String, status_label: String, is_success: bool) {
        self.recent_tasks.retain(|t| t.path != path || path.is_empty());
        self.recent_tasks.insert(
            0,
            RecentTask {
                label,
                path,
                status_label,
                time_label: current_time_label(),
                is_success,
            },
        );
        self.recent_tasks.truncate(8);
        self.save_ui_state();
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                WorkerMsg::Inspected {
                    doc_gen,
                    inspect,
                    outline,
                } => {
                    if doc_gen != self.doc_gen {
                        continue;
                    }
                    self.busy = false;
                    match inspect {
                        Ok(info) => {
                            let path = PathBuf::from(&info.pdf_path);
                            self.preview_page_num = 1;
                            self.set_preview_page_internal(Some(path), 1, ctx);
                            let name = Path::new(&info.pdf_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or(&info.pdf_path)
                                .to_owned();
                            let p = info.pdf_path.clone();
                            self.inspect = Some(info);
                            self.record_recent(name, p, "目录校对".to_owned(), false);
                        }
                        Err(e) => {
                            self.inspect = None;
                            self.last_error = Some(e);
                        }
                    }
                    if let Some(Ok(out)) = outline {
                        self.working_nodes = out.entries;
                    }
                }
                WorkerMsg::PreviewLoaded {
                    doc_gen,
                    req_id,
                    page,
                    res,
                } => {
                    if doc_gen != self.doc_gen
                        || req_id != self.preview_req_id
                        || page != self.preview_page_num
                    {
                        continue;
                    }
                    self.preview_loading = false;
                    match res {
                        Ok(PagePreview::Image { width, height, rgba }) => {
                            let color_img = egui::ColorImage::from_rgba_unmultiplied(
                                [width as usize, height as usize],
                                &rgba,
                            );
                            self.preview_texture = Some(ctx.load_texture(
                                format!("pdf_preview_{page}"),
                                color_img,
                                egui::TextureOptions::LINEAR,
                            ));
                            self.preview_text_lines = None;
                        }
                        Ok(PagePreview::TextLines(lines)) => {
                            self.preview_texture = None;
                            self.preview_text_lines = Some(lines);
                        }
                        Err(_) => {
                            self.preview_texture = None;
                            self.preview_text_lines = None;
                        }
                    }
                }
                WorkerMsg::AutoProgress {
                    job_id,
                    progress: prog,
                } => {
                    if job_id != self.auto_job_id {
                        continue;
                    }
                    self.progress_pct = prog.percent;
                    self.progress_stage = prog.stage;
                    self.progress_detail = prog.detail;
                    if let Some(tp) = prog.detected_toc_pages {
                        self.detected_toc_pages = Some(tp);
                    }
                    if let Some(off) = prog.detected_offset {
                        self.detected_offset = Some(off);
                    }
                    if !prog.preview_entries.is_empty() {
                        self.live_preview_entries = prog.preview_entries;
                    }
                }
                WorkerMsg::AutoFinished { job_id, res: boxed } => {
                    if job_id != self.auto_job_id {
                        continue;
                    }
                    self.busy = false;
                    match *boxed {
                        Ok(rep) => {
                            self.working_offset = rep.offset.offset;
                            self.roman_start_page = rep.roman_start_page;
                            if !rep.entries.is_empty() {
                                self.working_nodes = rep.entries.clone();
                            }
                            let toc_first = rep.toc_pages[0].max(1);
                            self.set_preview_page(toc_first, ctx);
                            self.last_auto = Some(rep);
                            if self.screen == ActiveScreen::Recognizing {
                                self.screen = ActiveScreen::Compare;
                            }
                        }
                        Err(e) => {
                            if e != "已取消识别" {
                                self.last_error = Some(e);
                            }
                            if self.screen == ActiveScreen::Recognizing {
                                self.screen = ActiveScreen::Compare;
                            }
                        }
                    }
                }
                WorkerMsg::WriteFinished { dest_name, res } => {
                    self.busy = false;
                    match res {
                        Ok(w) => {
                            self.write_banner = Some(match &dest_name {
                                Some(name) => format!(
                                    "已另存至 {name} ({} 条, {:.0} ms)",
                                    w.bookmark_count, w.elapsed_ms
                                ),
                                None => format!(
                                    "已写入 {} 条 ({:.0} ms)",
                                    w.bookmark_count, w.elapsed_ms
                                ),
                            });
                            if dest_name.is_none() {
                                if let Some(info) = &mut self.inspect {
                                    info.bookmark_count = w.bookmark_count;
                                    if w.page_labels_written {
                                        info.page_labels_count = info.page_labels_count.max(2);
                                    }
                                    let name = Path::new(&info.pdf_path)
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&info.pdf_path)
                                        .to_owned();
                                    let p = info.pdf_path.clone();
                                    self.record_recent(name, p, "已写入".to_owned(), true);
                                }
                                self.last_auto = None;
                            }
                        }
                        Err(e) => self.last_error = Some(e),
                    }
                }
                WorkerMsg::BatchItemProgress {
                    idx,
                    percent,
                    detail,
                } => {
                    if let Some(item) = self.batch_items.get_mut(idx) {
                        if matches!(item.status, BatchStatus::Running) {
                            item.progress = percent.clamp(0.0, 1.0);
                            if !detail.is_empty() {
                                item.detail = detail;
                            }
                        }
                    }
                }
                WorkerMsg::BatchItemUpdated {
                    idx,
                    status,
                    detail,
                    elapsed_ms,
                    bookmarks,
                    llm_tokens,
                    used_llm,
                    used_ocr,
                    confidence,
                    matched_anchors,
                    sampled_anchors,
                    max_level,
                    ocr_pages,
                    toc_pages,
                    offset,
                } => {
                    if let Some(item) = self.batch_items.get_mut(idx) {
                        item.progress = match &status {
                            BatchStatus::Pending => 0.0,
                            BatchStatus::Running => item.progress.max(0.05),
                            BatchStatus::Written | BatchStatus::Skipped | BatchStatus::Failed(_) => 1.0,
                        };
                        item.status = status;
                        item.detail = detail;
                        if elapsed_ms > 0.0 {
                            item.elapsed_ms = elapsed_ms;
                        }
                        if bookmarks > 0 {
                            item.bookmarks = bookmarks;
                        }
                        item.llm_tokens += llm_tokens;
                        item.used_llm |= used_llm;
                        item.used_ocr |= used_ocr;
                        if !confidence.is_empty() {
                            item.confidence = confidence;
                        }
                        if sampled_anchors > 0 {
                            item.matched_anchors = matched_anchors;
                            item.sampled_anchors = sampled_anchors;
                        }
                        if max_level > 0 {
                            item.max_level = max_level;
                            item.has_nested_levels = max_level >= 2;
                        }
                        if ocr_pages > 0 {
                            item.ocr_pages = ocr_pages;
                        }
                        if toc_pages.is_some() {
                            item.toc_pages = toc_pages;
                        }
                        if offset.is_some() {
                            item.offset = offset;
                        }
                    }
                }
                WorkerMsg::BatchDone => {
                    self.batch_running = false;
                    self.batch_started_at = None;
                    let total = self.batch_items.len();
                    let ok = self
                        .batch_items
                        .iter()
                        .filter(|i| matches!(i.status, BatchStatus::Written | BatchStatus::Skipped))
                        .count();
                    if total > 0 {
                        self.record_recent(
                            format!("批量任务 ({total} 本)"),
                            String::new(),
                            format!("{:.0}%", ok as f32 / total as f32 * 100.0),
                            ok == total,
                        );
                    }
                }
                WorkerMsg::ConnTested(res) => {
                    self.cfg_testing = false;
                    self.cfg_notice = match res {
                        Ok(msg) => Some((msg, true)),
                        Err(e) => Some((e, false)),
                    };
                }
                WorkerMsg::SplitOutlineLoaded { path, res } => {
                    self.split_running = false;
                    if self.split_pdf_path.as_ref() != Some(&path) {
                        continue;
                    }
                    match res {
                        Ok(out) => {
                            self.split_total_pages = out.total_pages;
                            self.split_outline = out.entries;
                            if self.split_outline.is_empty() {
                                self.split_error = Some(
                                    "该 PDF 暂无书签目录，请先在「目录自动写入」中识别并写入目录。"
                                        .to_owned(),
                                );
                            }
                        }
                        Err(e) => self.split_error = Some(e),
                    }
                }
                WorkerMsg::SplitDone(res) => {
                    self.split_running = false;
                    match res {
                        Ok(rep) => {
                            let label = Path::new(&rep.source_pdf)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("book.pdf")
                                .to_owned();
                            let src_p = rep.source_pdf.clone();
                            let cnt = rep.chapters_created;
                            self.split_report = Some(rep);
                            self.record_recent(label, src_p, format!("拆分 {cnt} 章"), true);
                        }
                        Err(e) => self.split_error = Some(e),
                    }
                }
                WorkerMsg::AuditDone(res) => {
                    self.audit_running = false;
                    match res {
                        Ok(AuditReport::Single(r)) => {
                            self.audit_results = vec![r];
                        }
                        Ok(AuditReport::Dir(d)) => {
                            self.audit_results = d.results;
                        }
                        Err(e) => self.audit_error = Some(e),
                    }
                }
                WorkerMsg::ZoteroDone { job_id, res } => {
                    if job_id != self.zotero_job_id {
                        if self.zotero_rescan_pending {
                            self.zotero_loading = false;
                            self.zotero_rescan_pending = false;
                            self.trigger_zotero_scan(ctx);
                        }
                        continue;
                    }
                    self.zotero_loading = false;
                    match res {
                        Ok(rep) => {
                            self.zotero_detected_dir = rep.zotero_dir;
                            self.zotero_truncated = rep.items.len() >= ZOTERO_SCAN_LIMIT;
                            self.zotero_items = rep.items;
                        }
                        Err(e) => {
                            self.zotero_truncated = false;
                            self.zotero_error = Some(e);
                        }
                    }
                    if self.zotero_rescan_pending {
                        self.zotero_rescan_pending = false;
                        self.trigger_zotero_scan(ctx);
                    }
                }
            }
        }
    }

    fn open_incoming_paths(&mut self, incoming: Vec<PathBuf>, ctx: &egui::Context) {
        if incoming.is_empty() {
            return;
        }
        let mut pdfs = Vec::new();
        let mut dirs = Vec::new();
        for p in incoming {
            if p.is_dir() {
                dirs.push(p);
            } else if p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            {
                pdfs.push(p);
            }
        }
        if !dirs.is_empty() {
            for d in &dirs {
                self.add_batch_folder(d);
            }
            if !pdfs.is_empty() {
                self.add_batch_files(pdfs);
            }
            self.screen = ActiveScreen::Batch;
            return;
        }
        if pdfs.is_empty() {
            return;
        }
        if pdfs.len() > 1
            || self.screen == ActiveScreen::Batch
            || self.import_mode == ImportMode::Batch
        {
            self.add_batch_files(pdfs);
            self.screen = ActiveScreen::Batch;
        } else {
            self.load_single_pdf(pdfs[0].clone(), ctx, true);
        }
    }

    fn handle_file_drop(&mut self, ctx: &egui::Context) {
        let pending = macos_open_events::drain_pending_paths();
        if !pending.is_empty() {
            self.open_incoming_paths(pending, ctx);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        self.open_incoming_paths(dropped, ctx);
    }

    fn render_drop_overlay(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let p = theme::InkPalette::from_mode(self.dark_mode);
        let rect = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("inkmark_drop_overlay"),
        ));
        let scrim = if p.is_dark() {
            Color32::from_rgba_unmultiplied(10, 18, 30, 168)
        } else {
            Color32::from_rgba_unmultiplied(0xA5, 0xD1, 0xFF, 64)
        };
        painter.rect_filled(rect, 0.0, scrim);
        painter.rect_stroke(
            rect.shrink(10.0),
            12.0,
            Stroke::new(2.0_f32, p.secondary),
            egui::StrokeKind::Inside,
        );
        let badge = egui::Rect::from_center_size(rect.center(), egui::Vec2::new(260.0, 56.0));
        painter.rect(
            badge,
            egui::CornerRadius::same(14),
            p.card,
            Stroke::new(1.5_f32, p.secondary),
            egui::StrokeKind::Inside,
        );
        painter.text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            "松开以导入 PDF",
            egui::FontId::proportional(17.0),
            p.text,
        );
    }
}

impl eframe::App for InkMarkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker(ctx);
        self.handle_file_drop(ctx);

        if self.toast_msg.is_some() {
            if let Some(until) = self.toast_until {
                let now = ctx.input(|i| i.time);
                if now >= until {
                    self.clear_toast();
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                        (until - now).clamp(0.05, 0.5),
                    ));
                }
            }
        }

        let p = theme::InkPalette::from_mode(self.dark_mode);
        screens::render_top_bar(self, ctx, p);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.surface_low)
                    .inner_margin(egui::Margin::symmetric(24, 16)),
            )
            .show(ctx, |ui| match self.screen {
                ActiveScreen::Toolbox => screens::render_toolbox(self, ui, ctx, p),
                ActiveScreen::Import => screens::render_import(self, ui, ctx, p),
                ActiveScreen::Recognizing => screens::render_recognizing(self, ui, p),
                ActiveScreen::Compare => screens::render_compare(self, ui, ctx, p),
                ActiveScreen::Batch => screens::render_batch(self, ui, ctx, p),
                ActiveScreen::Settings => screens::render_settings(self, ui, ctx, p),
                ActiveScreen::Split => screens::render_split(self, ui, ctx, p),
                ActiveScreen::Audit => screens::render_audit(self, ui, ctx, p),
                ActiveScreen::Zotero => screens::render_zotero(self, ui, ctx, p),
            });

        screens::render_toast(self, ctx, p);
        self.render_drop_overlay(ctx);
        self.tick_screen_dumper(ctx);
    }
}

fn reset_batch_item(it: &mut BatchItem) {
    it.status = BatchStatus::Pending;
    it.detail = "等待处理".to_owned();
    it.progress = 0.0;
    it.elapsed_ms = 0.0;
    it.bookmarks = 0;
    it.llm_tokens = 0;
    it.used_llm = false;
    it.used_ocr = false;
    it.confidence.clear();
    it.matched_anchors = 0;
    it.sampled_anchors = 0;
    it.has_nested_levels = false;
    it.max_level = 0;
    it.ocr_pages = 0;
    it.toc_pages = None;
    it.offset = None;
}

fn ui_state_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".pdftools-cli-ui.json"))
}

#[cfg(target_os = "windows")]
fn local_ymd_hm() -> (u16, u16, u16, u16, u16) {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millis: u16,
    }
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin {
        year: 2026,
        month: 1,
        day_of_week: 0,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
        millis: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    (st.year, st.month, st.day, st.hour, st.minute)
}

#[cfg(not(target_os = "windows"))]
fn local_ymd_hm() -> (u16, u16, u16, u16, u16) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = (rem / 3600) as u16;
    let minute = ((rem % 3600) / 60) as u16;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as u16;
    (year, m as u16, d as u16, hour, minute)
}

fn current_batch_id() -> String {
    let (y, m, d, hh, mm) = local_ymd_hm();
    format!("#{y:04}{m:02}{d:02}-{hh:02}{mm:02}")
}

fn current_time_label() -> String {
    let (_, _, _, hh, mm) = local_ymd_hm();
    format!("今天 {hh:02}:{mm:02}")
}

fn parse_page_range(spec: &str) -> Result<(usize, usize), String> {
    let s = spec.trim();
    if let Some((a, b)) = s.split_once('-') {
        let start = a.trim().parse::<usize>().map_err(|_| format!("无效起始页: {s}"))?;
        let end = b.trim().parse::<usize>().map_err(|_| format!("无效结束页: {s}"))?;
        Ok((start, end))
    } else {
        let p = s.parse::<usize>().map_err(|_| format!("无效页码: {s}"))?;
        Ok((p, p))
    }
}

fn safe_stdout_line(s: &str) {
    use std::io::Write;
    if let Err(e) = writeln!(std::io::stdout(), "{s}") {
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            let _ = writeln!(std::io::stderr(), "stdout write error: {e}");
        }
    }
}

fn safe_stderr_line(s: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{s}");
}

macro_rules! cli_println {
    ($($arg:tt)*) => {
        safe_stdout_line(&format!($($arg)*))
    };
}

fn run_cli(args: &[String]) -> i32 {
    let as_json = args.iter().any(|a| a == "--json");
    let cmd = args[0].as_str();
    let emit_err = |msg: String| -> i32 {
        if as_json {
            cli_println!("{}", serde_json::json!({"error": "Error", "message": msg}));
        } else {
            safe_stderr_line(&format!("Error: {msg}"));
        }
        1
    };

    match cmd {
        "config" => match args.get(1).map(String::as_str) {
            Some("show") => {
                for arg in args.iter().skip(2) {
                    if arg == "--json" {
                        continue;
                    }
                    if arg.starts_with('-') {
                        return emit_err(format!("Unknown flag for 'config show': {arg}"));
                    }
                }
                let sum = PdfTocService::config_show();
                if as_json {
                    cli_println!("{}", serde_json::to_string(&sum).unwrap());
                } else {
                    cli_println!(
                        "Config ({}): mode={}, provider={} ({}), ocr={}",
                        sum.config_path,
                        sum.default_llm_mode,
                        sum.default_provider,
                        sum.default_model,
                        sum.ocr.active_backend.as_deref().unwrap_or("none")
                    );
                }
                0
            }
            Some("set") => {
                let mut provider: Option<String> = None;
                let mut api_key: Option<String> = None;
                let mut model: Option<String> = None;
                let mut base_url: Option<String> = None;
                let mut default_llm: Option<String> = None;
                let mut i = 2;
                while i < args.len() {
                    match args[i].as_str() {
                        "--provider" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --provider".to_owned());
                            };
                            provider = Some(v.clone());
                            i += 1;
                        }
                        "--api-key" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --api-key".to_owned());
                            };
                            api_key = Some(v.clone());
                            i += 1;
                        }
                        "--model" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --model".to_owned());
                            };
                            model = Some(v.clone());
                            i += 1;
                        }
                        "--base-url" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --base-url".to_owned());
                            };
                            base_url = Some(v.clone());
                            i += 1;
                        }
                        "--default-llm" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --default-llm".to_owned());
                            };
                            default_llm = Some(v.clone());
                            i += 1;
                        }
                        "--json" => {}
                        other if other.starts_with('-') => {
                            return emit_err(format!("Unknown flag for 'config set': {other}"));
                        }
                        _ => {}
                    }
                    i += 1;
                }
                let cur = PdfTocService::config_show();
                let prov = provider.unwrap_or(cur.default_provider);
                match PdfTocService::save_full_llm_settings(
                    &prov,
                    api_key.as_deref(),
                    model.as_deref(),
                    base_url.as_deref(),
                    default_llm.as_deref(),
                ) {
                    Ok(_) => {
                        let sum = PdfTocService::config_show();
                        if as_json {
                            cli_println!("{}", serde_json::to_string(&sum).unwrap());
                        } else {
                            cli_println!(
                                "Saved config ({}): mode={}, provider={} ({})",
                                sum.config_path,
                                sum.default_llm_mode,
                                sum.default_provider,
                                sum.default_model
                            );
                        }
                        0
                    }
                    Err(e) => emit_err(e),
                }
            }
            Some("test") => {
                let mut provider: Option<String> = None;
                let mut model: Option<String> = None;
                let mut base_url: Option<String> = None;
                let mut i = 2;
                while i < args.len() {
                    match args[i].as_str() {
                        "--provider" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --provider".to_owned());
                            };
                            provider = Some(v.clone());
                            i += 1;
                        }
                        "--model" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --model".to_owned());
                            };
                            model = Some(v.clone());
                            i += 1;
                        }
                        "--base-url" => {
                            let Some(v) = args.get(i + 1) else {
                                return emit_err("Missing value for --base-url".to_owned());
                            };
                            base_url = Some(v.clone());
                            i += 1;
                        }
                        "--json" => {}
                        other if other.starts_with('-') => {
                            return emit_err(format!("Unknown flag for 'config test': {other}"));
                        }
                        _ => {}
                    }
                    i += 1;
                }
                let cur = PdfTocService::config_show();
                let prov = provider.unwrap_or(cur.default_provider);
                let url = base_url.unwrap_or_default();
                let mdl = model.unwrap_or_default();
                match PdfTocService::test_llm_connection(&prov, &url, &mdl, None) {
                    Ok(msg) => {
                        if as_json {
                            cli_println!("{}", serde_json::json!({ "ok": true, "message": msg }));
                        } else {
                            cli_println!("{msg}");
                        }
                        0
                    }
                    Err(e) => emit_err(e),
                }
            }
            _ => emit_err(
                "Usage: pdftools config <show|set|test> [--provider P] [--api-key K] [--model M] [--base-url U] [--default-llm MODE] [--json]"
                    .to_owned(),
            ),
        },
        "inspect" => {
            let Some(pdf_raw) = args.get(1) else {
                return emit_err("Usage: pdftools inspect <pdf> [--json]".to_owned());
            };
            if pdf_raw.starts_with('-') {
                return emit_err(format!("Unknown flag for 'inspect': {pdf_raw}"));
            }
            for arg in args.iter().skip(2) {
                if arg == "--json" {
                    continue;
                }
                if arg.starts_with('-') {
                    return emit_err(format!("Unknown flag for 'inspect': {arg}"));
                }
            }
            let pdf = match PdfTocService::resolve_pdf_input(pdf_raw) {
                Ok(p) => p,
                Err(e) => return emit_err(e),
            };
            match PdfTocService::inspect(&pdf) {
                Ok(info) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&info).unwrap());
                    } else {
                        cli_println!(
                            "{}: {}p, {:.1}MB, scanned={}, bookmarks={}, labels={}",
                            info.pdf_path,
                            info.total_pages,
                            info.file_size_bytes as f64 / (1024.0 * 1024.0),
                            info.is_scanned,
                            info.bookmark_count,
                            info.page_labels_count
                        );
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "outline" => {
            let Some(pdf_raw) = args.get(1) else {
                return emit_err("Usage: pdftools outline <pdf> [--max-level N] [--json]".to_owned());
            };
            if pdf_raw.starts_with('-') {
                return emit_err(format!("Unknown flag for 'outline': {pdf_raw}"));
            }
            let mut max_level = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--max-level" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --max-level".to_owned());
                        };
                        match raw.parse::<usize>() {
                            Ok(v) => max_level = Some(v),
                            Err(_) => {
                                return emit_err(format!("Invalid value for --max-level: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "--json" => {}
                    other if other.starts_with('-') => {
                        return emit_err(format!("Unknown flag for 'outline': {other}"));
                    }
                    _ => {}
                }
                i += 1;
            }
            let pdf = match PdfTocService::resolve_pdf_input(pdf_raw) {
                Ok(p) => p,
                Err(e) => return emit_err(e),
            };
            match PdfTocService::outline(&pdf, max_level) {
                Ok(out) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&out).unwrap());
                    } else {
                        cli_println!("Outline ({} entries, {} pages):", out.count, out.total_pages);
                        for e in &out.entries {
                            cli_println!(
                                "{}{} [p.{}-{}]",
                                "  ".repeat(e.level.saturating_sub(1)),
                                e.title,
                                e.pdf_page,
                                e.pdf_end
                            );
                        }
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "read" => {
            let Some(pdf_raw) = args.get(1) else {
                return emit_err(
                    "Usage: pdftools read <pdf> --section <QUERY> [--max-pages N] [--json]"
                        .to_owned(),
                );
            };
            if pdf_raw.starts_with('-') {
                return emit_err(format!("Unknown flag for 'read': {pdf_raw}"));
            }
            let mut section: Option<String> = None;
            let mut max_pages: usize = 10;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--section" | "-s" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --section".to_owned());
                        };
                        section = Some(v.clone());
                        i += 1;
                    }
                    "--max-pages" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --max-pages".to_owned());
                        };
                        match raw.parse::<usize>() {
                            Ok(v) => max_pages = v,
                            Err(_) => {
                                return emit_err(format!("Invalid value for --max-pages: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "--json" => {}
                    other if other.starts_with('-') => {
                        return emit_err(format!("Unknown flag for 'read': {other}"));
                    }
                    _ => {}
                }
                i += 1;
            }
            let Some(query) = section else {
                return emit_err("Missing required --section <QUERY>".to_owned());
            };
            let pdf = match PdfTocService::resolve_pdf_input(pdf_raw) {
                Ok(p) => p,
                Err(e) => return emit_err(e),
            };
            match PdfTocService::read_section(&pdf, &query, max_pages) {
                Ok(rep) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&rep).unwrap());
                    } else {
                        cli_println!(
                            "Section: {} (p.{}-{}, read={}/{}, source={})",
                            rep.section.title,
                            rep.section.pdf_page,
                            rep.section.pdf_end,
                            rep.pages_read.len(),
                            rep.total_section_pages,
                            rep.source
                        );
                        for pg in &rep.pages {
                            cli_println!("\n--- Page {} ---\n{}", pg.pdf_page, pg.text);
                        }
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "split" => {
            let Some(pdf_raw) = args.get(1) else {
                return emit_err(
                    "Usage: pdftools split <pdf> [-L|--level N] [-d|--dir|-o|--output|--out DIR] [--json]"
                        .to_owned(),
                );
            };
            if pdf_raw.starts_with('-') {
                return emit_err(format!("Unknown flag for 'split': {pdf_raw}"));
            }
            let mut level: usize = 1;
            let mut out_dir: Option<PathBuf> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "-L" | "--level" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --level".to_owned());
                        };
                        match raw.parse::<usize>() {
                            Ok(v) => level = v,
                            Err(_) => {
                                return emit_err(format!("Invalid value for --level: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "-d" | "--dir" | "-o" | "--output" | "--out" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err(format!("Missing value for {}", args[i]));
                        };
                        out_dir = Some(PathBuf::from(v));
                        i += 1;
                    }
                    "--json" => {}
                    other if other.starts_with('-') => {
                        return emit_err(format!("Unknown flag for 'split': {other}"));
                    }
                    _ => {}
                }
                i += 1;
            }
            let pdf = match PdfTocService::resolve_pdf_input(pdf_raw) {
                Ok(p) => p,
                Err(e) => return emit_err(e),
            };
            match PdfTocService::split(&pdf, level, out_dir.as_deref()) {
                Ok(rep) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&rep).unwrap());
                    } else {
                        cli_println!(
                            "Split {} at L{} -> {} files in {}",
                            rep.source_pdf, rep.level, rep.chapters_created, rep.output_dir
                        );
                        for f in &rep.files {
                            cli_println!(
                                "  {:02}. {} (p.{}-{}, {}p, {} bookmarks)",
                                f.index,
                                f.title,
                                f.source_pages[0],
                                f.source_pages[1],
                                f.page_count,
                                f.sub_bookmarks
                            );
                        }
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "apply" => {
            let Some(pdf_raw) = args.get(1) else {
                return emit_err(
                    "Usage: pdftools apply <pdf> (--toc-file FILE | --stdin) [--offset N] [-o|--output|--out OUT] [--no-page-labels] [--json]"
                        .to_owned(),
                );
            };
            if pdf_raw.starts_with('-') {
                return emit_err(format!("Unknown flag for 'apply': {pdf_raw}"));
            }
            let mut toc_file: Option<PathBuf> = None;
            let mut use_stdin = false;
            let mut offset: i32 = 0;
            let mut output: Option<PathBuf> = None;
            let mut write_labels = true;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--toc-file" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --toc-file".to_owned());
                        };
                        toc_file = Some(PathBuf::from(v));
                        i += 1;
                    }
                    "--stdin" => use_stdin = true,
                    "--offset" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --offset".to_owned());
                        };
                        match raw.parse::<i32>() {
                            Ok(v) => offset = v,
                            Err(_) => {
                                return emit_err(format!("Invalid value for --offset: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "-o" | "--output" | "--out" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err(format!("Missing value for {}", args[i]));
                        };
                        output = Some(PathBuf::from(v));
                        i += 1;
                    }
                    "--no-page-labels" => write_labels = false,
                    "--json" => {}
                    other if other.starts_with('-') => {
                        return emit_err(format!("Unknown flag for 'apply': {other}"));
                    }
                    extra => {
                        return emit_err(format!(
                            "Unexpected positional argument for 'apply': '{extra}'. To save to a separate file without overwriting the input PDF, pass -o <OUTPUT>."
                        ));
                    }
                }
                i += 1;
            }
            let pdf = match PdfTocService::resolve_pdf_input(pdf_raw) {
                Ok(p) => p,
                Err(e) => return emit_err(e),
            };
            let toc_text = if use_stdin {
                let mut buf = String::new();
                if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
                    return emit_err(format!("读取 stdin 失败: {e}"));
                }
                buf
            } else if let Some(tf) = toc_file {
                match std::fs::read_to_string(&tf) {
                    Ok(s) => s,
                    Err(e) => return emit_err(format!("读取目录文件失败 ({}): {e}", tf.display())),
                }
            } else {
                return emit_err("必须指定 --toc-file FILE 或 --stdin".to_owned());
            };
            match PdfTocService::apply(&pdf, &toc_text, offset, output.as_deref(), write_labels) {
                Ok(rep) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&rep).unwrap());
                    } else {
                        cli_println!(
                            "[written] {} ({} bookmarks, offset={}, {}, {:.0} ms)",
                            rep.write.output_path,
                            rep.write.bookmark_count,
                            rep.offset,
                            rep.write.save_mode,
                            rep.write.elapsed_ms
                        );
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "audit" => {
            let Some(target) = args.get(1) else {
                return emit_err("Usage: pdftools audit <path|zotero:key> [--json]".to_owned());
            };
            if target.starts_with('-') {
                return emit_err(format!("Unknown flag for 'audit': {target}"));
            }
            for arg in args.iter().skip(2) {
                if arg == "--json" {
                    continue;
                }
                if arg.starts_with('-') {
                    return emit_err(format!("Unknown flag for 'audit': {arg}"));
                }
            }
            match PdfTocService::audit_path(target) {
                Ok(rep) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&rep).unwrap());
                    } else {
                        match &rep {
                            AuditReport::Single(r) => {
                                let flag = if r.healthy { "OK" } else { "ISSUES" };
                                cli_println!(
                                    "[{flag}] {}: {}p, scanned={}, bookmarks={}, levels={:?}, labels={}, issues={:?}",
                                    r.pdf_path,
                                    r.total_pages,
                                    r.is_scanned,
                                    r.bookmark_count,
                                    r.levels,
                                    r.page_label_count,
                                    r.issues
                                );
                            }
                            AuditReport::Dir(d) => {
                                cli_println!(
                                    "Audit {}: {}/{} healthy ({} need attention)",
                                    d.directory, d.healthy_pdfs, d.total_pdfs, d.unhealthy_pdfs
                                );
                                for r in &d.results {
                                    let flag = if r.healthy { "OK" } else { "ISSUES" };
                                    cli_println!(
                                        "  [{flag}] {}: {}p, bookmarks={}, issues={:?}",
                                        r.pdf_path, r.total_pages, r.bookmark_count, r.issues
                                    );
                                }
                            }
                        }
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "zotero" => {
            let mut query: Option<String> = None;
            let mut zotero_dir: Option<PathBuf> = None;
            let mut min_pages: Option<usize> = None;
            let mut missing_toc = false;
            let mut inspect_pdfs = false;
            let mut limit: usize = 50;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--query" | "-q" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --query".to_owned());
                        };
                        query = Some(v.clone());
                        i += 1;
                    }
                    "--zotero-dir" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --zotero-dir".to_owned());
                        };
                        zotero_dir = Some(PathBuf::from(v));
                        i += 1;
                    }
                    "--min-pages" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --min-pages".to_owned());
                        };
                        match raw.parse::<usize>() {
                            Ok(v) => min_pages = Some(v),
                            Err(_) => {
                                return emit_err(format!("Invalid value for --min-pages: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "--missing-toc" => missing_toc = true,
                    "--inspect" => inspect_pdfs = true,
                    "--limit" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --limit".to_owned());
                        };
                        match raw.parse::<usize>() {
                            Ok(v) => limit = v,
                            Err(_) => {
                                return emit_err(format!("Invalid value for --limit: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "--json" => {}
                    other if other.starts_with('-') => {
                        return emit_err(format!("Unknown flag for 'zotero': {other}"));
                    }
                    other if query.is_none() => {
                        query = Some(other.to_owned());
                    }
                    _ => {}
                }
                i += 1;
            }
            match PdfTocService::zotero_list(
                query.as_deref(),
                zotero_dir.as_deref(),
                min_pages,
                missing_toc,
                inspect_pdfs,
                limit,
            ) {
                Ok(rep) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&rep).unwrap());
                    } else {
                        cli_println!("Zotero ({}): {} matched PDF(s)", rep.zotero_dir, rep.count);
                        for it in &rep.items {
                            if let (Some(tp), Some(bm)) = (it.total_pages, it.bookmark_count) {
                                let tag = if it.needs_toc == Some(true) {
                                    "NEEDS_TOC"
                                } else {
                                    "OK"
                                };
                                cli_println!(
                                    "  zotero:{}  {} [{tag}, {}p, bookmarks={bm}]",
                                    it.key, it.title, tp
                                );
                            } else {
                                cli_println!("  zotero:{}  {}", it.key, it.title);
                            }
                        }
                    }
                    0
                }
                Err(e) => emit_err(e),
            }
        }
        "auto" => {
            let Some(pdf_raw) = args.get(1) else {
                return emit_err("Usage: pdftools auto <pdf> [--dry-run] [--force] [--offset N] [--toc-pages A-B] [--llm MODE] [--json]".to_owned());
            };
            if pdf_raw.starts_with('-') {
                return emit_err(format!("Unknown flag for 'auto': {pdf_raw}"));
            }
            let mut opts = AutoOptions {
                write_page_labels: true,
                ..Default::default()
            };
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--dry-run" => opts.dry_run = true,
                    "--force" => opts.force = true,
                    "--no-page-labels" => opts.write_page_labels = false,
                    "--json" | "-y" | "--yes" => {}
                    "-o" | "--output" | "--out" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err(format!("Missing value for {}", args[i]));
                        };
                        opts.output_path = Some(v.clone());
                        i += 1;
                    }
                    "--offset" => {
                        let Some(raw) = args.get(i + 1) else {
                            return emit_err("Missing value for --offset".to_owned());
                        };
                        match raw.parse::<i32>() {
                            Ok(v) => opts.offset = Some(v),
                            Err(_) => {
                                return emit_err(format!("Invalid value for --offset: {raw}"));
                            }
                        }
                        i += 1;
                    }
                    "--toc-pages" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --toc-pages".to_owned());
                        };
                        match parse_page_range(v) {
                            Ok(r) => opts.toc_pages = Some(r),
                            Err(e) => return emit_err(e),
                        }
                        i += 1;
                    }
                    "--llm" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --llm".to_owned());
                        };
                        opts.llm_mode = Some(v.clone());
                        i += 1;
                    }
                    "--llm-provider" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --llm-provider".to_owned());
                        };
                        opts.llm_provider = Some(v.clone());
                        i += 1;
                    }
                    "--llm-model" => {
                        let Some(v) = args.get(i + 1) else {
                            return emit_err("Missing value for --llm-model".to_owned());
                        };
                        opts.llm_model = Some(v.clone());
                        i += 1;
                    }
                    other if other.starts_with('-') => {
                        return emit_err(format!("Unknown flag for 'auto': {other}"));
                    }
                    extra => {
                        return emit_err(format!(
                            "Unexpected positional argument for 'auto': '{extra}'. To save to a separate file without overwriting the input PDF, pass -o <OUTPUT>."
                        ));
                    }
                }
                i += 1;
            }
            let pdf = match PdfTocService::resolve_pdf_input(pdf_raw) {
                Ok(p) => p,
                Err(e) => return emit_err(e),
            };
            match PdfTocService::auto(&pdf, &opts) {
                Ok(rep) => {
                    if as_json {
                        cli_println!("{}", serde_json::to_string(&rep).unwrap());
                    } else {
                        cli_println!(
                            "[{}] {} ({}p, scanned={}, toc={}-{}, entries={}, offset={} [{}], {:.0}ms)",
                            rep.status,
                            rep.pdf_path,
                            rep.total_pages,
                            rep.is_scanned,
                            rep.toc_pages[0],
                            rep.toc_pages[1],
                            rep.entry_count,
                            rep.offset.offset,
                            rep.verification.confidence,
                            rep.elapsed_ms
                        );
                    }
                    if rep.status == "written" || rep.status == "dry_run" {
                        0
                    } else {
                        2
                    }
                }
                Err(e) => emit_err(e),
            }
        }
        other => emit_err(format!("Unknown command: {other}")),
    }
}

/// Procedurally rasterize a crisp 32x32 RGBA window icon matching the InkMark PDF
/// blue rounded-square open-book brand mark (zero extra crates).
fn build_app_icon() -> egui::IconData {
    const W: usize = 32;
    const H: usize = 32;
    let mut rgba = vec![0u8; W * H * 4];

    fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
        let vx = bx - ax;
        let vy = by - ay;
        let wx = px - ax;
        let wy = py - ay;
        let len2 = vx * vx + vy * vy;
        let t = if len2 > 1e-6 {
            ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = ax + t * vx;
        let cy = ay + t * vy;
        ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
    }

    fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
        let qx = (px - cx).abs() - (hx - r);
        let qy = (py - cy).abs() - (hy - r);
        let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        out + inside - r
    }

    // Open-book stroke segments in 32x32 pixel coordinates
    const BOOK_SEGS: &[(f32, f32, f32, f32)] = &[
        // Center spine
        (16.0, 10.6, 16.0, 22.8),
        // Left page outline
        (16.0, 11.0, 12.6, 9.6),
        (12.6, 9.6, 7.8, 10.6),
        (7.8, 10.6, 7.8, 21.4),
        (7.8, 21.4, 12.6, 20.8),
        (12.6, 20.8, 16.0, 22.8),
        // Right page outline
        (16.0, 11.0, 19.4, 9.6),
        (19.4, 9.6, 24.2, 10.6),
        (24.2, 10.6, 24.2, 21.4),
        (24.2, 21.4, 19.4, 20.8),
        (19.4, 20.8, 16.0, 22.8),
    ];

    const PAGE_LINES: &[(f32, f32, f32, f32)] = &[
        (10.0, 13.8, 13.8, 13.8),
        (10.0, 16.6, 13.8, 16.6),
        (18.2, 13.8, 22.0, 13.8),
        (18.2, 16.6, 22.0, 16.6),
    ];

    let bg_fill = [165.0_f32, 209.0_f32, 255.0_f32]; // #A5D1FF InkMark primary light blue
    let bg_border = [45.0_f32, 91.0_f32, 143.0_f32]; // #2D5B8F InkMark secondary deep blue
    let book_ink = [11.0_f32, 37.0_f32, 69.0_f32]; // #0B2545 InkMark on_primary navy

    const SS: usize = 4; // 4x4 supersampling
    let inv_ss = 1.0 / (SS as f32);
    let total_samples = (SS * SS) as f32;

    for y in 0..H {
        for x in 0..W {
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            for sy in 0..SS {
                for sx in 0..SS {
                    let px = x as f32 + (sx as f32 + 0.5) * inv_ss;
                    let py = y as f32 + (sy as f32 + 0.5) * inv_ss;

                    let sd = sd_rounded_box(px, py, 16.0, 16.0, 14.5, 14.5, 7.2);
                    if sd > 0.0 {
                        continue;
                    }

                    let mut col = if sd > -1.25 { bg_border } else { bg_fill };

                    // Subtle white-tinted open book page interiors
                    let in_book_x = (8.3..=23.7).contains(&px);
                    let in_book_y = (10.5..=21.2).contains(&py);
                    if in_book_x && in_book_y {
                        col = [236.0_f32, 245.0_f32, 255.0_f32];
                    }

                    // Draw open book outline + spine
                    let mut min_d = f32::MAX;
                    for &(ax, ay, bx, by) in BOOK_SEGS {
                        min_d = min_d.min(dist_to_segment(px, py, ax, ay, bx, by));
                    }
                    if min_d <= 1.05 {
                        col = book_ink;
                    } else {
                        let mut line_d = f32::MAX;
                        for &(ax, ay, bx, by) in PAGE_LINES {
                            line_d = line_d.min(dist_to_segment(px, py, ax, ay, bx, by));
                        }
                        if line_d <= 0.65 {
                            col = bg_border;
                        }
                    }

                    acc_r += col[0];
                    acc_g += col[1];
                    acc_b += col[2];
                    acc_a += 1.0;
                }
            }

            let idx = (y * W + x) * 4;
            if acc_a > 0.0 {
                rgba[idx] = (acc_r / acc_a).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (acc_g / acc_a).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (acc_b / acc_a).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = ((acc_a / total_samples) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    egui::IconData {
        rgba,
        width: W as u32,
        height: H as u32,
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first() {
        if matches!(
            first.as_str(),
            "inspect" | "outline" | "auto" | "read" | "split" | "apply" | "audit" | "zotero" | "config"
        ) {
            std::process::exit(run_cli(&args));
        }
    }

    let mut dump_dir: Option<PathBuf> = None;
    let mut force_dark = false;
    let mut initial_open_paths: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--dump-screens" {
            if let Some(dir) = args.get(i + 1) {
                dump_dir = Some(PathBuf::from(dir));
                i += 1;
            }
        } else if args[i] == "--dark" {
            force_dark = true;
        } else if !args[i].starts_with('-') {
            let p = PathBuf::from(&args[i]);
            if p.exists() {
                initial_open_paths.push(p);
            }
        }
        i += 1;
    }

    macos_open_events::install_open_handler();
    macos_open_events::push_initial_paths(initial_open_paths);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("InkMark PDF")
            .with_icon(Arc::new(build_app_icon()))
            .with_inner_size([1080.0, 760.0])
            .with_min_inner_size([860.0, 620.0]),
        ..Default::default()
    };

    eframe::run_native(
        "InkMark PDF",
        options,
        Box::new(move |cc| Ok(Box::new(InkMarkApp::new(cc, dump_dir, force_dark)))),
    )
}
