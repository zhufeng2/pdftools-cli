use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Roi = (f32, f32, f32, f32);
pub const FULL_PAGE_ROI: Roi = (0.0, 0.0, 1.0, 1.0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LineBox {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub page: usize,
    pub confidence: f32,
}

impl LineBox {
    #[inline]
    pub fn x_right(&self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub fn y_bottom(&self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub fn y_center(&self) -> f32 {
        self.y + self.h * 0.5
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct TocNode {
    pub level: usize,
    pub title: String,
    pub book_page: Option<i32>,
    pub pdf_page: i32,
    pub pdf_end: i32,
    pub is_absolute: bool,
    pub is_roman: bool,
    pub roman_label: String,
    #[serde(skip_serializing)]
    pub source_page: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OffsetResult {
    pub offset: i32,
    pub votes: HashMap<String, usize>,
    pub matched_anchors: Vec<serde_json::Value>,
    pub total_anchors: usize,
    pub confidence: String,
    pub method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct VerifyReport {
    pub confidence: String,
    pub total_nodes: usize,
    pub monotonicity_issues: Vec<serde_json::Value>,
    pub out_of_range_issues: Vec<serde_json::Value>,
    pub level_jumps_fixed: usize,
    pub sampled_anchors: usize,
    pub matched_anchors: usize,
    pub hit_rate: f64,
    pub warnings: Vec<String>,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WriteInfo {
    pub output_path: String,
    pub save_mode: String,
    pub elapsed_ms: f64,
    pub bookmark_count: usize,
    pub page_labels_written: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct InspectInfo {
    pub pdf_path: String,
    pub file_size_bytes: u64,
    pub total_pages: usize,
    pub is_scanned: bool,
    pub can_save_incrementally: bool,
    pub bookmark_count: usize,
    pub page_labels_count: usize,
    pub title: String,
    pub author: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OutlineInfo {
    pub pdf_path: String,
    pub total_pages: usize,
    pub max_level: Option<usize>,
    pub count: usize,
    pub entries: Vec<TocNode>,
}

#[derive(Debug, Clone, Default)]
pub struct AutoOptions {
    pub output_path: Option<String>,
    pub offset: Option<i32>,
    pub toc_pages: Option<(usize, usize)>,
    pub llm_mode: Option<String>,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub max_llm_tokens: Option<usize>,
    pub dry_run: bool,
    pub force: bool,
    pub write_page_labels: bool,
    pub config_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutoReport {
    pub status: String,
    pub pdf_path: String,
    pub total_pages: usize,
    pub is_scanned: bool,
    pub extraction_source: String,
    pub llm_used: bool,
    pub llm_model: Option<String>,
    pub llm_usage: HashMap<String, u64>,
    pub toc_pages: [usize; 2],
    pub entry_count: usize,
    pub offset: OffsetResult,
    pub verification: VerifyReport,
    pub write: Option<WriteInfo>,
    pub elapsed_ms: f64,
    pub ocr_pages_count: usize,
    pub sample_entries: Vec<TocNode>,
    pub entries: Vec<TocNode>,
    pub roman_start_page: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoStage {
    DetectingToc,
    ExtractingToc { start: usize, end: usize },
    RunningLlm,
    VerifyingOffset,
    Done,
}

#[derive(Debug, Clone)]
pub struct AutoProgress {
    pub percent: f32,
    pub stage: AutoStage,
    pub detail: String,
    pub preview_entries: Vec<TocNode>,
    pub detected_toc_pages: Option<(usize, usize)>,
    pub detected_offset: Option<i32>,
}

#[derive(Debug, Clone)]
pub enum PagePreview {
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    TextLines(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OcrStatus {
    pub available: bool,
    pub active_backend: Option<String>,
    pub active_mode: Option<String>,
    pub exe_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConfigSummary {
    pub config_path: String,
    pub default_llm_mode: String,
    pub default_provider: String,
    pub default_model: String,
    pub default_base_url: String,
    pub max_llm_tokens: usize,
    pub configured: HashMap<String, bool>,
    pub ocr: OcrStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ApplyReport {
    pub status: String,
    pub pdf_path: String,
    pub offset: i32,
    pub entry_count: usize,
    pub verification: VerifyReport,
    pub write: WriteInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AuditPdfReport {
    pub pdf_path: String,
    pub total_pages: usize,
    pub is_scanned: bool,
    pub bookmark_count: usize,
    pub levels: Vec<usize>,
    pub page_label_count: usize,
    pub invalid_page_targets: usize,
    pub non_monotonic_entries: usize,
    pub healthy: bool,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AuditDirReport {
    pub directory: String,
    pub total_pdfs: usize,
    pub healthy_pdfs: usize,
    pub unhealthy_pdfs: usize,
    pub results: Vec<AuditPdfReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AuditReport {
    Single(AuditPdfReport),
    Dir(AuditDirReport),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SectionPageText {
    pub pdf_page: usize,
    pub char_count: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SectionReadReport {
    pub section: TocNode,
    pub pages_read: Vec<usize>,
    pub total_section_pages: usize,
    pub truncated: bool,
    pub source: String,
    pub pages: Vec<SectionPageText>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SplitChapterFile {
    pub index: usize,
    pub title: String,
    pub path: String,
    pub source_pages: [usize; 2],
    pub page_count: usize,
    pub sub_bookmarks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SplitReport {
    pub source_pdf: String,
    pub output_dir: String,
    pub level: usize,
    pub chapters_created: usize,
    pub files: Vec<SplitChapterFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ZoteroPdfItem {
    pub key: String,
    pub title: String,
    pub pdf_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_pages: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bookmark_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_toc: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ZoteroListReport {
    pub zotero_dir: String,
    pub query: Option<String>,
    pub count: usize,
    pub items: Vec<ZoteroPdfItem>,
}
