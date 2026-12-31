use crate::config::{
    get_default_llm_mode_from, load_config, load_config_from, save_full_settings, summarize_config,
};
use crate::llm::LlmClient;
use crate::models::{
    ApplyReport, AuditDirReport, AuditPdfReport, AuditReport, AutoOptions, AutoProgress,
    AutoReport, AutoStage, ConfigSummary, InspectInfo, OffsetResult, OutlineInfo, PagePreview,
    SectionPageText, SectionReadReport, SplitReport, TocNode, WriteInfo, ZoteroListReport,
    FULL_PAGE_ROI,
};
use crate::ocr::{default_ocr_backend, OcrBackend};
use crate::offset_verifier::{
    apply_offset_to_nodes, auto_detect_offset, detect_toc_pages, extract_roman_anchors,
    get_pages_lines, resolve_roman_pages, verify_toc, PageCache,
};
use crate::pdf_io::{
    audit_pdf, extract_native_page_lines_pdfdoc, get_outline, has_native_text_layer_pdfdoc,
    inspect_pdf, split_pdf_by_level, write_bookmarks_and_labels, PdfDoc,
};
use crate::toc_parser::{
    assemble_visual_lines, build_compact_toc_lines, compute_page_spans, normalize_toc_levels,
    parse_toc_boxes, parse_toc_text,
};
use crate::zotero::{list_zotero_pdfs, resolve_pdf_input as zotero_resolve_pdf_input};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

pub struct PdfTocService;

impl PdfTocService {
    pub fn config_show() -> ConfigSummary {
        summarize_config()
    }

    pub fn save_llm_settings(
        provider: &str,
        api_key: Option<&str>,
        model: Option<&str>,
        default_llm_mode: Option<&str>,
    ) -> Result<PathBuf, String> {
        save_full_settings(provider, api_key, model, None, default_llm_mode)
    }

    pub fn save_full_llm_settings(
        provider: &str,
        api_key: Option<&str>,
        model: Option<&str>,
        base_url: Option<&str>,
        default_llm_mode: Option<&str>,
    ) -> Result<PathBuf, String> {
        save_full_settings(provider, api_key, model, base_url, default_llm_mode)
    }

    pub fn test_llm_connection(
        provider: &str,
        base_url: &str,
        model: &str,
        api_key: Option<String>,
    ) -> Result<String, String> {
        let client = LlmClient::with_override(provider, base_url, model, api_key);
        client.test_connection()
    }

    pub fn inspect(pdf_path: &Path) -> Result<InspectInfo, String> {
        inspect_pdf(pdf_path)
    }

    pub fn outline(pdf_path: &Path, max_level: Option<usize>) -> Result<OutlineInfo, String> {
        let (entries, total_pages) = get_outline(pdf_path, max_level)?;
        let count = entries.len();
        Ok(OutlineInfo {
            pdf_path: pdf_path.display().to_string(),
            total_pages,
            max_level,
            count,
            entries,
        })
    }

    pub fn resolve_pdf_input(raw: &str) -> Result<PathBuf, String> {
        zotero_resolve_pdf_input(raw)
    }

    pub fn write_nodes(
        pdf_path: &Path,
        nodes: &mut [TocNode],
        offset: i32,
        write_page_labels: bool,
        roman_start_page: Option<i32>,
    ) -> Result<WriteInfo, String> {
        Self::write_nodes_to(
            pdf_path,
            None,
            nodes,
            offset,
            write_page_labels,
            roman_start_page,
        )
    }

    pub fn write_nodes_to(
        pdf_path: &Path,
        output_path: Option<&Path>,
        nodes: &mut [TocNode],
        offset: i32,
        write_page_labels: bool,
        roman_start_page: Option<i32>,
    ) -> Result<WriteInfo, String> {
        write_bookmarks_and_labels(
            pdf_path,
            nodes,
            offset,
            output_path,
            write_page_labels,
            roman_start_page,
        )
    }

    pub fn apply(
        pdf_path: &Path,
        toc_text: &str,
        offset: i32,
        output_path: Option<&Path>,
        write_page_labels: bool,
    ) -> Result<ApplyReport, String> {
        let total_pages = PdfDoc::open(pdf_path)?.total_pages();
        if total_pages == 0 {
            return Err("PDF 共 0 页".to_owned());
        }
        let mut nodes = parse_toc_text(toc_text)?;
        if nodes.is_empty() {
            return Err("目录文本中未解析到任何有效条目".to_owned());
        }
        let has_roman = nodes.iter().any(|n| n.is_roman);
        let mut roman_start_page = None;
        if has_roman {
            if offset <= 0 {
                return Err(
                    "手动目录包含罗马页码，但当前偏移量 <= 0，无法确定罗马前言起始页；请指定正偏移量 (--offset) 或改用 @绝对页码。"
                        .to_owned(),
                );
            }
            for n in &mut nodes {
                if n.is_roman {
                    let rv = n.book_page.unwrap_or(0);
                    if rv < 1 || rv > offset {
                        return Err(format!(
                            "罗马页码条目 '{}' ({}) 超出前言范围 1..{}，请核对偏移量或改用 @绝对页码。",
                            n.title, n.roman_label, offset
                        ));
                    }
                    n.pdf_page = rv;
                }
            }
            roman_start_page = Some(1);
        }
        apply_offset_to_nodes(&mut nodes, offset, total_pages);
        let offset_res = OffsetResult {
            offset,
            confidence: "high".to_owned(),
            method: "manual".to_owned(),
            ..Default::default()
        };
        let report = verify_toc(&mut nodes, &offset_res, total_pages);
        if let Some(first) = report.out_of_range_issues.first() {
            let title = first
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            let pg = first.get("pdf_page").and_then(|v| v.as_i64()).unwrap_or(0);
            return Err(format!(
                "条目 '{title}' 页码越界: pdf_page={pg} (1..{total_pages})"
            ));
        }

        let write_info = write_bookmarks_and_labels(
            pdf_path,
            &mut nodes,
            offset,
            output_path,
            write_page_labels,
            roman_start_page,
        )?;
        Ok(ApplyReport {
            status: "written".to_owned(),
            pdf_path: pdf_path.display().to_string(),
            offset,
            entry_count: nodes.len(),
            verification: report,
            write: write_info,
        })
    }

    pub fn audit_file(pdf_path: &Path) -> Result<AuditPdfReport, String> {
        audit_pdf(pdf_path)
    }

    pub fn audit_path(raw: &str) -> Result<AuditReport, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("体检目标路径不能为空".to_owned());
        }
        if trimmed
            .as_bytes()
            .get(..7)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"zotero:"))
        {
            let p = zotero_resolve_pdf_input(trimmed)?;
            return Ok(AuditReport::Single(audit_pdf(&p)?));
        }
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Ok(AuditReport::Single(audit_pdf(&p)?));
        }
        if !p.is_dir() {
            return Err(format!("路径不存在: {}", p.display()));
        }

        let mut pdfs = Vec::new();
        let mut stack = vec![p.clone()];
        while let Some(cur) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&cur) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                {
                    pdfs.push(path);
                }
            }
        }
        pdfs.sort();

        // Parallel read-only audit with bounded std threads (no extra crate deps)
        let n_workers = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2)
            .min(pdfs.len().max(1));
        let mut results: Vec<AuditPdfReport> = if n_workers <= 1 || pdfs.len() <= 2 {
            pdfs.iter()
                .map(|pdf| audit_pdf(pdf).unwrap_or_else(|e| error_audit_report(pdf, e)))
                .collect()
        } else {
            let chunk_size = pdfs.len().div_ceil(n_workers);
            std::thread::scope(|s| {
                let handles: Vec<_> = pdfs
                    .chunks(chunk_size)
                    .map(|chunk| {
                        s.spawn(move || {
                            chunk
                                .iter()
                                .map(|pdf| {
                                    audit_pdf(pdf).unwrap_or_else(|e| error_audit_report(pdf, e))
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                let mut all = Vec::with_capacity(pdfs.len());
                for h in handles {
                    if let Ok(mut part) = h.join() {
                        all.append(&mut part);
                    }
                }
                all
            })
        };
        results.sort_by(|a, b| a.pdf_path.cmp(&b.pdf_path));

        let healthy_pdfs = results.iter().filter(|r| r.healthy).count();
        let total_pdfs = results.len();
        Ok(AuditReport::Dir(AuditDirReport {
            directory: p.display().to_string(),
            total_pdfs,
            healthy_pdfs,
            unhealthy_pdfs: total_pdfs - healthy_pdfs,
            results,
        }))
    }

    pub fn read_section(
        pdf_path: &Path,
        section_query: &str,
        max_pages: usize,
    ) -> Result<SectionReadReport, String> {
        let (nodes, total_pages) = get_outline(pdf_path, None)?;
        if nodes.is_empty() {
            return Err("PDF 没有书签目录，请先执行 'pdftools auto' 写入目录。".to_owned());
        }
        let target = match_section_node(&nodes, section_query)
            .ok_or_else(|| format!("未在 PDF 目录中找到匹配 '{section_query}' 的章节"))?
            .clone();
        if target.pdf_page < 1 || target.pdf_page as usize > total_pages {
            return Err(format!(
                "匹配到的章节 '{}' 页码无效: {} (1..{total_pages})",
                target.title, target.pdf_page
            ));
        }

        let start_p = target.pdf_page as usize;
        let end_p = (target.pdf_end.max(target.pdf_page) as usize).min(total_pages);
        let total_section_pages = end_p.saturating_sub(start_p) + 1;
        let capped_end = end_p.min(start_p + max_pages.max(1) - 1);
        let pages_to_read: Vec<usize> = (start_p..=capped_end).collect();

        let doc = PdfDoc::open(pdf_path)?;
        let sample: Vec<usize> = (1..=total_pages.min(15)).collect();
        let is_scanned = !has_native_text_layer_pdfdoc(&doc, &sample);
        let ocr_inst = default_ocr_backend(None);
        let ocr_ref: Option<&dyn OcrBackend> = ocr_inst.as_deref();
        let mut cache = PageCache::new();

        let (page_boxes, source) = get_pages_lines(
            &doc,
            &pages_to_read,
            ocr_ref,
            false,
            &[FULL_PAGE_ROI],
            is_scanned,
            &mut cache,
        )?;

        let mut pages = Vec::with_capacity(pages_to_read.len());
        for &p in &pages_to_read {
            let boxes = page_boxes.get(&p).cloned().unwrap_or_default();
            let vlines = assemble_visual_lines(&boxes, 0.0, 1.0, 0);
            let text = if !vlines.is_empty() {
                vlines
                    .into_iter()
                    .map(|v| v.text)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                boxes
                    .iter()
                    .map(|b| b.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let char_count = text.chars().count();
            pages.push(SectionPageText {
                pdf_page: p,
                char_count,
                text,
            });
        }

        Ok(SectionReadReport {
            section: target,
            pages_read: pages_to_read,
            total_section_pages,
            truncated: capped_end < end_p,
            source,
            pages,
        })
    }

    pub fn split(
        pdf_path: &Path,
        level: usize,
        output_dir: Option<&Path>,
    ) -> Result<SplitReport, String> {
        split_pdf_by_level(pdf_path, level, output_dir)
    }

    pub fn zotero_list(
        query: Option<&str>,
        zotero_dir: Option<&Path>,
        min_pages: Option<usize>,
        missing_toc_only: bool,
        inspect_pdfs: bool,
        limit: usize,
    ) -> Result<ZoteroListReport, String> {
        list_zotero_pdfs(
            query,
            zotero_dir,
            min_pages,
            missing_toc_only,
            inspect_pdfs,
            limit,
        )
    }

    pub fn preview_page(pdf_path: &Path, page_num: usize) -> Result<PagePreview, String> {
        let doc = PdfDoc::open(pdf_path)?;
        let total = doc.total_pages();
        if page_num < 1 || page_num > total {
            return Err(format!("页码越界: {page_num} (1..{total})"));
        }

        let to_preview_img = |img: &image::DynamicImage| -> PagePreview {
            let max_side = 960u32;
            let largest = img.width().max(img.height());
            let resized = if largest > max_side {
                let scale = max_side as f32 / largest as f32;
                let nw = (img.width() as f32 * scale).round().max(1.0) as u32;
                let nh = (img.height() as f32 * scale).round().max(1.0) as u32;
                img.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
            } else {
                img.clone()
            };
            let rgba = resized.to_rgba8();
            PagePreview::Image {
                width: rgba.width(),
                height: rgba.height(),
                rgba: rgba.into_raw(),
            }
        };

        // On Windows and macOS, prefer true PDF page image first (embedded XObject or OS-native
        // Windows.Data.Pdf / CoreGraphics rasterizer) so Chinese/math/custom-CMap PDFs always
        // render faithfully without mojibake.
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if let Ok(img) = doc.render_page_image_cached_sized(page_num, 1000) {
            return Ok(to_preview_img(&img));
        }

        // Fallback to native text extraction when image rasterization is unavailable
        let native = extract_native_page_lines_pdfdoc(&doc, &[page_num]);
        let boxes = native.get(&page_num).cloned().unwrap_or_default();
        let joined: String = boxes.iter().map(|b| b.text.as_str()).collect();
        if joined.chars().count() >= 15 && !crate::pdf_io::is_corrupted_text_layer(&joined) {
            let vlines = assemble_visual_lines(&boxes, 0.0, 1.0, 0);
            let lines: Vec<String> = vlines.into_iter().map(|v| v.text).collect();
            if !lines.is_empty() {
                return Ok(PagePreview::TextLines(lines));
            }
        }

        // Final fallback to image rendering (propagates error if both fail)
        let img = doc.render_page_image_cached_sized(page_num, 1000)?;
        Ok(to_preview_img(&img))
    }

    pub fn auto(pdf_path: &Path, opts: &AutoOptions) -> Result<AutoReport, String> {
        Self::auto_with_progress_cancellable(pdf_path, opts, None, |_| {})
    }

    pub fn auto_with_progress<F>(
        pdf_path: &Path,
        opts: &AutoOptions,
        cancel: Option<&AtomicBool>,
        on_progress: F,
    ) -> Result<AutoReport, String>
    where
        F: FnMut(AutoProgress),
    {
        let cancel_arc = cancel.map(|c| {
            std::sync::Arc::new(AtomicBool::new(c.load(Ordering::Relaxed)))
        });
        Self::auto_with_progress_inner(pdf_path, opts, cancel, cancel_arc, on_progress)
    }

    pub fn auto_with_progress_cancellable<F>(
        pdf_path: &Path,
        opts: &AutoOptions,
        cancel: Option<std::sync::Arc<AtomicBool>>,
        on_progress: F,
    ) -> Result<AutoReport, String>
    where
        F: FnMut(AutoProgress),
    {
        let cancel_ref = cancel.clone();
        Self::auto_with_progress_inner(pdf_path, opts, cancel_ref.as_deref(), cancel, on_progress)
    }

    fn auto_with_progress_inner<F>(
        pdf_path: &Path,
        opts: &AutoOptions,
        cancel: Option<&AtomicBool>,
        cancel_arc: Option<std::sync::Arc<AtomicBool>>,
        mut on_progress: F,
    ) -> Result<AutoReport, String>
    where
        F: FnMut(AutoProgress),
    {
        let check_cancel = |flag: Option<&AtomicBool>| -> Result<(), String> {
            if flag.is_some_and(|b| b.load(Ordering::Relaxed)) {
                Err("已取消识别".to_owned())
            } else {
                Ok(())
            }
        };

        let t0 = Instant::now();
        on_progress(AutoProgress {
            percent: 0.08,
            stage: AutoStage::DetectingToc,
            detail: "正在探测原书目录页...".to_owned(),
            preview_entries: Vec::new(),
            detected_toc_pages: None,
            detected_offset: None,
        });

        let doc = PdfDoc::open(pdf_path)?;
        let total_pages = doc.total_pages();
        if total_pages == 0 {
            return Err("PDF 共 0 页".to_owned());
        }
        check_cancel(cancel)?;

        let sample: Vec<usize> = (1..=total_pages.min(25)).collect();
        let is_scanned = !has_native_text_layer_pdfdoc(&doc, &sample);

        let cfg = match opts
            .config_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(dir) => {
                load_config_from(&Path::new(dir).join(".pdftools-cli.json")).unwrap_or_default()
            }
            None => load_config().unwrap_or_default(),
        };
        let llm_mode = opts
            .llm_mode
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| get_default_llm_mode_from(&cfg));
        let llm_enabled = llm_mode != "off" && llm_mode != "never";
        let want_polish = llm_mode == "polish" || (llm_mode == "polish-scanned" && is_scanned);

        // Always initialize platform OCR backend lazily (even on digital/hybrid PDFs) so
        // individual image-only TOC pages can fall back to OCR; prewarm eagerly only on scans.
        let ocr_inst = default_ocr_backend(cancel_arc);
        if is_scanned {
            if let Some(ref b) = ocr_inst {
                b.prewarm();
            }
        }
        let ocr_ref: Option<&dyn OcrBackend> = ocr_inst.as_deref();
        let mut cache = PageCache::new();

        // Step 1: Locate TOC pages
        let (toc_start, toc_end, mut roman_anchors) = if let Some((s, e)) = opts.toc_pages {
            if s < 1 || e < s || e > total_pages {
                return Err(format!("无效目录页范围 {s}-{e}（总页数 {total_pages}）"));
            }
            (s, e, std::collections::HashMap::new())
        } else {
            let det = detect_toc_pages(&doc, is_scanned, ocr_ref, 35, &mut cache)?;
            if !det.found {
                return Err(
                    "未能自动在前 35 页中定位目录页，请通过 --toc-pages START-END 手动指定。"
                        .to_owned(),
                );
            }
            (det.start_page, det.end_page, det.roman_anchors)
        };
        check_cancel(cancel)?;

        on_progress(AutoProgress {
            percent: 0.34,
            stage: AutoStage::ExtractingToc {
                start: toc_start,
                end: toc_end,
            },
            detail: format!("P.{toc_start} - P.{toc_end} 提取目录版面..."),
            preview_entries: Vec::new(),
            detected_toc_pages: Some((toc_start, toc_end)),
            detected_offset: None,
        });

        // Step 2: Extract full-page TOC boxes
        let toc_pages: Vec<usize> = (toc_start..=toc_end).collect();
        let (toc_boxes, extraction_source) = get_pages_lines(
            &doc,
            &toc_pages,
            ocr_ref,
            false,
            &[FULL_PAGE_ROI],
            is_scanned,
            &mut cache,
        )?;
        if roman_anchors.is_empty() {
            roman_anchors = extract_roman_anchors(&toc_boxes);
        }
        check_cancel(cancel)?;

        // Step 3: Parse TOC structure
        let mut nodes = parse_toc_boxes(&toc_boxes);
        let mut llm_used = false;
        let mut llm_model_used: Option<String> = None;
        let mut llm_usage = std::collections::HashMap::new();

        if (nodes.is_empty() && llm_enabled) || llm_mode == "always" {
            let mut llm = LlmClient::from_config_map(
                opts.llm_provider.as_deref(),
                opts.llm_model.as_deref(),
                &cfg,
            );
            if llm.is_available() {
                on_progress(AutoProgress {
                    percent: 0.56,
                    stage: AutoStage::RunningLlm,
                    detail: format!("使用 {} 整理目录层级...", llm.model),
                    preview_entries: Vec::new(),
                    detected_toc_pages: Some((toc_start, toc_end)),
                    detected_offset: None,
                });
                let compact = build_compact_toc_lines(&toc_boxes);
                if !compact.is_empty() {
                    if let Ok(refined) = llm.refine_compact_lines(&compact, total_pages, "") {
                        if !refined.is_empty() {
                            nodes = refined;
                            llm_used = true;
                            llm_model_used = Some(llm.model.clone());
                            llm_usage = llm.last_usage.clone();
                        }
                    }
                }
            }
        }

        if nodes.is_empty() {
            return Err(format!("未能在第 {toc_start}-{toc_end} 页解析出任何目录条目"));
        }
        check_cancel(cancel)?;

        on_progress(AutoProgress {
            percent: 0.72,
            stage: AutoStage::VerifyingOffset,
            detail: format!("已解析 {} 条，正在校准页码偏移...", nodes.len()),
            preview_entries: nodes.iter().take(6).cloned().collect(),
            detected_toc_pages: Some((toc_start, toc_end)),
            detected_offset: None,
        });

        // Step 4: Offset detection + verification
        let offset_res = if let Some(manual) = opts.offset {
            OffsetResult {
                offset: manual,
                confidence: "high".to_owned(),
                method: "manual".to_owned(),
                ..Default::default()
            }
        } else {
            auto_detect_offset(
                &doc,
                &nodes,
                toc_end,
                total_pages,
                is_scanned,
                ocr_ref,
                &mut cache,
            )?
        };
        check_cancel(cancel)?;

        let roman_start = resolve_roman_pages(&mut nodes, &roman_anchors, offset_res.offset);
        apply_offset_to_nodes(&mut nodes, offset_res.offset, total_pages);
        let mut report = verify_toc(&mut nodes, &offset_res, total_pages);

        // Optional sparse-diff LLM polish
        if want_polish && !llm_used {
            let mut llm = LlmClient::from_config_map(
                opts.llm_provider.as_deref(),
                opts.llm_model.as_deref(),
                &cfg,
            );
            if llm.is_available() {
                on_progress(AutoProgress {
                    percent: 0.86,
                    stage: AutoStage::RunningLlm,
                    detail: format!("使用 {} 润色目录错字...", llm.model),
                    preview_entries: nodes.iter().take(6).cloned().collect(),
                    detected_toc_pages: Some((toc_start, toc_end)),
                    detected_offset: Some(offset_res.offset),
                });
                if let Ok(mut polished) = llm.polish_toc_nodes(
                    &nodes,
                    total_pages,
                    &format!("offset={},scanned={is_scanned}", offset_res.offset),
                ) {
                    if polished.len() == nodes.len() {
                        resolve_roman_pages(&mut polished, &roman_anchors, offset_res.offset);
                        apply_offset_to_nodes(&mut polished, offset_res.offset, total_pages);
                        let pol_rep = verify_toc(&mut polished, &offset_res, total_pages);
                        if pol_rep.out_of_range_issues.is_empty() {
                            nodes = polished;
                            report = pol_rep;
                            llm_used = true;
                            llm_model_used = Some(llm.model.clone());
                            llm_usage = llm.last_usage.clone();
                        }
                    }
                }
            }
        }
        check_cancel(cancel)?;

        normalize_toc_levels(&mut nodes);
        drop(doc); // release file handle before atomic write

        let (status, write_info) = if opts.dry_run {
            ("dry_run".to_owned(), None)
        } else if !report.out_of_range_issues.is_empty() && !opts.force {
            ("aborted_out_of_range".to_owned(), None)
        } else if !report.ok && !opts.force {
            ("aborted_low_confidence".to_owned(), None)
        } else {
            if !report.out_of_range_issues.is_empty() && opts.force {
                let mut clamped = 0usize;
                for n in &mut nodes {
                    if n.pdf_page < 1 {
                        n.pdf_page = 1;
                        clamped += 1;
                    } else if n.pdf_page as usize > total_pages {
                        n.pdf_page = total_pages as i32;
                        clamped += 1;
                    }
                }
                if clamped > 0 {
                    compute_page_spans(&mut nodes, total_pages);
                    report.warnings.push(format!(
                        "已强制写入 (--force)：将 {clamped} 条越界页码钳制到 1..{total_pages}"
                    ));
                }
            }
            let out_p = opts.output_path.as_deref().map(Path::new);
            let w = write_bookmarks_and_labels(
                pdf_path,
                &mut nodes,
                offset_res.offset,
                out_p,
                opts.write_page_labels,
                roman_start,
            )?;
            ("written".to_owned(), Some(w))
        };

        on_progress(AutoProgress {
            percent: 1.0,
            stage: AutoStage::Done,
            detail: format!("完成（共 {} 条，偏移 +{}）", nodes.len(), offset_res.offset),
            preview_entries: nodes.iter().take(6).cloned().collect(),
            detected_toc_pages: Some((toc_start, toc_end)),
            detected_offset: Some(offset_res.offset),
        });

        let sample_entries = nodes.iter().take(8).cloned().collect();
        Ok(AutoReport {
            status,
            pdf_path: pdf_path.display().to_string(),
            total_pages,
            is_scanned,
            extraction_source,
            llm_used,
            llm_model: llm_model_used,
            llm_usage,
            toc_pages: [toc_start, toc_end],
            entry_count: nodes.len(),
            offset: offset_res,
            verification: report,
            write: write_info,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            ocr_pages_count: cache.ocr_page_ops,
            sample_entries,
            entries: nodes,
            roman_start_page: roman_start,
        })
    }
}

fn error_audit_report(pdf: &Path, err: String) -> AuditPdfReport {
    AuditPdfReport {
        pdf_path: pdf.display().to_string(),
        healthy: false,
        issues: vec![format!("open_error:{err}")],
        ..Default::default()
    }
}

/// 3-pass section matcher aligned with Python `_match_section_node`:
/// 1) exact section number prefix (e.g. `2.1.6`)
/// 2) title starts with query (case-insensitive)
/// 3) case-insensitive substring match
pub fn match_section_node<'a>(nodes: &'a [TocNode], query: &str) -> Option<&'a TocNode> {
    static RE_SEC_NUM: OnceLock<Regex> = OnceLock::new();
    let re = RE_SEC_NUM
        .get_or_init(|| Regex::new(r"^(?:第\s*)?([A-Za-z]?\d+(?:\.\d+)*)").unwrap());

    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let q_low = q.to_lowercase();

    // Pass 1: exact section number prefix
    for node in nodes {
        if let Some(caps) = re.captures(node.title.trim()) {
            if let Some(m) = caps.get(1) {
                if m.as_str().to_lowercase() == q_low {
                    return Some(node);
                }
            }
        }
    }
    // Pass 2: title starts with query
    for node in nodes {
        if node.title.trim().to_lowercase().starts_with(&q_low) {
            return Some(node);
        }
    }
    // Pass 3: case-insensitive substring
    nodes
        .iter()
        .find(|node| node.title.to_lowercase().contains(&q_low))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::{Content, Operation};
    use lopdf::{Dictionary, Document, Object, Stream, StringFormat};

    fn make_service_test_pdf(path: &Path) {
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
        for p in 1..=5 {
            let text = format!("Page {p} Detailed Section Body Content");
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(14)]),
                    Operation::new("Td", vec![Object::Integer(72), Object::Integer(700)]),
                    Operation::new(
                        "Tj",
                        vec![Object::String(text.into_bytes(), StringFormat::Literal)],
                    ),
                    Operation::new("ET", vec![]),
                ],
            };
            let cid = doc.add_object(Stream::new(Dictionary::new(), content.encode().unwrap()));
            let pid = doc.add_object(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Page".to_vec())),
                ("Parent", Object::Reference(pages_id)),
                ("Resources", Object::Reference(resources_id)),
                (
                    "MediaBox",
                    Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]),
                ),
                ("Contents", Object::Reference(cid)),
            ]));
            kids.push(Object::Reference(pid));
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(kids)),
                ("Count", Object::Integer(5)),
            ])),
        );
        let cat_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(cat_id));
        doc.save(path).unwrap();
    }

    #[test]
    fn apply_audit_and_read_section_end_to_end() {
        let dir = std::env::temp_dir().join(format!("pdftools_svc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sample.pdf");
        let out = dir.join("sample_out.pdf");
        make_service_test_pdf(&src);

        let toc_text = "1 Introduction 1\n  1.1 Overview 2\n2 Deep Dive 3\n  2.1.6 Gradient Descent 4\n";
        let app_rep = PdfTocService::apply(&src, toc_text, 1, Some(&out), true).unwrap();
        assert_eq!(app_rep.status, "written");
        assert_eq!(app_rep.entry_count, 4);
        assert!(app_rep.write.page_labels_written);

        // Audit directory finds 2 PDFs (src unhealthy, out healthy)
        match PdfTocService::audit_path(&dir.to_string_lossy()).unwrap() {
            AuditReport::Dir(d) => {
                assert_eq!(d.total_pdfs, 2);
                assert_eq!(d.healthy_pdfs, 1);
                assert_eq!(d.unhealthy_pdfs, 1);
            }
            AuditReport::Single(_) => panic!("expected directory audit"),
        }

        // 3-pass read_section: pass 1 exact section num "2.1.6", pass 3 substring "Gradient"
        let r1 = PdfTocService::read_section(&out, "2.1.6", 5).unwrap();
        assert_eq!(r1.section.title, "2.1.6 Gradient Descent");
        assert_eq!(r1.pages_read, vec![5]);
        assert!(r1.pages[0].text.contains("Page 5"));

        let r2 = PdfTocService::read_section(&out, "overview", 5).unwrap();
        assert_eq!(r2.section.title, "1.1 Overview");
        assert_eq!(r2.pages_read, vec![3]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_path_handles_multibyte_cjk_path_at_byte_7() {
        // Byte index 7 falls inside '习' in "D:\\学习资料\\..." — must never panic on UTF-8 slice.
        let err = PdfTocService::audit_path("D:\\学习资料\\不存在的测试文件_inkmark.pdf").unwrap_err();
        assert!(
            err.contains("路径不存在"),
            "expected not-found error without panic, got: {err}"
        );
    }

    #[test]
    fn apply_maps_roman_front_matter_pages_consistently_with_page_labels() {
        let dir = std::env::temp_dir().join(format!(
            "pdftools_roman_apply_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("roman_src.pdf");
        let out = dir.join("roman_out.pdf");

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut kids = Vec::new();
        for _ in 1..=12 {
            let pid = doc.add_object(lopdf::Dictionary::from_iter(vec![
                ("Type", lopdf::Object::Name(b"Page".to_vec())),
                ("Parent", lopdf::Object::Reference(pages_id)),
                (
                    "MediaBox",
                    lopdf::Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
                ),
            ]));
            kids.push(lopdf::Object::Reference(pid));
        }
        doc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(lopdf::Dictionary::from_iter(vec![
                ("Type", lopdf::Object::Name(b"Pages".to_vec())),
                ("Count", lopdf::Object::Integer(12)),
                ("Kids", lopdf::Object::Array(kids)),
            ])),
        );
        let cat_id = doc.add_object(lopdf::Dictionary::from_iter(vec![
            ("Type", lopdf::Object::Name(b"Catalog".to_vec())),
            ("Pages", lopdf::Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", lopdf::Object::Reference(cat_id));
        doc.save(&src).unwrap();

        let toc = "Preface ii\nThanks iv\nBody 1\n";
        let rep = PdfTocService::apply(&src, toc, 4, Some(&out), true).unwrap();
        assert_eq!(rep.entry_count, 3);
        let out_info = PdfTocService::outline(&out, None).unwrap();
        let pages: Vec<i32> = out_info.entries.iter().map(|e| e.pdf_page).collect();
        assert_eq!(pages, vec![2, 4, 5]);

        // Roman pages with non-positive offset must fail loudly instead of silently clamping to page 1
        assert!(PdfTocService::apply(&src, toc, 0, Some(&out), true).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
