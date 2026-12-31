use crate::models::{LineBox, OffsetResult, Roi, TocNode, VerifyReport, FULL_PAGE_ROI};
use crate::ocr::OcrBackend;
use crate::pdf_io::{extract_native_page_lines_pdfdoc, PdfDoc};
use crate::toc_parser::{
    assemble_visual_lines, canonicalize_for_match, compute_page_spans, extract_loose_page_token,
    filter_page_noise, is_cjk, is_non_toc_list_header, is_toc_header, normalize_toc_levels,
    parse_roman, re_dot_leader, split_columns, valid_monotonic_indices,
};
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

type NormRoiKey = (i32, i32, i32, i32);

fn roi_key(r: Roi) -> NormRoiKey {
    (
        (r.0.clamp(0.0, 1.0) * 1000.0).round() as i32,
        (r.1.clamp(0.0, 1.0) * 1000.0).round() as i32,
        (r.2.clamp(0.0, 1.0) * 1000.0).round() as i32,
        (r.3.clamp(0.0, 1.0) * 1000.0).round() as i32,
    )
}

fn filter_boxes_to_rois(boxes: &[LineBox], rois: &[Roi]) -> Vec<LineBox> {
    if rois.is_empty() || (rois.len() == 1 && rois[0] == FULL_PAGE_ROI) {
        return boxes.to_vec();
    }
    boxes
        .iter()
        .filter(|b| {
            let cx = b.x + b.w * 0.5;
            let cy = b.y + b.h * 0.5;
            rois.iter()
                .any(|&(x0, y0, x1, y1)| cx >= x0 - 0.02 && cx <= x1 + 0.02 && cy >= y0 - 0.02 && cy <= y1 + 0.02)
        })
        .cloned()
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheOrigin {
    Native,
    Ocr,
    NativeAfterEmptyOcr,
}

type CacheKey = (usize, bool, Vec<NormRoiKey>);
type CacheVal = (Vec<LineBox>, CacheOrigin);

pub struct PageCache {
    store: HashMap<CacheKey, CacheVal>,
    pub ocr_page_ops: usize,
}

impl Default for PageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl PageCache {
    pub fn new() -> Self {
        Self {
            store: HashMap::new(),
            ocr_page_ops: 0,
        }
    }

    pub fn get(&self, page: usize, accurate: bool, rois: &[Roi], ocr_only: bool) -> Option<Vec<LineBox>> {
        self.get_with_origin(page, accurate, rois, ocr_only)
            .map(|(boxes, _)| boxes)
    }

    pub fn get_with_origin(
        &self,
        page: usize,
        accurate: bool,
        rois: &[Roi],
        ocr_only: bool,
    ) -> Option<(Vec<LineBox>, bool)> {
        self.get_with_cache_origin(page, accurate, rois, ocr_only)
            .map(|(boxes, origin)| (boxes, origin == CacheOrigin::Ocr))
    }

    fn get_with_cache_origin(
        &self,
        page: usize,
        accurate: bool,
        rois: &[Roi],
        ocr_only: bool,
    ) -> Option<(Vec<LineBox>, CacheOrigin)> {
        let key_rois: Vec<NormRoiKey> = if rois.is_empty() {
            vec![roi_key(FULL_PAGE_ROI)]
        } else {
            rois.iter().copied().map(roi_key).collect()
        };
        let full_key = vec![roi_key(FULL_PAGE_ROI)];
        let acc_cands: &[bool] = if accurate { &[true] } else { &[true, false] };
        for &acc in acc_cands {
            if let Some((val, origin)) = self.store.get(&(page, acc, key_rois.clone())) {
                if !ocr_only || *origin == CacheOrigin::Ocr {
                    return Some((val.clone(), *origin));
                }
            }
            if key_rois != full_key {
                if let Some((val, origin)) = self.store.get(&(page, acc, full_key.clone())) {
                    if !ocr_only || *origin == CacheOrigin::Ocr {
                        return Some((filter_boxes_to_rois(val, rois), *origin));
                    }
                }
            }
        }
        None
    }

    pub fn put(&mut self, page: usize, boxes: Vec<LineBox>, accurate: bool, rois: &[Roi], from_ocr: bool) {
        let origin = if from_ocr {
            CacheOrigin::Ocr
        } else {
            CacheOrigin::Native
        };
        self.put_with_origin(page, boxes, accurate, rois, origin);
    }

    fn put_with_origin(
        &mut self,
        page: usize,
        boxes: Vec<LineBox>,
        accurate: bool,
        rois: &[Roi],
        origin: CacheOrigin,
    ) {
        let key_rois: Vec<NormRoiKey> = if rois.is_empty() {
            vec![roi_key(FULL_PAGE_ROI)]
        } else {
            rois.iter().copied().map(roi_key).collect()
        };
        self.store.insert((page, accurate, key_rois), (boxes, origin));
        if origin != CacheOrigin::Native {
            self.ocr_page_ops += 1;
        }
    }
}

pub fn get_pages_lines(
    doc: &PdfDoc,
    pages: &[usize],
    ocr: Option<&dyn OcrBackend>,
    fast: bool,
    rois: &[Roi],
    force_ocr: bool,
    cache: &mut PageCache,
) -> Result<(BTreeMap<usize, Vec<LineBox>>, String), String> {
    let eff_rois: Vec<Roi> = if rois.is_empty() {
        vec![FULL_PAGE_ROI]
    } else {
        rois.to_vec()
    };
    let accurate = !fast;
    let total = doc.total_pages();

    let mut result = BTreeMap::new();
    let mut uncached = Vec::new();
    let mut seen = HashSet::new();
    let mut any_ocr = false;
    for &p in pages {
        if p < 1 || p > total || !seen.insert(p) {
            continue;
        }
        if let Some((hit, origin)) = cache.get_with_cache_origin(p, accurate, &eff_rois, force_ocr)
        {
            let can_upgrade_sparse_native = origin == CacheOrigin::Native
                && ocr.is_some()
                && {
                    let joined: String = hit.iter().map(|b| b.text.as_str()).collect();
                    joined.chars().count() < 15 || crate::pdf_io::is_corrupted_text_layer(&joined)
                };
            if can_upgrade_sparse_native {
                uncached.push(p);
            } else {
                result.insert(p, hit);
                if origin == CacheOrigin::Ocr {
                    any_ocr = true;
                }
            }
        } else {
            uncached.push(p);
        }
    }
    if uncached.is_empty() {
        let src = if any_ocr {
            ocr.map(|o| o.name().to_owned())
                .unwrap_or_else(|| "ocr".to_owned())
        } else {
            "native".to_owned()
        };
        return Ok((result, src));
    }

    let mut need_ocr = Vec::new();
    if force_ocr {
        need_ocr = uncached;
    } else {
        let native = extract_native_page_lines_pdfdoc(doc, &uncached);
        for p in uncached {
            let raw = native.get(&p).cloned().unwrap_or_default();
            let filtered = filter_boxes_to_rois(&raw, &eff_rois);
            let joined = raw.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join("");
            if joined.chars().count() < 15 || crate::pdf_io::is_corrupted_text_layer(&joined) {
                need_ocr.push(p);
            } else {
                cache.put(p, filtered.clone(), true, &eff_rois, false);
            }
            result.insert(p, filtered);
        }
    }

    if !need_ocr.is_empty() {
        if let Some(backend) = ocr {
            let ocr_res = backend.ocr_pages(doc, &need_ocr, &eff_rois, fast)?;
            for p in need_ocr {
                let boxes = ocr_res.get(&p).cloned().unwrap_or_default();
                let had_native_fallback = result.get(&p).is_some_and(|v| !v.is_empty());
                if !boxes.is_empty() || !had_native_fallback {
                    result.insert(p, boxes.clone());
                    cache.put(p, boxes, accurate, &eff_rois, true);
                    any_ocr = true;
                } else {
                    cache.put_with_origin(
                        p,
                        result[&p].clone(),
                        accurate,
                        &eff_rois,
                        CacheOrigin::NativeAfterEmptyOcr,
                    );
                }
            }
        } else {
            for p in need_ocr {
                result.entry(p).or_default();
            }
        }
    }

    let source = if any_ocr {
        ocr.map(|o| o.name().to_owned())
            .unwrap_or_else(|| "ocr".to_owned())
    } else {
        "native".to_owned()
    };

    Ok((result, source))
}

fn has_toc_banner(boxes: &[LineBox]) -> bool {
    static RE_STRIP: OnceLock<Regex> = OnceLock::new();
    let re = RE_STRIP.get_or_init(|| Regex::new(r"(?i)\b(?:\d{1,4}|[ivxlcdm]{1,6})\b").unwrap());
    for b in boxes {
        let t = b.text.trim();
        if t.is_empty() {
            continue;
        }
        if is_toc_header(t) {
            return true;
        }
        let cleaned = re.replace_all(t, "");
        if !cleaned.trim().is_empty() && is_toc_header(&cleaned) {
            return true;
        }
    }
    for vl in assemble_visual_lines(boxes, 0.0, 1.0, 0) {
        if is_toc_header(&vl.text) {
            return true;
        }
        let cleaned = re.replace_all(&vl.text, "");
        if !cleaned.trim().is_empty() && is_toc_header(&cleaned) {
            return true;
        }
    }
    false
}

fn has_non_toc_list_banner(boxes: &[LineBox]) -> bool {
    if boxes.iter().any(|b| is_non_toc_list_header(&b.text)) {
        return true;
    }
    assemble_visual_lines(boxes, 0.0, 1.0, 0)
        .iter()
        .any(|vl| is_non_toc_list_header(&vl.text))
}

pub struct TocPageScore {
    pub has_heading: bool,
    pub is_non_toc_list: bool,
    pub count: usize,
    pub first_num: Option<i32>,
    pub max_num: Option<i32>,
    pub long_prose_lines: usize,
    pub dot_leader_lines: usize,
    pub roman_page: Option<i32>,
    pub is_toc: bool,
    pub is_toc_cont: bool,
}

pub fn score_toc_page(boxes: &[LineBox], total_pages: usize) -> TocPageScore {
    let has_heading = has_toc_banner(boxes);
    let is_non_toc_list = has_non_toc_list_banner(boxes) && !has_heading;
    let mut roman_page = None;
    for b in boxes {
        if b.y < 0.18 || b.y_bottom() > 0.82 {
            for tok in b.text.split_whitespace() {
                if let Some(rv) = parse_roman(tok, 80) {
                    roman_page = Some(rv);
                }
            }
        }
    }

    let filtered = filter_page_noise(boxes);
    let cols = split_columns(&filtered);
    let mut total_vlines = 0usize;
    let mut num_tokens: Vec<(i32, bool)> = Vec::new();
    let mut dot_leader_lines = 0usize;
    let mut long_prose_lines = 0usize;

    for (ci, (col_boxes, xmin, xmax)) in cols.into_iter().enumerate() {
        let vlines = assemble_visual_lines(&col_boxes, xmin, xmax, ci);
        total_vlines += vlines.len();
        let col_w = (xmax - xmin).max(0.15);
        for vl in vlines {
            let has_leader = re_dot_leader().is_match(&vl.text);
            if has_leader {
                dot_leader_lines += 1;
            }
            let rel_right = (vl.x_right - xmin) / col_w;
            let right_or_sep = has_leader
                || vl.last_gap >= 0.03 * col_w
                || rel_right >= 0.65
                || vl.text.trim().chars().count() <= 8;
            if right_or_sep {
                if let Some(tok) = extract_loose_page_token(&vl.text, total_pages) {
                    num_tokens.push(tok);
                    continue;
                }
            }
            if vl.text.chars().count() >= 65 && !has_leader {
                long_prose_lines += 1;
            }
        }
    }

    let count = num_tokens.len();
    let total_pairs = count.saturating_sub(1);
    let mut mono_pairs = 0usize;
    for i in 0..total_pairs {
        let (v1, r1) = num_tokens[i];
        let (v2, r2) = num_tokens[i + 1];
        if (r1 && !r2) || (r1 == r2 && v2 >= v1) {
            mono_pairs += 1;
        }
    }
    let mono_ratio = if total_pairs > 0 {
        mono_pairs as f32 / total_pairs as f32
    } else {
        0.0
    };
    let first_num = num_tokens.iter().find(|&&(_, r)| !r).map(|&(v, _)| v);
    let max_num = num_tokens
        .iter()
        .filter(|&&(_, r)| !r)
        .map(|&(v, _)| v)
        .max();
    let density = count as f32 / total_vlines.max(1) as f32;

    let is_toc = !is_non_toc_list
        && ((has_heading && long_prose_lines <= 4)
            || (count >= 4 && mono_ratio >= 0.55 && density >= 0.20 && long_prose_lines <= 3)
            || (dot_leader_lines >= 4 && long_prose_lines <= 3));
    let is_toc_cont = !is_non_toc_list
        && ((has_heading && long_prose_lines <= 4)
            || (count >= 2 && mono_ratio >= 0.50 && density >= 0.20 && long_prose_lines <= 3)
            || (dot_leader_lines >= 3 && long_prose_lines <= 3));

    TocPageScore {
        has_heading,
        is_non_toc_list,
        count,
        first_num,
        max_num,
        long_prose_lines,
        dot_leader_lines,
        roman_page,
        is_toc,
        is_toc_cont,
    }
}

pub fn extract_roman_anchors(toc_boxes: &BTreeMap<usize, Vec<LineBox>>) -> HashMap<usize, i32> {
    let mut out = HashMap::new();
    for (&p, boxes) in toc_boxes {
        for b in boxes {
            if b.y < 0.18 || b.y_bottom() > 0.82 {
                for tok in b.text.split_whitespace() {
                    if let Some(rv) = parse_roman(tok, 80) {
                        out.insert(p, rv);
                    }
                }
            }
        }
    }
    out
}

pub struct TocDetectResult {
    pub found: bool,
    pub start_page: usize,
    pub end_page: usize,
    pub roman_anchors: HashMap<usize, i32>,
}

pub fn detect_toc_pages(
    doc: &PdfDoc,
    is_scanned: bool,
    ocr: Option<&dyn OcrBackend>,
    max_scan_pages: usize,
    cache: &mut PageCache,
) -> Result<TocDetectResult, String> {
    let total = doc.total_pages();
    if total == 0 {
        return Err("PDF 共 0 页".to_owned());
    }

    if !is_scanned {
        let scan_limit = max_scan_pages.min(total);
        let pages: Vec<usize> = (1..=scan_limit).collect();
        let boxes_map = extract_native_page_lines_pdfdoc(doc, &pages);
        let mut scores = BTreeMap::new();
        let mut sparse_pages = Vec::new();
        let mut sparse_set = HashSet::new();
        for p in pages {
            let bs = boxes_map.get(&p).cloned().unwrap_or_default();
            let joined: String = bs.iter().map(|b| b.text.as_str()).collect();
            let is_sparse =
                joined.chars().count() < 15 || crate::pdf_io::is_corrupted_text_layer(&joined);
            scores.insert(p, score_toc_page(&bs, total));
            if is_sparse {
                sparse_pages.push(p);
                sparse_set.insert(p);
            } else {
                cache.put(p, bs, true, &[FULL_PAGE_ROI], false);
            }
        }
        let mut start = scores
            .iter()
            .find(|(_, s)| s.has_heading && s.long_prose_lines <= 4)
            .or_else(|| scores.iter().find(|(_, s)| s.is_toc))
            .map(|(&p, _)| p);

        // Hybrid PDF fallback: if native pages found no TOC but there are image-only/sparse pages
        // in the front matter, run OCR on those sparse pages so image TOC pages are detected.
        if start.is_none() && !sparse_pages.is_empty() {
            if let Some(backend) = ocr {
                let (ocr_boxes, _) = get_pages_lines(
                    doc,
                    &sparse_pages,
                    Some(backend),
                    true,
                    &[FULL_PAGE_ROI],
                    true,
                    cache,
                )?;
                for p in &sparse_pages {
                    let bs = ocr_boxes.get(p).cloned().unwrap_or_default();
                    scores.insert(*p, score_toc_page(&bs, total));
                    sparse_set.remove(p);
                }
                start = scores
                    .iter()
                    .find(|(_, s)| s.has_heading && s.long_prose_lines <= 4)
                    .or_else(|| scores.iter().find(|(_, s)| s.is_toc))
                    .map(|(&p, _)| p);
            }
        }

        let Some(mut start_page) = start else {
            return Ok(TocDetectResult {
                found: false,
                start_page: 0,
                end_page: 0,
                roman_anchors: HashMap::new(),
            });
        };
        let mut end_page = start_page;
        // A native TOC hit may be a continuation of an image-only TOC.
        // Stop at the first gap instead of running OCR on all front matter.
        if let Some(backend) = ocr {
            for p in (1..start_page).rev() {
                if !sparse_set.contains(&p) {
                    break;
                }
                let (boxes, _) = get_pages_lines(
                    doc,
                    &[p],
                    Some(backend),
                    true,
                    &[FULL_PAGE_ROI],
                    true,
                    cache,
                )?;
                let lines = boxes.get(&p).map(Vec::as_slice).unwrap_or_default();
                let score = score_toc_page(lines, total);
                if !score.is_toc_cont {
                    break;
                }
                scores.insert(p, score);
                start_page = p;
            }
        }
        let hard_cap = total.min(max_scan_pages.max(end_page + 25));
        for p in (end_page + 1)..=hard_cap {
            let mut needs_ocr = sparse_set.remove(&p);
            scores.entry(p).or_insert_with(|| {
                let extra = extract_native_page_lines_pdfdoc(doc, &[p]);
                let bs = extra.get(&p).cloned().unwrap_or_default();
                let joined: String = bs.iter().map(|b| b.text.as_str()).collect();
                let is_sparse = joined.chars().count() < 15
                    || crate::pdf_io::is_corrupted_text_layer(&joined);
                if is_sparse {
                    needs_ocr = true;
                } else {
                    cache.put(p, bs.clone(), true, &[FULL_PAGE_ROI], false);
                }
                score_toc_page(&bs, total)
            });
            if needs_ocr {
                if let Some(backend) = ocr {
                    let (ocr_b, _) = get_pages_lines(
                        doc,
                        &[p],
                        Some(backend),
                        true,
                        &[FULL_PAGE_ROI],
                        true,
                        cache,
                    )?;
                    if let Some(ob) = ocr_b.get(&p) {
                        if !ob.is_empty() {
                            scores.insert(p, score_toc_page(ob, total));
                        }
                    }
                }
            }
            if scores.get(&p).is_some_and(|s| s.is_toc_cont) {
                end_page = p;
            } else {
                break;
            }
        }
        let mut roman_anchors = HashMap::new();
        for p in start_page..=end_page {
            if let Some(rv) = scores.get(&p).and_then(|s| s.roman_page) {
                roman_anchors.insert(p, rv);
            }
        }
        return Ok(TocDetectResult {
            found: true,
            start_page,
            end_page,
            roman_anchors,
        });
    }

    // Scanned PDF path: streaming top-banner + right-strip probe -> full-page fallback
    let backend = ocr.ok_or_else(|| "扫描版 PDF 需要本地 OCR 引擎（未找到 RapidOcrNcnn-json / RapidOCR-json）".to_owned())?;
    let probe_rois: &[Roi] = &[(0.0, 0.0, 1.0, 0.28), (0.68, 0.28, 1.0, 1.0)];

    let mut in_toc = false;
    let mut start_page: Option<usize> = None;
    let mut end_page: Option<usize> = None;
    let mut start_has_heading = false;
    let mut start_first_num: Option<i32> = None;
    let mut max_seen_num = 0i32;
    let mut consecutive_misses = 0usize;
    let mut roman_anchors = HashMap::new();

    let hard_cap = total.min(max_scan_pages.max(35));
    let search_cap = total.min(25);
    let mut cur = 1usize;

    while cur <= hard_cap {
        if !in_toc && cur > search_cap {
            break;
        }
        let batch_end = (if in_toc { hard_cap } else { search_cap }).min(cur + 3);
        let batch: Vec<usize> = (cur..=batch_end).collect();
        let res = backend.ocr_pages(doc, &batch, probe_rois, true)?;
        let mut done = false;

        for p in batch {
            let boxes = res.get(&p).cloned().unwrap_or_default();
            cache.put(p, boxes.clone(), false, probe_rois, true);

            let sc = score_toc_page(&boxes, total);
            let mut page_is_toc = if in_toc { sc.is_toc_cont } else { sc.is_toc };
            if in_toc
                && page_is_toc
                && max_seen_num >= 20
                && !sc.has_heading
                && sc.dot_leader_lines < 3
                && sc.max_num.is_some_and(|m| (m as f32) < max_seen_num as f32 * 0.5)
            {
                page_is_toc = false;
            }
            if page_is_toc {
                if !in_toc {
                    in_toc = true;
                    start_page = Some(p);
                    end_page = Some(p);
                    start_has_heading = sc.has_heading;
                    start_first_num = sc.first_num;
                } else {
                    end_page = Some(p);
                }
                consecutive_misses = 0;
                if let Some(m) = sc.max_num {
                    max_seen_num = max_seen_num.max(m);
                }
                if let Some(rv) = sc.roman_page {
                    roman_anchors.insert(p, rv);
                }
            } else if in_toc {
                consecutive_misses += 1;
                if consecutive_misses >= 2 {
                    done = true;
                    break;
                }
            }
        }
        if done {
            break;
        }
        cur = batch_end + 1;
    }

    // Wide-net full-page fallback if probe missed or hit a weak single non-banner page
    let is_weak_single = start_page.is_some() && start_page == end_page && !start_has_heading;
    if start_page.is_none() || is_weak_single {
        let fb_limit = total.min(15);
        let fb_pages: Vec<usize> = (1..=fb_limit).collect();
        let fb_res = backend.ocr_pages(doc, &fb_pages, &[FULL_PAGE_ROI], false)?;
        let mut fb_scores = BTreeMap::new();
        for p in fb_pages {
            let bs = fb_res.get(&p).cloned().unwrap_or_default();
            cache.put(p, bs.clone(), true, &[FULL_PAGE_ROI], true);
            fb_scores.insert(p, score_toc_page(&bs, total));
        }
        let picked = fb_scores
            .iter()
            .find(|(_, s)| s.has_heading && s.long_prose_lines <= 4)
            .or_else(|| fb_scores.iter().find(|(_, s)| s.is_toc))
            .map(|(&p, _)| p);
        if let Some(s) = picked {
            let mut e = s;
            let mut misses = 0usize;
            for p in (s + 1)..=hard_cap.min(s + 15) {
                let sc = if let Some(existing) = fb_scores.get(&p) {
                    existing
                } else {
                    let r = backend.ocr_pages(doc, &[p], &[FULL_PAGE_ROI], false)?;
                    let bs = r.get(&p).cloned().unwrap_or_default();
                    cache.put(p, bs.clone(), true, &[FULL_PAGE_ROI], true);
                    fb_scores.insert(p, score_toc_page(&bs, total));
                    fb_scores.get(&p).unwrap()
                };
                if sc.is_toc_cont {
                    e = p;
                    misses = 0;
                    if let Some(rv) = sc.roman_page {
                        roman_anchors.insert(p, rv);
                    }
                } else {
                    misses += 1;
                    if misses >= 2 {
                        break;
                    }
                }
            }
            start_page = Some(s);
            end_page = Some(e);
            start_has_heading = fb_scores.get(&s).is_some_and(|x| x.has_heading);
            start_first_num = fb_scores.get(&s).and_then(|x| x.first_num);
        }
    }

    // Backward 1-2 page guard
    if let Some(mut sp) = start_page {
        if sp > 1 && (!start_has_heading || start_first_num.unwrap_or(99) > 3) {
            for back in (sp.saturating_sub(2)..sp).rev() {
                if back < 1 {
                    continue;
                }
                let bs = if let Some(hit) = cache.get(back, true, &[FULL_PAGE_ROI], true) {
                    hit
                } else {
                    let r = backend.ocr_pages(doc, &[back], &[FULL_PAGE_ROI], false)?;
                    let b = r.get(&back).cloned().unwrap_or_default();
                    cache.put(back, b.clone(), true, &[FULL_PAGE_ROI], true);
                    b
                };
                let sc = score_toc_page(&bs, total);
                if sc.is_toc {
                    sp = back;
                    if let Some(rv) = sc.roman_page {
                        roman_anchors.insert(back, rv);
                    }
                    if sc.has_heading || sc.first_num.is_some_and(|n| n <= 3) {
                        break;
                    }
                } else {
                    break;
                }
            }
            start_page = Some(sp);
        }
    }

    match (start_page, end_page) {
        (Some(s), Some(e)) => Ok(TocDetectResult {
            found: true,
            start_page: s,
            end_page: e,
            roman_anchors,
        }),
        _ => Ok(TocDetectResult {
            found: false,
            start_page: 0,
            end_page: 0,
            roman_anchors: HashMap::new(),
        }),
    }
}

fn extract_core_and_prefix(title: &str) -> (String, String) {
    let t = title.trim();
    let canon = canonicalize_for_match(t);
    if canon.is_empty() {
        return (String::new(), String::new());
    }
    static RE_PREF: OnceLock<Regex> = OnceLock::new();
    let re = RE_PREF.get_or_init(|| {
        Regex::new(concat!(
            r"^(?:第[零一二三四五六七八九十百千\d]+[篇卷部章节单元]",
            r"|附录[a-z\d]?",
            r"|(?:part|chapter|section|appendix|unit|lecture)\d+",
            r"|[a-z]\d{1,4}",
            r"|\d{1,6})"
        ))
        .unwrap()
    });
    if let Some(m) = re.find(&canon) {
        let rest = &canon[m.end()..];
        if !rest.is_empty() {
            return (rest.to_owned(), m.as_str().to_owned());
        }
    }
    (canon, String::new())
}

fn score_text_window(core: &str, prefix: &str, win: &str, prev: &str) -> f32 {
    if win.is_empty() || core.is_empty() {
        return 0.0;
    }
    let has_cjk = core.chars().any(is_cjk);
    let min_exact = if has_cjk { 3 } else { 5 };
    let mut score = 0.0_f32;
    if core.chars().count() >= min_exact && win.contains(core) {
        score = 0.92;
    } else if has_cjk {
        let chars: Vec<char> = core.chars().filter(|&c| is_cjk(c)).collect();
        if chars.len() >= 2 {
            let mut hits = 0usize;
            for w in chars.windows(2) {
                let mut bg = String::with_capacity(6);
                bg.push(w[0]);
                bg.push(w[1]);
                if win.contains(&bg) {
                    hits += 1;
                }
            }
            score = (hits as f32 / (chars.len() - 1) as f32) * 0.90;
        }
    } else {
        let chars: Vec<char> = core.chars().collect();
        if chars.len() >= 3 {
            let mut hits = 0usize;
            for w in chars.windows(3) {
                let tri: String = w.iter().collect();
                if win.contains(&tri) {
                    hits += 1;
                }
            }
            score = (hits as f32 / (chars.len() - 2) as f32) * 0.88;
        }
    }
    if !prefix.is_empty() && score >= 0.40 && (win.contains(prefix) || prev.contains(prefix)) {
        score = (score + 0.12).min(1.0);
    }
    score
}

pub fn heading_match_score(title: &str, boxes: &[LineBox], expected_book_page: Option<i32>, y_max_body: f32) -> f32 {
    if boxes.is_empty() {
        return 0.0;
    }
    let (core, prefix) = extract_core_and_prefix(title);
    if core.is_empty() {
        return 0.0;
    }
    let upper: Vec<LineBox> = boxes.iter().filter(|b| b.y <= y_max_body).cloned().collect();
    let use_boxes = if upper.is_empty() { boxes } else { &upper };
    let vlines = assemble_visual_lines(use_boxes, 0.0, 1.0, 0);
    let mut body: Vec<String> = Vec::new();
    let mut hdr: Vec<String> = Vec::new();
    for vl in vlines {
        let c = canonicalize_for_match(&vl.text);
        if vl.y_top >= 0.075 {
            body.push(c);
        } else {
            hdr.push(c);
        }
    }
    if body.is_empty() {
        body = hdr;
        hdr = Vec::new();
    }
    let best_in = |lines: &[String]| -> f32 {
        let mut best = 0.0_f32;
        for i in 0..lines.len() {
            let prev = if i > 0 { lines[i - 1].as_str() } else { "" };
            best = best.max(score_text_window(&core, &prefix, &lines[i], prev));
            if i + 1 < lines.len() {
                let two = format!("{}{}", lines[i], lines[i + 1]);
                best = best.max(score_text_window(&core, &prefix, &two, prev));
            }
        }
        best
    };

    let body_score = best_in(&body);
    let hdr_score = best_in(&hdr).min(0.46);
    let has_bp = expected_book_page.is_some_and(|bp| {
        let s = bp.to_string();
        boxes
            .iter()
            .any(|b| (b.y < 0.18 || b.y_bottom() > 0.82) && b.text.split_whitespace().any(|tok| tok.trim_matches(|c: char| !c.is_ascii_digit()) == s))
    });

    let mut score = body_score;
    if body_score >= 0.35 && has_bp {
        score = (body_score + 0.08).min(1.0);
    }
    if hdr_score >= 0.40 {
        score = score.max(hdr_score + if has_bp { 0.14 } else { 0.0 });
    }
    score
}

fn extract_hf_integers(boxes: &[LineBox], total_pages: usize) -> HashSet<i32> {
    static RE_SKIP: OnceLock<Regex> = OnceLock::new();
    static RE_INT: OnceLock<Regex> = OnceLock::new();
    let skip = RE_SKIP.get_or_init(|| {
        Regex::new(r"(?i)(?:第\s*\d+\s*[篇卷部章节单元]|(?:Part|Chapter|Section|Appendix|Unit)\s+\d+|\d+(?:\.\d+)+|\d+-\d+)").unwrap()
    });
    let num_re = RE_INT.get_or_init(|| Regex::new(r"\b(\d{1,4})\b").unwrap());
    let mut out = HashSet::new();
    for b in boxes {
        if !(b.y < 0.18 || b.y_bottom() > 0.82) {
            continue;
        }
        let cleaned = skip.replace_all(&b.text, " ");
        for cap in num_re.captures_iter(&cleaned) {
            if let Ok(v) = cap[1].parse::<i32>() {
                if v >= 1 && (v as usize) <= total_pages {
                    out.insert(v);
                }
            }
        }
    }
    out
}

fn select_verify_anchors(nodes: &[TocNode], max_anchors: usize, total_pages: usize) -> Vec<&TocNode> {
    let valid = valid_monotonic_indices(nodes, total_pages);
    let use_valid = valid.len() >= 2;
    let eligible: Vec<&TocNode> = nodes
        .iter()
        .enumerate()
        .filter(|(i, n)| {
            !n.is_roman
                && !n.is_absolute
                && n.book_page.is_some_and(|bp| bp >= 1)
                && (!use_valid || valid.contains(i))
                && extract_core_and_prefix(&n.title).0.chars().count() >= 3
        })
        .map(|(_, n)| n)
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }
    let l1: Vec<&TocNode> = eligible.iter().copied().filter(|n| n.level == 1).collect();
    let l12: Vec<&TocNode> = eligible.iter().copied().filter(|n| n.level <= 2).collect();
    let pool = if l1.len() >= 3 {
        l1
    } else if l12.len() >= 3 {
        l12
    } else {
        eligible
    };
    let mut by_bp: BTreeMap<i32, &TocNode> = BTreeMap::new();
    for n in pool {
        let bp = n.book_page.unwrap();
        let replace = by_bp.get(&bp).map(|p| n.level < p.level).unwrap_or(true);
        if replace {
            by_bp.insert(bp, n);
        }
    }
    let dedup: Vec<&TocNode> = by_bp.into_values().collect();
    if dedup.len() <= max_anchors {
        return dedup;
    }
    let step = (dedup.len() - 1) as f32 / (max_anchors - 1).max(1) as f32;
    let mut out = Vec::new();
    let mut used = HashSet::new();
    for i in 0..max_anchors {
        let idx = ((i as f32 * step).round() as usize).min(dedup.len() - 1);
        if used.insert(idx) {
            out.push(dedup[idx]);
        }
    }
    out
}

fn classify_offset_confidence(best_hits: usize, best_hf_v: usize) -> &'static str {
    if best_hits >= 2 || (best_hits >= 1 && best_hf_v >= 4) {
        "high"
    } else if best_hits == 1 {
        "medium"
    } else {
        "low"
    }
}

pub fn auto_detect_offset(
    doc: &PdfDoc,
    nodes: &[TocNode],
    toc_end: usize,
    total_pages: usize,
    is_scanned: bool,
    ocr: Option<&dyn OcrBackend>,
    cache: &mut PageCache,
) -> Result<OffsetResult, String> {
    let anchors = select_verify_anchors(nodes, 4, total_pages);
    if anchors.is_empty() {
        return Ok(OffsetResult {
            offset: 0,
            confidence: "low".to_owned(),
            method: "none".to_owned(),
            ..Default::default()
        });
    }

    let valid_idx = valid_monotonic_indices(nodes, total_pages);
    let first_bp = valid_idx
        .iter()
        .filter_map(|&i| nodes.get(i).and_then(|n| n.book_page))
        .filter(|&bp| bp >= 1)
        .min()
        .unwrap_or_else(|| {
            nodes
                .iter()
                .filter(|n| !n.is_roman && !n.is_absolute)
                .filter_map(|n| n.book_page)
                .filter(|&bp| bp >= 1)
                .min()
                .unwrap_or(1)
        });

    // Stage 1: sample 7 body pages' header+footer strips
    let start = (toc_end + 5).clamp(1, total_pages);
    let end = ((total_pages as f32 * 0.85) as usize).max(start).min(total_pages);
    let mut sample_pages = Vec::new();
    if end - start < 7 {
        sample_pages.extend(start..=end);
    } else {
        let step = (end - start) as f32 / 6.0;
        let mut seen = BTreeMap::new();
        for i in 0..7 {
            let p = ((start as f32 + i as f32 * step).round() as usize).clamp(start, end);
            seen.insert(p, ());
        }
        sample_pages.extend(seen.into_keys());
    }

    let hf_rois: &[Roi] = &[(0.0, 0.0, 1.0, 0.18), (0.0, 0.82, 1.0, 1.0)];
    let (hf_boxes, _) = get_pages_lines(doc, &sample_pages, ocr, true, hf_rois, is_scanned, cache)?;

    let max_delta = (total_pages / 2).clamp(65, 140) as i32;
    let min_delta = if toc_end <= total_pages / 2 {
        toc_end as i32 + 1 - first_bp
    } else {
        -10
    };

    let mut delta_votes: HashMap<i32, usize> = HashMap::new();
    for p in sample_pages {
        let mut page_deltas = HashSet::new();
        if let Some(bs) = hf_boxes.get(&p) {
            for num in extract_hf_integers(bs, total_pages) {
                let d = p as i32 - num;
                if (min_delta..=max_delta).contains(&d) {
                    page_deltas.insert(d);
                }
            }
        }
        for d in page_deltas {
            *delta_votes.entry(d).or_insert(0) += 1;
        }
    }

    let mut ranked: Vec<(i32, usize)> = delta_votes.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| (a.0 - toc_end as i32).abs().cmp(&(b.0 - toc_end as i32).abs())));
    ranked.truncate(5);

    let fallback = (toc_end as i32 + 1 - first_bp).max(0);
    for fb in [fallback, toc_end as i32, 0] {
        if fb >= min_delta.max(0) && !ranked.iter().any(|&(d, _)| d == fb) {
            ranked.push((fb, 0));
        }
    }

    // Stage 2: verify top candidates on top-40% ROI
    let verify_rois: &[Roi] = &[(0.0, 0.0, 1.0, 0.40)];
    let mut best_offset = ranked.first().map(|&(d, _)| d).unwrap_or(0);
    let mut best_hits = 0usize;
    let mut best_tested = 0usize;
    let mut best_hf_v = ranked.first().map(|&(_, v)| v).unwrap_or(0);
    let mut best_score = -1.0_f32;
    let mut best_matches: Vec<serde_json::Value> = Vec::new();
    let mut votes_map: HashMap<String, usize> = HashMap::new();
    let mut confirmed = false;

    for &(delta, hf_v) in &ranked {
        let mut hits = 0usize;
        let mut tested = 0usize;
        let mut misses = 0usize;
        let mut sum_s = 0.0_f32;
        let mut max_s = 0.0_f32;
        let mut matches = Vec::new();
        for anchor in &anchors {
            let bp = anchor.book_page.unwrap();
            let p = bp + delta;
            if p <= toc_end as i32 || p as usize > total_pages {
                continue;
            }
            tested += 1;
            let (fetched, _) =
                get_pages_lines(doc, &[p as usize], ocr, false, verify_rois, is_scanned, cache)?;
            let boxes = fetched.get(&(p as usize)).map(Vec::as_slice).unwrap_or(&[]);
            let score = heading_match_score(&anchor.title, boxes, Some(bp), 0.40);
            if score >= 0.55 {
                hits += 1;
                sum_s += score;
                max_s = max_s.max(score);
                misses = 0;
                matches.push(serde_json::json!({"title": anchor.title, "book_page": bp, "pdf_page": p, "score": (score * 100.0).round() / 100.0}));
                // Mirror Python's strong-consensus fast short-circuit:
                // hf_v >= 5 with a high-confidence match (>= 0.85), or hf_v >= 4 with >= 2 hits,
                // or hf_v >= 2 with >= 2 hits.
                if (hf_v >= 5 && score >= 0.85) || (hits >= 2 && hf_v >= 2) {
                    break;
                }
            } else {
                misses += 1;
                if misses >= 2 && hits == 0 {
                    break;
                }
            }
        }
        votes_map.insert(delta.to_string(), hits);
        let strong_single = hf_v >= 5 && max_s >= 0.85;
        let rank_score =
            hits as f32 * 10.0 + sum_s + hf_v as f32 * 0.5 + if strong_single { 12.0 } else { 0.0 };
        if rank_score > best_score {
            best_score = rank_score;
            best_offset = delta;
            best_hits = hits;
            best_tested = tested;
            best_hf_v = hf_v;
            best_matches = matches;
        }
        if strong_single || (hits >= 2 && hf_v >= 2) {
            confirmed = true;
            break;
        }
    }

    // Wide-body fallback for strong header/footer candidates (>= 4 votes) when top-40% missed
    // because chapter titles sit lower on artwork/epigraph opening pages.
    if !confirmed && best_hits == 0 {
        if let Some(&(top_d, top_v)) = ranked.iter().find(|&&(_, v)| v >= 4) {
            let wide_rois: &[Roi] = &[(0.0, 0.0, 1.0, 0.85)];
            let mut hits = 0usize;
            let mut tested = 0usize;
            let mut matches = Vec::new();
            for anchor in anchors.iter().take(2) {
                let bp = anchor.book_page.unwrap();
                let p = bp + top_d;
                if p <= toc_end as i32 || p as usize > total_pages {
                    continue;
                }
                tested += 1;
                let (fetched, _) =
                    get_pages_lines(doc, &[p as usize], ocr, false, wide_rois, is_scanned, cache)?;
                let boxes = fetched.get(&(p as usize)).map(Vec::as_slice).unwrap_or(&[]);
                let score = heading_match_score(&anchor.title, boxes, Some(bp), 0.85);
                if score >= 0.55 {
                    hits += 1;
                    matches.push(serde_json::json!({"title": anchor.title, "book_page": bp, "pdf_page": p, "score": (score * 100.0).round() / 100.0}));
                    if (top_v >= 5 && score >= 0.85) || hits >= 2 {
                        break;
                    }
                }
            }
            if hits > 0 {
                votes_map.insert(top_d.to_string(), hits);
                best_offset = top_d;
                best_hits = hits;
                best_tested = tested;
                best_hf_v = top_v;
                best_matches = matches;
            }
        }
    }

    let confidence = classify_offset_confidence(best_hits, best_hf_v);

    Ok(OffsetResult {
        offset: best_offset,
        votes: votes_map,
        matched_anchors: best_matches,
        total_anchors: best_tested.max(best_hits),
        confidence: confidence.to_owned(),
        method: "header_footer_vote".to_owned(),
    })
}

pub fn apply_offset_to_nodes(nodes: &mut [TocNode], offset: i32, total_pages: usize) {
    let max_p = total_pages.max(1) as i32;
    let mut prev_pdf = 1i32;
    for node in nodes.iter_mut() {
        if node.is_absolute {
            if node.pdf_page > 0 {
                prev_pdf = node.pdf_page;
            }
            continue;
        }
        if node.is_roman {
            if node.pdf_page <= 0 {
                node.pdf_page = prev_pdf.clamp(1, max_p);
            }
            continue;
        }
        if let Some(bp) = node.book_page {
            node.pdf_page = bp + offset;
            if node.pdf_page >= 1 && node.pdf_page <= max_p {
                prev_pdf = node.pdf_page;
            }
        }
    }
    compute_page_spans(nodes, total_pages);
}

pub fn resolve_roman_pages(
    nodes: &mut [TocNode],
    roman_anchors: &HashMap<usize, i32>,
    body_offset: i32,
) -> Option<i32> {
    if roman_anchors.is_empty() {
        return None;
    }
    let mut votes: HashMap<i32, usize> = HashMap::new();
    for (&pdf_p, &rom_val) in roman_anchors {
        let start = pdf_p as i32 - rom_val + 1;
        if start >= 1 && start <= body_offset.max(1) {
            *votes.entry(start).or_insert(0) += 1;
        }
    }
    let roman_start = votes
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .map(|(start, _)| start)?;
    let rom_offset = roman_start - 1;
    for node in nodes.iter_mut() {
        if node.is_roman {
            if let Some(bp) = node.book_page {
                node.pdf_page = (bp + rom_offset).max(1);
            }
        }
    }
    Some(roman_start)
}

pub fn verify_toc(nodes: &mut [TocNode], offset_result: &OffsetResult, total_pages: usize) -> VerifyReport {
    let jumps_fixed = normalize_toc_levels(nodes);
    let mut mono_issues = Vec::new();
    let mut oor_issues = Vec::new();
    let mut warnings = Vec::new();

    let mut prev_p = 0i32;
    for (i, n) in nodes.iter().enumerate() {
        if n.pdf_page < 1 || n.pdf_page as usize > total_pages {
            oor_issues.push(serde_json::json!({"index": i, "title": n.title, "pdf_page": n.pdf_page}));
        } else {
            if n.pdf_page < prev_p && !n.is_roman {
                mono_issues.push(serde_json::json!({"index": i, "title": n.title, "prev_pdf_page": prev_p, "pdf_page": n.pdf_page}));
            }
            prev_p = n.pdf_page;
        }
    }

    let sampled = offset_result.total_anchors;
    let matched = offset_result.matched_anchors.len();
    let hit_rate = if sampled > 0 {
        matched as f64 / sampled as f64
    } else {
        0.0
    };

    if !oor_issues.is_empty() {
        warnings.push(format!("发现 {} 条页码越界条目", oor_issues.len()));
    }
    if !mono_issues.is_empty() {
        warnings.push(format!("发现 {} 条页码逆序条目", mono_issues.len()));
    }
    if offset_result.confidence == "low" {
        warnings.push("偏移量验证置信度偏低，请核对预览或开启 --force".to_owned());
    }

    let ok = oor_issues.is_empty() && offset_result.confidence != "low";
    VerifyReport {
        confidence: offset_result.confidence.clone(),
        total_nodes: nodes.len(),
        monotonicity_issues: mono_issues,
        out_of_range_issues: oor_issues,
        level_jumps_fixed: jumps_fixed,
        sampled_anchors: sampled,
        matched_anchors: matched,
        hit_rate,
        warnings,
        ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_score_matches_cjk_and_latin() {
        let boxes = vec![LineBox {
            text: "第1章 电磁波理论基础".into(),
            x: 0.1,
            y: 0.15,
            w: 0.5,
            h: 0.03,
            page: 10,
            confidence: 1.0,
        }];
        let s = heading_match_score("第1章 电磁波理论基础", &boxes, None, 0.40);
        assert!(s >= 0.85, "expected high CJK score, got {s}");

        let eng_boxes = vec![LineBox {
            text: "1 Electromagnetic Wave Theory".into(),
            x: 0.1,
            y: 0.15,
            w: 0.6,
            h: 0.03,
            page: 10,
            confidence: 1.0,
        }];
        let s2 = heading_match_score("1 Electromagnetic Wave Theory", &eng_boxes, None, 0.40);
        assert!(s2 >= 0.85, "expected high English score, got {s2}");
    }

    #[test]
    fn classify_offset_confidence_matches_python_consensus_rule() {
        assert_eq!(classify_offset_confidence(2, 0), "high");
        assert_eq!(classify_offset_confidence(1, 4), "high");
        assert_eq!(classify_offset_confidence(1, 7), "high");
        assert_eq!(classify_offset_confidence(1, 3), "medium");
        assert_eq!(classify_offset_confidence(1, 0), "medium");
        assert_eq!(classify_offset_confidence(0, 7), "low");
    }

    struct EmptyMockOcr;
    impl OcrBackend for EmptyMockOcr {
        fn name(&self) -> &str {
            "mock-ocr"
        }
        fn is_available(&self) -> bool {
            true
        }
        fn ocr_pages(
            &self,
            _doc: &PdfDoc,
            pages: &[usize],
            _rois: &[Roi],
            _fast: bool,
        ) -> Result<HashMap<usize, Vec<LineBox>>, String> {
            Ok(pages.iter().map(|&p| (p, Vec::new())).collect())
        }
    }

    fn build_temp_pdf(page_texts: &[&str]) -> std::path::PathBuf {
        use lopdf::content::{Content, Operation};
        use lopdf::{Dictionary, Document, Object, Stream, StringFormat};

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
        for &text in page_texts {
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(12)]),
                    Operation::new("Td", vec![Object::Integer(72), Object::Integer(720)]),
                    Operation::new(
                        "Tj",
                        vec![Object::String(text.as_bytes().to_vec(), StringFormat::Literal)],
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

        static TEST_PDF_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TEST_PDF_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "pdftools_ov_test_{}_{seq}_{nanos}.pdf",
            std::process::id()
        ));
        doc.save(&path).expect("save temp pdf");
        path
    }

    #[test]
    fn empty_ocr_does_not_poison_cached_native_fallback() {
        // Page 1 has < 15 chars of native text so OCR is attempted, returns empty,
        // and native fallback must survive into subsequent cached reads.
        let path = build_temp_pdf(&["Ch1 12"]);
        let doc = PdfDoc::open(&path).expect("open temp pdf");
        let ocr = EmptyMockOcr;
        let mut cache = PageCache::new();

        let (first, src1) = get_pages_lines(
            &doc,
            &[1],
            Some(&ocr),
            false,
            &[FULL_PAGE_ROI],
            false,
            &mut cache,
        )
        .expect("first call");
        assert!(!first[&1].is_empty(), "expected native fallback boxes");
        assert_eq!(src1, "native");
        assert_eq!(cache.ocr_page_ops, 1, "OCR attempt must be counted");

        let (second, src2) = get_pages_lines(
            &doc,
            &[1],
            Some(&ocr),
            false,
            &[FULL_PAGE_ROI],
            false,
            &mut cache,
        )
        .expect("second cached call");
        assert!(!second[&1].is_empty(), "cached read must keep native fallback");
        assert_eq!(src2, "native");
        assert_eq!(cache.ocr_page_ops, 1, "cached hit must not rerun OCR");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cached_native_pages_report_native_source_even_with_ocr_backend() {
        let path = build_temp_pdf(&["Chapter 1 Introduction to Electromagnetic Waveguides 1"]);
        let doc = PdfDoc::open(&path).expect("open temp pdf");
        let ocr = EmptyMockOcr;
        let mut cache = PageCache::new();

        let (_, src1) = get_pages_lines(
            &doc,
            &[1],
            Some(&ocr),
            false,
            &[FULL_PAGE_ROI],
            false,
            &mut cache,
        )
        .expect("first call");
        assert_eq!(src1, "native");

        let (_, src2) = get_pages_lines(
            &doc,
            &[1],
            Some(&ocr),
            false,
            &[FULL_PAGE_ROI],
            false,
            &mut cache,
        )
        .expect("second cached call");
        assert_eq!(src2, "native", "cached native pages must not report OCR source");

        let _ = std::fs::remove_file(&path);
    }

    struct HybridContMockOcr;
    impl OcrBackend for HybridContMockOcr {
        fn name(&self) -> &str {
            "mock-hybrid-ocr"
        }
        fn is_available(&self) -> bool {
            true
        }
        fn ocr_pages(
            &self,
            _doc: &PdfDoc,
            pages: &[usize],
            _rois: &[Roi],
            _fast: bool,
        ) -> Result<HashMap<usize, Vec<LineBox>>, String> {
            let mut out = HashMap::new();
            for &p in pages {
                if p == 3 {
                    out.insert(
                        p,
                        vec![
                            LineBox {
                                text: "Chapter 3 Experiments .... 10".into(),
                                x: 0.1,
                                y: 0.2,
                                w: 0.8,
                                h: 0.03,
                                page: p,
                                confidence: 0.99,
                            },
                            LineBox {
                                text: "Chapter 4 Conclusion .... 15".into(),
                                x: 0.1,
                                y: 0.28,
                                w: 0.8,
                                h: 0.03,
                                page: p,
                                confidence: 0.99,
                            },
                            LineBox {
                                text: "Chapter 5 References .... 20".into(),
                                x: 0.1,
                                y: 0.36,
                                w: 0.8,
                                h: 0.03,
                                page: p,
                                confidence: 0.99,
                            },
                        ],
                    );
                } else {
                    out.insert(p, Vec::new());
                }
            }
            Ok(out)
        }
    }

    #[test]
    fn hybrid_pdf_includes_image_page_before_native_toc_and_stops_at_blank() {
        // The first native TOC heading is on page 4. Only page 3 has OCR entries.
        let path = build_temp_pdf(&[
            "Book Title Cover Page Example",
            "",
            "",
            "Contents",
            "Chapter 6 This is a long body paragraph explaining the fundamentals of the topic.",
        ]);
        let doc = PdfDoc::open(&path).expect("open temp pdf");
        let mut cache = PageCache::new();
        let det = detect_toc_pages(&doc, false, Some(&HybridContMockOcr), 10, &mut cache)
            .expect("detect hybrid TOC");
        drop(doc);
        let _ = std::fs::remove_file(&path);

        assert!(det.found);
        assert_eq!((det.start_page, det.end_page), (3, 4));
    }

    #[test]
    fn hybrid_pdf_detects_image_toc_continuation_page_within_scan_limit() {
        // Page 1: cover text; Page 2: native text TOC start; Page 3: image-only (empty text)
        // TOC continuation inside scan_limit; Page 4: body text.
        let path = build_temp_pdf(&[
            "Book Title Cover Page Example",
            "Contents",
            "",
            "Chapter 1 This is a long body paragraph explaining the fundamentals of the topic.",
        ]);
        let doc = PdfDoc::open(&path).expect("open temp pdf");
        let ocr = HybridContMockOcr;
        let mut cache = PageCache::new();

        let det = detect_toc_pages(&doc, false, Some(&ocr), 10, &mut cache).expect("detect");
        assert!(det.found, "should detect TOC");
        assert_eq!(det.start_page, 2);
        assert_eq!(
            det.end_page, 3,
            "must include image-only TOC continuation page 3 inside scan_limit"
        );

        let (boxes, src) = get_pages_lines(
            &doc,
            &[2, 3],
            Some(&ocr),
            false,
            &[FULL_PAGE_ROI],
            false,
            &mut cache,
        )
        .expect("extract hybrid toc pages");
        assert_eq!(boxes[&3].len(), 3, "page 3 OCR continuation lines must be extracted");
        assert_eq!(src, "mock-hybrid-ocr");

        let _ = std::fs::remove_file(&path);
    }
}
