use crate::models::{LineBox, TocNode};
use regex::Regex;
use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

fn re_canon_strip() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^a-z0-9\u{4e00}-\u{9fff}]+").unwrap())
}

fn re_roman() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^m{0,4}(cm|cd|d?c{0,3})(xc|xl|l?x{0,3})(ix|iv|v?i{0,3})$").unwrap()
    })
}

pub fn re_dot_leader() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:\s*(?:[…⋯]+|[.．·•・_＿]{2,})\s*|\s*(?:[.．·•・]\s+){2,}[.．·•・]?\s*|\s*[—–\-]{3,}\s*)").unwrap()
    })
}

fn re_year_range() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:19|20)\d{2}\s*[-–—~]\s*(?:(?:19|20)?\d{2})\b").unwrap())
}

fn re_new_heading_prefix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)^(?:",
            r"第[零一二三四五六七八九十百千\d]+[篇卷部章节单元]",
            r"|附录\s*[A-Z\d]?",
            r"|(?:Part|Volume|Book|Chapter|Section|Appendix)\s+[A-Z\dIVX]+\b",
            r"|\d{1,3}(?:\.\d{1,3})+(?:\s|$|[\u{4e00}-\u{9fff}A-Za-z])",
            r"|\d{1,2}-\d{1,3}(?:\s|$|[\u{4e00}-\u{9fff}A-Za-z])",
            r"|[A-Z]\.\d+(?:\.\d+)*(?:\s|$)",
            r"|\d{1,2}\s+[A-Z\u{4e00}-\u{9fff}]",
            r"|[A-Z]\s+[A-Z][a-z]+",
            r"|(?:Preface|Foreword|Bibliography|References|Index|Glossary|前言|序言?|参考文献|索引|后记|致谢)\b",
            r")"
        ))
        .unwrap()
    })
}

fn re_standalone_heading() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:preface|foreword|contents|bibliography|references|index|glossary|acknowledgments?|前言|序言?|目录|目次|参考文献|索引|后记|致谢|附录)$").unwrap()
    })
}

fn re_leading_ocr_i_digit() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[Il](\d)\s+([A-Z\u{4e00}-\u{9fff}])").unwrap())
}

fn re_multi_space() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s{2,}").unwrap())
}

fn re_trailing_page_tail() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(.*?)(?:^|[\s.．·•・…⋯_＿—–\-]+|(?P<cjk>[\u{4e00}-\u{9fff}]))([(（\[【{<《「『〈\-—–]*\s*(?:\d{1,4}|[ivxlcdm]{1,8})\s*[)）\]】}>》」』〉\-—–]*)\s*$").unwrap()
    })
}

const OUTER_DECOR_CHARS: &[char] = &[
    '(', ')', '（', '）', '[', ']', '【', '】', '{', '}', '<', '>', '《', '》', '「', '」', '『',
    '』', '〈', '〉', '·', '•', '・', '.', '．', '…', '⋯', '_', '＿', '—', '–', '-', ':', ',', ';',
    '"', '\'', '“', '”', '‘', '’',
];

const TOC_HEADER_CANON: &[&str] = &[
    "contents",
    "tableofcontents",
    "briefcontents",
    "brieftableofcontents",
    "目录",
    "目次",
    "月录",
    "日录",
];

const NON_TOC_LIST_CANON: &[&str] = &[
    "listoffigures",
    "listoftables",
    "listofsymbols",
    "listofabbreviations",
    "listofillustrations",
    "listofalgorithms",
    "figures",
    "tables",
    "插图目录",
    "附表目录",
    "图目录",
    "表目录",
    "图表目录",
    "符号表",
    "缩略语表",
];

#[inline]
pub fn is_cjk(ch: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&ch)
}

pub fn canonicalize_for_match(text: &str) -> String {
    let norm: String = text.nfkc().collect::<String>().to_lowercase();
    re_canon_strip().replace_all(&norm, "").into_owned()
}

pub fn is_toc_header(text: &str) -> bool {
    let c = canonicalize_for_match(text);
    TOC_HEADER_CANON.contains(&c.as_str())
}

pub fn is_non_toc_list_header(text: &str) -> bool {
    let c = canonicalize_for_match(text);
    NON_TOC_LIST_CANON.contains(&c.as_str())
}

pub fn parse_roman(token: &str, max_value: i32) -> Option<i32> {
    let s = token.trim().to_ascii_lowercase();
    if s.is_empty() || !s.is_ascii() || !re_roman().is_match(&s) {
        return None;
    }
    let mut total = 0i32;
    let mut prev = 0i32;
    for ch in s.chars().rev() {
        let val = match ch {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            'd' => 500,
            'm' => 1000,
            _ => return None,
        };
        if val < prev {
            total -= val;
        } else {
            total += val;
            prev = val;
        }
    }
    if (1..=max_value).contains(&total) {
        Some(total)
    } else {
        None
    }
}

pub fn extract_loose_page_token(text: &str, total_pages: usize) -> Option<(i32, bool)> {
    let t = re_dot_leader().replace_all(text, " ").trim().to_owned();
    if t.is_empty() {
        return None;
    }
    static RE_END_DOT_NUM: OnceLock<Regex> = OnceLock::new();
    let end_dot = RE_END_DOT_NUM.get_or_init(|| Regex::new(r"\d+\.\d+\s*$").unwrap());
    if end_dot.is_match(&t) {
        return None;
    }
    let mut last_tok = t.split_whitespace().last()?.trim_matches(OUTER_DECOR_CHARS).to_owned();
    if last_tok.is_empty() {
        return None;
    }
    let is_digits = last_tok.is_ascii() && last_tok.chars().all(|c| c.is_ascii_digit());
    if !is_digits && parse_roman(&last_tok, 80).is_none() {
        static RE_CJK_TAIL_NUM: OnceLock<Regex> = OnceLock::new();
        let cjk_tail =
            RE_CJK_TAIL_NUM.get_or_init(|| Regex::new(r"[\u{4e00}-\u{9fff}](\d{1,4})$").unwrap());
        let cap = cjk_tail.captures(&last_tok)?;
        last_tok = cap[1].to_owned();
    }
    if last_tok.is_ascii() && last_tok.chars().all(|c| c.is_ascii_digit()) {
        let val = last_tok.parse::<i32>().ok()?;
        let cap = (total_pages as i32 + 50).max(999);
        if (1..=cap).contains(&val) {
            return Some((val, false));
        }
        return None;
    }
    if let Some(rv) = parse_roman(&last_tok, 40) {
        if last_tok.len() == 1 {
            let low = last_tok.to_ascii_lowercase();
            if low != "i" && low != "v" && low != "x" {
                return None;
            }
        }
        return Some((rv, true));
    }
    None
}

#[derive(Debug, Clone)]
pub struct VisualLine {
    pub text: String,
    pub x_left: f32,
    pub x_right: f32,
    pub y_top: f32,
    pub y_bottom: f32,
    pub h: f32,
    pub page: usize,
    pub col_x_min: f32,
    pub col_x_max: f32,
    pub col_idx: usize,
    pub last_gap: f32,
}

fn is_isolated_page_num(text: &str) -> bool {
    let t = text.trim();
    if !t.is_empty() && t.len() <= 4 && t.is_ascii() && t.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    parse_roman(t, 80).is_some() && t.len() <= 8
}

fn is_toc_running_header(text: &str) -> bool {
    static RE_STRIP_NUM: OnceLock<Regex> = OnceLock::new();
    let re = RE_STRIP_NUM.get_or_init(|| Regex::new(r"(?i)\b(?:\d{1,4}|[ivxlcdm]{1,6})\b").unwrap());
    let cleaned = re.replace_all(text, "");
    is_toc_header(&cleaned)
}

fn group_horizontal_rows(boxes: &[LineBox]) -> Vec<Vec<LineBox>> {
    let mut ordered: Vec<LineBox> = boxes.iter().filter(|b| !b.text.trim().is_empty()).cloned().collect();
    ordered.sort_by(|a, b| {
        a.y_center()
            .total_cmp(&b.y_center())
            .then_with(|| a.x.total_cmp(&b.x))
    });

    let mut rows: Vec<Vec<LineBox>> = Vec::new();
    for b in ordered {
        let mut placed = false;
        let start = rows.len().saturating_sub(4);
        for row in rows[start..].iter_mut().rev() {
            let row_yc: f32 = row.iter().map(|r| r.y_center()).sum::<f32>() / row.len() as f32;
            let row_h: f32 = (row.iter().map(|r| r.h).sum::<f32>() / row.len() as f32).max(0.008);
            let tol = (0.55 * b.h.max(0.008).min(row_h)).max(0.007);
            if (b.y_center() - row_yc).abs() <= tol {
                row.push(b.clone());
                placed = true;
                break;
            }
        }
        if !placed {
            rows.push(vec![b]);
        }
    }

    rows.sort_by(|ra, rb| {
        let ya = ra.iter().map(|b| b.y_center()).sum::<f32>() / ra.len() as f32;
        let yb = rb.iter().map(|b| b.y_center()).sum::<f32>() / rb.len() as f32;
        ya.total_cmp(&yb)
    });
    for row in &mut rows {
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    rows
}

pub fn filter_page_noise(boxes: &[LineBox]) -> Vec<LineBox> {
    let non_empty: Vec<LineBox> = boxes.iter().filter(|b| !b.text.trim().is_empty()).cloned().collect();
    let rows = group_horizontal_rows(&non_empty);
    let mut noise_keys: HashSet<(usize, i32, i32, String)> = HashSet::new();

    let key_of = |b: &LineBox| (b.page, (b.x * 10000.0) as i32, (b.y * 10000.0) as i32, b.text.clone());

    let last_idx = rows.len().saturating_sub(1);
    for (idx, row) in rows.iter().enumerate() {
        let min_y = row.iter().map(|b| b.y).fold(f32::INFINITY, f32::min);
        let max_y = row.iter().map(|b| b.y_bottom()).fold(0.0_f32, f32::max);
        let merged = row
            .iter()
            .map(|b| b.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        if is_toc_header(&merged) || ((min_y < 0.18 || max_y > 0.82) && is_toc_running_header(&merged)) {
            for b in row {
                noise_keys.insert(key_of(b));
            }
            continue;
        }
        if idx == 0 && min_y < 0.18 && row.iter().all(|b| is_isolated_page_num(&b.text)) {
            for b in row {
                noise_keys.insert(key_of(b));
            }
            continue;
        }
        if idx == last_idx && max_y > 0.82 && row.iter().all(|b| is_isolated_page_num(&b.text)) {
            for b in row {
                noise_keys.insert(key_of(b));
            }
        }
    }

    non_empty
        .into_iter()
        .filter(|b| {
            if noise_keys.contains(&key_of(b)) {
                return false;
            }
            let t = b.text.trim();
            if b.y < 0.04 || b.y_bottom() > 0.965 {
                return false;
            }
            if (b.y < 0.18 || b.y_bottom() > 0.82) && is_toc_running_header(t) {
                return false;
            }
            !is_toc_header(t)
        })
        .collect()
}

pub fn split_columns(boxes: &[LineBox]) -> Vec<(Vec<LineBox>, f32, f32)> {
    if boxes.is_empty() {
        return Vec::new();
    }
    let body: Vec<&LineBox> = boxes.iter().filter(|b| b.y >= 0.08).collect();
    if body.len() < 4 {
        let xmin = boxes.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
        let xmax = boxes.iter().map(|b| b.x_right()).fold(0.0_f32, f32::max);
        return vec![(boxes.to_vec(), xmin, xmax)];
    }

    let short_page = body.len() < 12;
    let mut best_split: Option<f32> = None;
    let mut best_score = -1.0_f32;

    for step in 44..=56 {
        let mid = step as f32 / 100.0;
        let left: Vec<&LineBox> = body.iter().copied().filter(|b| b.x_right() <= mid).collect();
        let right: Vec<&LineBox> = body.iter().copied().filter(|b| b.x >= mid).collect();
        let crossing = body.iter().filter(|b| b.x < mid && mid < b.x_right()).count();

        let min_side = if short_page { 2 } else { 4 };
        if left.len() < min_side || right.len() < min_side {
            continue;
        }
        if short_page && crossing > 0 {
            continue;
        }
        if crossing as f32 / body.len() as f32 > 0.12 {
            continue;
        }

        let left_page_hits = left
            .iter()
            .filter(|b| b.x_right() >= mid - 0.12 && extract_loose_page_token(&b.text, 9999).is_some())
            .count();
        let right_title_hits = right
            .iter()
            .filter(|b| !is_isolated_page_num(&b.text) && b.text.trim().chars().count() >= 2)
            .count();
        let min_hits = if short_page { 1 } else { 3 };
        if left_page_hits >= min_hits && right_title_hits >= min_hits {
            let min_gap_l = left.iter().map(|b| mid - b.x_right()).fold(f32::INFINITY, f32::min);
            let min_gap_r = right.iter().map(|b| b.x - mid).fold(f32::INFINITY, f32::min);
            if short_page && min_gap_l.min(min_gap_r) < 0.015 {
                continue;
            }
            let gutter_bonus = min_gap_l.min(min_gap_r) * 100.0;
            let center_penalty = (mid - 0.50).abs() * 15.0;
            let score = (left_page_hits + right_title_hits) as f32 + gutter_bonus
                - center_penalty
                - crossing as f32 * 6.0;
            if score > best_score {
                best_score = score;
                best_split = Some(mid);
            }
        }
    }

    let Some(mut split_x) = best_split else {
        let xmin = boxes.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
        let xmax = boxes.iter().map(|b| b.x_right()).fold(0.0_f32, f32::max);
        return vec![(boxes.to_vec(), xmin, xmax)];
    };

    let left_body: Vec<&LineBox> = body
        .iter()
        .copied()
        .filter(|b| (b.x + b.x_right()) * 0.5 < split_x && b.x_right() <= split_x + 0.03)
        .collect();
    let right_body: Vec<&LineBox> = body
        .iter()
        .copied()
        .filter(|b| (b.x + b.x_right()) * 0.5 >= split_x && b.x >= split_x - 0.03)
        .collect();
    if !left_body.is_empty() && !right_body.is_empty() {
        let gl = left_body.iter().map(|b| b.x_right()).fold(0.0_f32, f32::max);
        let gr = right_body.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
        if gr > gl {
            split_x = (gl + gr) * 0.5;
        }
    }

    let left_all: Vec<LineBox> = boxes
        .iter()
        .filter(|b| (b.x + b.x_right()) * 0.5 < split_x)
        .cloned()
        .collect();
    let right_all: Vec<LineBox> = boxes
        .iter()
        .filter(|b| (b.x + b.x_right()) * 0.5 >= split_x)
        .cloned()
        .collect();
    let mut cols = Vec::new();
    for col in [left_all, right_all] {
        if !col.is_empty() {
            let xmin = col.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
            let xmax = col.iter().map(|b| b.x_right()).fold(0.0_f32, f32::max);
            cols.push((col, xmin, xmax));
        }
    }
    cols
}

pub fn assemble_visual_lines(
    col_boxes: &[LineBox],
    col_x_min: f32,
    col_x_max: f32,
    col_idx: usize,
) -> Vec<VisualLine> {
    let rows = group_horizontal_rows(col_boxes);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let parts: Vec<&str> = row
            .iter()
            .map(|b| b.text.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            continue;
        }
        let joined = parts.join(" ");
        let last_box = row.last().unwrap();
        let last_gap = if row.len() >= 2 {
            (last_box.x - row[row.len() - 2].x_right()).max(0.0)
        } else {
            0.0
        };
        let y_top = row.iter().map(|b| b.y).fold(f32::INFINITY, f32::min);
        let y_bottom = row.iter().map(|b| b.y_bottom()).fold(0.0_f32, f32::max);
        out.push(VisualLine {
            text: joined,
            x_left: row[0].x,
            x_right: last_box.x_right(),
            y_top,
            y_bottom,
            h: (y_bottom - y_top).max(0.008),
            page: row[0].page,
            col_x_min,
            col_x_max,
            col_idx,
            last_gap,
        });
    }
    out
}

fn clean_title(title: &str, preserve_word_hyphen: bool) -> String {
    let mut t = re_dot_leader().replace_all(title, " ").into_owned();
    let trim_chars: &[char] = if preserve_word_hyphen && t.ends_with('-') {
        &[
            ' ', '\t', '.', '．', '·', '•', '・', '…', '⋯', '_', '＿', '—', '–', '：', '，', '；',
            ':', ',',
        ]
    } else {
        &[
            ' ', '\t', '.', '．', '·', '•', '・', '…', '⋯', '_', '＿', '—', '–', '-', '：', '，',
            '；', ':', ',',
        ]
    };
    t = t.trim_end_matches(trim_chars).to_owned();
    t = re_multi_space().replace_all(&t, " ").trim().to_owned();
    t = re_leading_ocr_i_digit().replace(&t, "1$1 $2").into_owned();
    t
}

fn extract_trailing_page(vl: &VisualLine) -> (String, Option<i32>, bool, bool, String) {
    let raw = vl.text.trim();
    let col_width = (vl.col_x_max - vl.col_x_min).max(0.15);
    let rel_right = (vl.x_right - vl.col_x_min) / col_width;
    let has_leader = re_dot_leader().is_match(raw);
    let detached_gap = vl.last_gap >= 0.035 * col_width;
    let near_right_margin = rel_right >= 0.72;

    let normalized = re_dot_leader().replace_all(raw, "  ").trim().to_owned();

    static RE_ABS: OnceLock<Regex> = OnceLock::new();
    let re_abs = RE_ABS.get_or_init(|| Regex::new(r"^(.*?)\s+@(\d{1,5})\s*$").unwrap());
    if let Some(cap) = re_abs.captures(&normalized) {
        if let Ok(abs_page) = cap[2].parse::<i32>() {
            if abs_page >= 1 {
                return (clean_title(&cap[1], false), Some(abs_page), true, false, String::new());
            }
        }
        return (clean_title(raw, false), None, false, false, String::new());
    }

    static RE_DOTTED_ID: OnceLock<Regex> = OnceLock::new();
    let re_dotted = RE_DOTTED_ID.get_or_init(|| Regex::new(r"^\d{1,3}(?:\.\d{1,3})+$").unwrap());
    static RE_STRUCT_ID: OnceLock<Regex> = OnceLock::new();
    let re_struct = RE_STRUCT_ID
        .get_or_init(|| Regex::new(r"(?i)^(?:Part|Volume|Book|Chapter|Section|Unit|Appendix)\s+\d{1,4}$").unwrap());
    static RE_MULTI_TAIL: OnceLock<Regex> = OnceLock::new();
    let re_multi_tail = RE_MULTI_TAIL.get_or_init(|| Regex::new(r"\s{2,}\S+\s*$").unwrap());

    let has_explicit_sep = has_leader || detached_gap || re_multi_tail.is_match(&normalized);
    if !has_explicit_sep && (re_dotted.is_match(&normalized) || re_struct.is_match(&normalized)) {
        return (clean_title(raw, false), None, false, false, String::new());
    }

    if let Some(cap) = re_trailing_page_tail().captures(&normalized) {
        let mut head = cap[1].to_owned();
        if let Some(cjk) = cap.name("cjk") {
            head.push_str(cjk.as_str());
        }
        let tail_raw = &cap[3];
        let core_tok = tail_raw.trim_matches(|c| c == ' ' || OUTER_DECOR_CHARS.contains(&c));
        let cand_title = clean_title(&head, false);
        if !core_tok.is_empty() && core_tok.is_ascii() && core_tok.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(page_num) = core_tok.parse::<i32>() {
                if page_num >= 1
                    && (has_explicit_sep || near_right_margin)
                    && !((1900..=2099).contains(&page_num) && !has_explicit_sep)
                {
                    return (cand_title, Some(page_num), false, false, String::new());
                }
            }
        } else if let Some(rom_val) = parse_roman(core_tok, 80) {
            if !cand_title.is_empty()
                && !is_toc_header(&cand_title)
                && (has_explicit_sep || rel_right >= 0.76)
                && (core_tok.chars().all(|c| c.is_ascii_lowercase()) || has_explicit_sep)
            {
                return (
                    cand_title,
                    Some(rom_val),
                    false,
                    true,
                    core_tok.to_ascii_lowercase(),
                );
            }
        }
    }

    (clean_title(raw, false), None, false, false, String::new())
}

fn iter_toc_columns(
    pages_boxes: &BTreeMap<usize, Vec<LineBox>>,
) -> Vec<(usize, Vec<VisualLine>, f32, f32)> {
    let mut out = Vec::new();
    for (&page_num, boxes) in pages_boxes {
        let filtered = filter_page_noise(boxes);
        for (col_idx, (col_boxes, col_x_min, col_x_max)) in split_columns(&filtered).into_iter().enumerate() {
            let vlines = assemble_visual_lines(&col_boxes, col_x_min, col_x_max, col_idx);
            out.push((page_num, vlines, col_x_min, (col_x_max - col_x_min).max(0.15)));
        }
    }
    out
}

pub fn build_compact_toc_lines(pages_boxes: &BTreeMap<usize, Vec<LineBox>>) -> Vec<String> {
    let mut out = Vec::new();
    for (_, vlines, col_x_min, col_width) in iter_toc_columns(pages_boxes) {
        for vl in vlines {
            let mut cleaned = re_dot_leader().replace_all(&vl.text, "  ").trim().to_owned();
            static RE_3SP: OnceLock<Regex> = OnceLock::new();
            cleaned = RE_3SP
                .get_or_init(|| Regex::new(r"\s{3,}").unwrap())
                .replace_all(&cleaned, "  ")
                .into_owned();
            if cleaned.is_empty() || is_toc_header(&cleaned) {
                continue;
            }
            let rel_x = ((vl.x_left - col_x_min) / col_width).max(0.0);
            let bucket = ((rel_x / 0.055) as usize).min(4);
            out.push(format!("{bucket}|{cleaned}"));
        }
    }
    out
}

fn join_wrapped_text(chunks: &[String]) -> String {
    let mut out = String::new();
    let last_idx = chunks.len().saturating_sub(1);
    for (idx, chunk) in chunks.iter().enumerate() {
        let part = clean_title(chunk, idx < last_idx);
        if part.is_empty() {
            continue;
        }
        if out.is_empty() {
            out = part;
            continue;
        }
        let out_last = out.chars().last().unwrap_or(' ');
        let part_first = part.chars().next().unwrap_or(' ');
        if (out_last == '-' && part_first.is_ascii_lowercase())
            || (is_cjk(out_last) && is_cjk(part_first))
        {
            out.push_str(&part);
        } else {
            out.push(' ');
            out.push_str(&part);
        }
    }
    clean_title(&out, false)
}

fn starts_new_heading(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || re_year_range().is_match(t) {
        return false;
    }
    if re_new_heading_prefix().is_match(t) {
        return true;
    }
    let canon = canonicalize_for_match(t);
    static RE_CANON_NEW: OnceLock<Regex> = OnceLock::new();
    RE_CANON_NEW
        .get_or_init(|| Regex::new(r"^(?:part|volume|book|chapter|section|appendix|unit)\d+").unwrap())
        .is_match(&canon)
}

fn is_continuation(prev: &VisualLine, first: &VisualLine, cur: &VisualLine, cur_title: &str) -> bool {
    if cur.page != prev.page || cur.col_idx != prev.col_idx {
        return false;
    }
    if re_standalone_heading().is_match(&clean_title(&first.text, false)) {
        return false;
    }
    if starts_new_heading(cur_title) {
        return false;
    }
    let line_h = prev.h.min(cur.h).max(0.010);
    let gap = cur.y_top - prev.y_bottom;
    if gap < -0.012 || gap > (2.4 * line_h).max(0.028) {
        return false;
    }
    cur.x_left >= first.x_left - 0.025
}

pub fn detect_prefix_level(title: &str, has_parts: bool) -> Option<usize> {
    let t = title.trim();
    if t.is_empty() || re_year_range().is_match(t) {
        return None;
    }
    static RE_CN_PART: OnceLock<Regex> = OnceLock::new();
    static RE_CN_CH: OnceLock<Regex> = OnceLock::new();
    static RE_CN_SEC: OnceLock<Regex> = OnceLock::new();
    static RE_APP_NUM: OnceLock<Regex> = OnceLock::new();
    static RE_APP: OnceLock<Regex> = OnceLock::new();
    static RE_FRONT: OnceLock<Regex> = OnceLock::new();
    static RE_CN_SUB: OnceLock<Regex> = OnceLock::new();
    static RE_CN_SUB2: OnceLock<Regex> = OnceLock::new();
    static RE_PAREN_NUM: OnceLock<Regex> = OnceLock::new();
    static RE_EN_PART: OnceLock<Regex> = OnceLock::new();
    static RE_EN_CH: OnceLock<Regex> = OnceLock::new();
    static RE_EN_SEC: OnceLock<Regex> = OnceLock::new();
    static RE_EN_FRONT: OnceLock<Regex> = OnceLock::new();
    static RE_CANON_PART: OnceLock<Regex> = OnceLock::new();
    static RE_CANON_CH: OnceLock<Regex> = OnceLock::new();
    static RE_CANON_SEC: OnceLock<Regex> = OnceLock::new();
    static RE_DOT: OnceLock<Regex> = OnceLock::new();
    static RE_APP_DOT: OnceLock<Regex> = OnceLock::new();
    static RE_HYP: OnceLock<Regex> = OnceLock::new();
    static RE_SINGLE_CH: OnceLock<Regex> = OnceLock::new();
    static RE_ROM_CH: OnceLock<Regex> = OnceLock::new();
    static RE_LET_CH: OnceLock<Regex> = OnceLock::new();

    if RE_CN_PART.get_or_init(|| Regex::new(r"^第[零一二三四五六七八九十百千\d]+[篇卷部]").unwrap()).is_match(t) {
        return Some(1);
    }
    if RE_CN_CH.get_or_init(|| Regex::new(r"^第[零一二三四五六七八九十百千\d]+章").unwrap()).is_match(t) {
        return Some(if has_parts { 2 } else { 1 });
    }
    if RE_CN_SEC.get_or_init(|| Regex::new(r"^第[零一二三四五六七八九十百千\d]+[节单元]").unwrap()).is_match(t) {
        return Some(if has_parts { 3 } else { 2 });
    }
    if RE_APP_NUM.get_or_init(|| Regex::new(r"(?i)^附录\s*[A-Z\d]+").unwrap()).is_match(t) {
        return Some(if has_parts { 2 } else { 1 });
    }
    if RE_APP.get_or_init(|| Regex::new(r"^附录\b").unwrap()).is_match(t) {
        return Some(1);
    }
    if RE_FRONT.get_or_init(|| Regex::new(r"^(?:前言|序言?|目录|目次|参考文献|索引|后记|致谢|跋)(?:\s|$)").unwrap()).is_match(t) {
        return Some(1);
    }
    if RE_CN_SUB.get_or_init(|| Regex::new(r"^[一二三四五六七八九十]+[、．.]").unwrap()).is_match(t) {
        return Some(if has_parts { 3 } else { 2 });
    }
    if RE_CN_SUB2.get_or_init(|| Regex::new(r"^[（(][一二三四五六七八九十]+[）)]").unwrap()).is_match(t) {
        return Some(if has_parts { 4 } else { 3 });
    }
    if RE_PAREN_NUM.get_or_init(|| Regex::new(r"^[（(]\d+[）)]|^\d+[）)]").unwrap()).is_match(t) {
        return Some(if has_parts { 5 } else { 4 });
    }

    let canon = canonicalize_for_match(t);
    if RE_EN_PART.get_or_init(|| Regex::new(r"(?i)^(?:Part|Volume|Book)\b").unwrap()).is_match(t)
        || RE_CANON_PART.get_or_init(|| Regex::new(r"^(?:part|volume|book)\d+").unwrap()).is_match(&canon)
    {
        return Some(1);
    }
    if RE_EN_CH.get_or_init(|| Regex::new(r"(?i)^(?:Chapter|Appendix)\b").unwrap()).is_match(t)
        || RE_CANON_CH.get_or_init(|| Regex::new(r"^(?:chapter|appendix)\d+").unwrap()).is_match(&canon)
    {
        return Some(if has_parts { 2 } else { 1 });
    }
    if RE_EN_SEC.get_or_init(|| Regex::new(r"(?i)^(?:Section|Unit)\b").unwrap()).is_match(t)
        || RE_CANON_SEC.get_or_init(|| Regex::new(r"^(?:section|unit)\d+").unwrap()).is_match(&canon)
    {
        return Some(if has_parts { 3 } else { 2 });
    }
    if RE_EN_FRONT.get_or_init(|| Regex::new(r"(?i)^(?:Preface|Foreword|Bibliography|References|Index|Glossary|Acknowledgments?)\b").unwrap()).is_match(t) {
        return Some(1);
    }
    if let Some(m) = RE_DOT.get_or_init(|| Regex::new(r"^(\d{1,3}(?:\.\d{1,3})+)(?:\s|$|[\u{4e00}-\u{9fff}A-Za-z])").unwrap()).captures(t) {
        let depth = m[1].matches('.').count() + 1;
        return Some((depth + usize::from(has_parts)).min(5));
    }
    if let Some(m) = RE_APP_DOT.get_or_init(|| Regex::new(r"^[A-Z](\.\d{1,2})+(?:\s|$)").unwrap()).captures(t) {
        let depth = m[0].matches('.').count() + 1;
        return Some((depth + usize::from(has_parts)).min(5));
    }
    if RE_HYP.get_or_init(|| Regex::new(r"^\d{1,2}-\d{1,3}(?:\s|$|[\u{4e00}-\u{9fff}A-Za-z])").unwrap()).is_match(t) {
        return Some(if has_parts { 3 } else { 2 });
    }
    if RE_SINGLE_CH.get_or_init(|| Regex::new(r"^\d{1,2}\s+\S").unwrap()).is_match(t) {
        return Some(if has_parts { 2 } else { 1 });
    }
    if RE_ROM_CH.get_or_init(|| Regex::new(r"^(?:I{2,3}|IV|VI{0,3}|IX|XI{0,2})\s+[A-Z\u{4e00}-\u{9fff}]").unwrap()).is_match(t) {
        return Some(if has_parts { 2 } else { 1 });
    }
    if RE_LET_CH.get_or_init(|| Regex::new(r"^[A-Z]\s+[A-Z\u{4e00}-\u{9fff}]").unwrap()).is_match(t) {
        return Some(if has_parts { 2 } else { 1 });
    }
    None
}

fn cluster_indents(rel_xs: &[f32], tol: f32) -> Vec<f32> {
    if rel_xs.is_empty() {
        return vec![0.0];
    }
    let mut xs = rel_xs.to_vec();
    xs.sort_by(|a, b| a.total_cmp(b));
    let mut clusters: Vec<Vec<f32>> = vec![vec![xs[0]]];
    for x in xs.into_iter().skip(1) {
        let last = clusters.last_mut().unwrap();
        let center = last.iter().sum::<f32>() / last.len() as f32;
        if (x - center).abs() <= tol {
            last.push(x);
        } else {
            clusters.push(vec![x]);
        }
    }
    clusters
        .into_iter()
        .take(5)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect()
}

fn indent_level(rel_x: f32, centers: &[f32]) -> usize {
    centers
        .iter()
        .enumerate()
        .min_by(|a, b| (rel_x - a.1).abs().total_cmp(&(rel_x - b.1).abs()))
        .map(|(idx, _)| idx + 1)
        .unwrap_or(1)
}

fn parse_cn_or_arabic_int(token: &str) -> Option<i32> {
    let s = token.trim();
    if !s.is_empty() && s.len() <= 4 && s.is_ascii() && s.chars().all(|c| c.is_ascii_digit()) {
        return s.parse::<i32>().ok();
    }
    let cn_val = |c: char| -> Option<i32> {
        match c {
            '零' => Some(0),
            '一' => Some(1),
            '二' => Some(2),
            '三' => Some(3),
            '四' => Some(4),
            '五' => Some(5),
            '六' => Some(6),
            '七' => Some(7),
            '八' => Some(8),
            '九' => Some(9),
            _ => None,
        }
    };
    let chars: Vec<char> = s.chars().collect();
    match chars.as_slice() {
        ['十'] => Some(10),
        ['十', b] => cn_val(*b).map(|v| 10 + v),
        [a, '十'] => cn_val(*a).map(|v| v * 10),
        [a, '十', b] => Some(cn_val(*a)? * 10 + cn_val(*b)?),
        [a] => cn_val(*a),
        _ => None,
    }
}

fn extract_section_chain_key(title: &str) -> Option<Vec<i32>> {
    let t = title.trim();
    if t.is_empty() || re_year_range().is_match(t) {
        return None;
    }
    static RE_CN: OnceLock<Regex> = OnceLock::new();
    static RE_EN: OnceLock<Regex> = OnceLock::new();
    static RE_DOT: OnceLock<Regex> = OnceLock::new();
    static RE_HYP: OnceLock<Regex> = OnceLock::new();
    static RE_SINGLE: OnceLock<Regex> = OnceLock::new();

    if let Some(cap) = RE_CN.get_or_init(|| Regex::new(r"^第([零一二三四五六七八九十百千\d]+)章").unwrap()).captures(t) {
        return parse_cn_or_arabic_int(&cap[1]).map(|v| vec![v]);
    }
    if let Some(cap) = RE_EN.get_or_init(|| Regex::new(r"(?i)^Chapter\s+(\d{1,2})\b").unwrap()).captures(t) {
        return cap[1].parse::<i32>().ok().map(|v| vec![v]);
    }
    if let Some(cap) = RE_DOT.get_or_init(|| Regex::new(r"^(\d{1,2}(?:\.\d{1,3})+)(?:\s|$|[\u{4e00}-\u{9fff}A-Za-z])").unwrap()).captures(t) {
        return cap[1].split('.').map(|p| p.parse::<i32>().ok()).collect();
    }
    if let Some(cap) = RE_HYP.get_or_init(|| Regex::new(r"^(\d{1,2})-(\d{1,3})(?:\s|$|[\u{4e00}-\u{9fff}A-Za-z])").unwrap()).captures(t) {
        return Some(vec![cap[1].parse().ok()?, cap[2].parse().ok()?]);
    }
    if let Some(cap) = RE_SINGLE.get_or_init(|| Regex::new(r"^(\d{1,2})\s+[A-Z\u{4e00}-\u{9fff}]").unwrap()).captures(t) {
        return cap[1].parse::<i32>().ok().map(|v| vec![v]);
    }
    None
}

pub fn parse_toc_boxes(pages_boxes: &BTreeMap<usize, Vec<LineBox>>) -> Vec<TocNode> {
    struct RawEntry {
        title: String,
        book_page: i32,
        is_absolute: bool,
        is_roman: bool,
        roman_label: String,
        rel_x: f32,
        source_page: usize,
    }

    let mut raw_entries: Vec<RawEntry> = Vec::new();
    let mut orphans: Vec<(String, Vec<i32>, f32, usize)> = Vec::new();

    let stash_pending = |pending: &[VisualLine], col_x_min: f32, col_width: f32, orphans: &mut Vec<(String, Vec<i32>, f32, usize)>| {
        if pending.is_empty() {
            return;
        }
        let chunks: Vec<String> = pending.iter().map(|p| p.text.clone()).collect();
        let joined = join_wrapped_text(&chunks);
        if let Some(key) = extract_section_chain_key(&joined) {
            let rx = ((pending[0].x_left - col_x_min) / col_width).max(0.0);
            orphans.push((joined, key, rx, pending[0].page));
            if orphans.len() > 4 {
                let drop_n = orphans.len() - 4;
                orphans.drain(0..drop_n);
            }
        }
    };

    for (page_num, vlines, col_x_min, col_width) in iter_toc_columns(pages_boxes) {
        let mut pending: Vec<VisualLine> = Vec::new();
        for vl in vlines {
            let (title, book_page_opt, is_abs, is_roman, roman_label) = extract_trailing_page(&vl);
            if title.is_empty() && book_page_opt.is_none() {
                continue;
            }
            if is_toc_header(&title) {
                continue;
            }
            let Some(book_page) = book_page_opt else {
                if !pending.is_empty() && pending.len() < 3 && is_continuation(pending.last().unwrap(), &pending[0], &vl, &title) {
                    pending.push(vl);
                } else {
                    stash_pending(&pending, col_x_min, col_width, &mut orphans);
                    pending = vec![vl];
                }
                continue;
            };

            let (merged_title, start_x) = if !pending.is_empty() && is_continuation(pending.last().unwrap(), &pending[0], &vl, &title) {
                let mut chunks: Vec<String> = pending.iter().map(|p| p.text.clone()).collect();
                chunks.push(title);
                (join_wrapped_text(&chunks), pending[0].x_left)
            } else {
                stash_pending(&pending, col_x_min, col_width, &mut orphans);
                (title, vl.x_left)
            };
            pending.clear();

            if merged_title.is_empty() {
                continue;
            }

            if !orphans.is_empty() && !is_roman && !is_abs {
                if let Some(cur_key) = extract_section_chain_key(&merged_title) {
                    let prev_bp = raw_entries
                        .iter()
                        .rev()
                        .find(|e| !e.is_roman && !e.is_absolute && e.book_page > 0)
                        .map(|e| e.book_page)
                        .unwrap_or(0);
                    let mut prev_key = raw_entries
                        .iter()
                        .rev()
                        .find_map(|e| extract_section_chain_key(&e.title));
                    for (o_title, o_key, o_rx, o_pg) in orphans.drain(..) {
                        if o_key[0] != cur_key[0] || o_key >= cur_key {
                            continue;
                        }
                        if prev_key.as_ref().is_some_and(|pk| o_key <= *pk) {
                            continue;
                        }
                        let inferred_bp = if prev_bp == 0 && o_key[0] == 1 {
                            if book_page >= 1 { 1 } else { book_page }
                        } else if book_page <= prev_bp + 1 {
                            book_page
                        } else {
                            book_page - 1
                        };
                        raw_entries.push(RawEntry {
                            title: o_title,
                            book_page: inferred_bp,
                            is_absolute: false,
                            is_roman: false,
                            roman_label: String::new(),
                            rel_x: o_rx,
                            source_page: o_pg,
                        });
                        prev_key = Some(o_key);
                    }
                } else {
                    orphans.clear();
                }
            }

            let rel_x = ((start_x - col_x_min) / col_width).max(0.0);
            raw_entries.push(RawEntry {
                title: merged_title,
                book_page,
                is_absolute: is_abs,
                is_roman,
                roman_label,
                rel_x,
                source_page: page_num,
            });
        }
        stash_pending(&pending, col_x_min, col_width, &mut orphans);
    }

    if raw_entries.is_empty() {
        return Vec::new();
    }

    static RE_HAS_PART: OnceLock<Regex> = OnceLock::new();
    let re_part = RE_HAS_PART
        .get_or_init(|| Regex::new(r"(?i)^(?:第[零一二三四五六七八九十百千\d]+[篇卷部]|Part\s+[IVX\d]+\b)").unwrap());
    let has_parts = raw_entries.iter().any(|e| re_part.is_match(&e.title));
    let has_standalone_app = raw_entries.iter().any(|e| e.title.trim() == "附录");

    let rel_xs: Vec<f32> = raw_entries.iter().map(|e| e.rel_x).collect();
    let centers = cluster_indents(&rel_xs, 0.032);

    static RE_APP_NUM: OnceLock<Regex> = OnceLock::new();
    let re_app_num = RE_APP_NUM.get_or_init(|| Regex::new(r"(?i)^附录\s*[A-Z\d]+").unwrap());

    let mut nodes: Vec<TocNode> = raw_entries
        .into_iter()
        .map(|e| {
            let mut lvl = detect_prefix_level(&e.title, has_parts).unwrap_or_else(|| indent_level(e.rel_x, &centers));
            if has_standalone_app && re_app_num.is_match(&e.title) {
                lvl = if has_parts { 3 } else { 2 };
            }
            TocNode {
                level: lvl.clamp(1, 6),
                title: e.title,
                book_page: Some(e.book_page),
                pdf_page: if e.is_absolute && e.book_page >= 1 { e.book_page } else { 0 },
                pdf_end: 0,
                is_absolute: e.is_absolute,
                is_roman: e.is_roman,
                roman_label: e.roman_label,
                source_page: e.source_page,
            }
        })
        .collect();

    normalize_toc_levels(&mut nodes);
    nodes
}

pub fn normalize_toc_levels(nodes: &mut [TocNode]) -> usize {
    let mut fixes = 0usize;
    let mut prev_level = 0usize;
    for node in nodes.iter_mut() {
        let mut lvl = node.level.clamp(1, 6);
        if prev_level == 0 {
            if lvl != 1 {
                lvl = 1;
                fixes += 1;
            }
        } else if lvl > prev_level + 1 {
            lvl = prev_level + 1;
            fixes += 1;
        }
        node.level = lvl;
        prev_level = lvl;
    }
    fixes
}

pub fn compute_page_spans(nodes: &mut [TocNode], total_pages: usize) {
    let max_p = total_pages.max(1) as i32;
    let n = nodes.len();
    for i in 0..n {
        let start = nodes[i].pdf_page.clamp(1, max_p);
        let cur_lvl = nodes[i].level;
        let mut end = max_p;
        for next in nodes.iter().skip(i + 1) {
            if next.level <= cur_lvl && next.pdf_page >= start {
                end = (next.pdf_page - 1).max(start);
                break;
            }
        }
        nodes[i].pdf_end = end.min(max_p);
    }
}

pub fn valid_monotonic_indices(nodes: &[TocNode], total_pages: usize) -> HashSet<usize> {
    let mut idxs = Vec::new();
    let mut vals = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        if n.is_roman || n.is_absolute {
            continue;
        }
        if let Some(bp) = n.book_page {
            if bp >= 1 && (bp as usize) <= total_pages {
                idxs.push(i);
                vals.push(bp);
            }
        }
    }
    if vals.is_empty() {
        return HashSet::new();
    }

    // Longest non-decreasing subsequence via patience sorting
    let mut tails: Vec<i32> = Vec::new();
    let mut tail_pos: Vec<usize> = Vec::new();
    let mut parent: Vec<Option<usize>> = vec![None; vals.len()];

    for (pos, &v) in vals.iter().enumerate() {
        let ins = tails.partition_point(|&t| t <= v);
        if ins > 0 {
            parent[pos] = Some(tail_pos[ins - 1]);
        }
        if ins == tails.len() {
            tails.push(v);
            tail_pos.push(pos);
        } else {
            tails[ins] = v;
            tail_pos[ins] = pos;
        }
    }

    let mut kept = HashSet::new();
    let mut cur = tail_pos.last().copied();
    while let Some(pos) = cur {
        kept.insert(idxs[pos]);
        cur = parent[pos];
    }
    kept
}

/// Format TOC nodes into editable indented text (`@N` for absolute PDF pages, Roman numerals for front matter).
pub fn format_toc_text(nodes: &[TocNode], use_pdf_pages: bool) -> String {
    let mut out = String::new();
    for node in nodes {
        let indent = "  ".repeat(node.level.saturating_sub(1));
        let page_str = if (use_pdf_pages || node.is_absolute) && node.pdf_page >= 1 {
            format!("@{}", node.pdf_page)
        } else if node.is_roman && !node.roman_label.is_empty() {
            node.roman_label.clone()
        } else if let Some(bp) = node.book_page {
            bp.to_string()
        } else if node.pdf_page >= 1 {
            format!("@{}", node.pdf_page)
        } else {
            "1".to_owned()
        };
        out.push_str(&format!("{indent}{} {page_str}\n", node.title));
    }
    out
}

/// Parse user-authored/edited TOC text into `TocNode`s.
///
/// Supports both:
/// - Tab-separated `level\ttitle\tpage` (accepts `1` or `H1`, and `14`, `@14`, `P.14`, or Roman `iv`)
/// - Indented text (`  1.1 Overview ... 5`, `    1.1.1 Detail @18`, `Preface iv`)
pub fn parse_toc_text(toc_text: &str) -> Result<Vec<TocNode>, String> {
    static RE_NUM_TAIL: OnceLock<Regex> = OnceLock::new();
    static RE_ROM_TAIL: OnceLock<Regex> = OnceLock::new();
    static RE_DOT_LEADERS: OnceLock<Regex> = OnceLock::new();
    static RE_HAS_PART_TXT: OnceLock<Regex> = OnceLock::new();

    let re_num =
        RE_NUM_TAIL.get_or_init(|| Regex::new(r"^(.*?)\s+(@?|[Pp]\.?)(\d{1,5})\s*$").unwrap());
    let re_rom = RE_ROM_TAIL
        .get_or_init(|| Regex::new(r"(?i)^(.*?)\s+([ivxlcdm]{1,8})\s*$").unwrap());
    let re_dots = RE_DOT_LEADERS.get_or_init(|| Regex::new(r"[\.·…•\-_]{2,}").unwrap());
    let re_part = RE_HAS_PART_TXT.get_or_init(|| {
        Regex::new(r"(?i)^(?:第[零一二三四五六七八九十百千\d]+[篇卷部]|Part\s+[IVX\d]+\b)").unwrap()
    });

    enum RawLine<'a> {
        Tab {
            line_no: usize,
            level: usize,
            title: String,
            page_token: &'a str,
        },
        Indented {
            line_no: usize,
            indent: usize,
            text: &'a str,
        },
    }

    let mut parsed_lines = Vec::new();
    let mut indent_set = std::collections::BTreeSet::new();

    for (idx, raw) in toc_text.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = raw.trim();
        if stripped.is_empty() || stripped.starts_with('#') {
            continue;
        }
        let tab_parts: Vec<&str> = raw.trim_end().split('\t').collect();
        if tab_parts.len() >= 3 {
            let lvl_s = tab_parts[0].trim().trim_start_matches(['H', 'h']);
            if let Ok(lvl) = lvl_s.parse::<usize>() {
                let title = tab_parts[1..tab_parts.len() - 1]
                    .join(" ")
                    .trim()
                    .to_owned();
                let page_token = tab_parts[tab_parts.len() - 1].trim();
                parsed_lines.push(RawLine::Tab {
                    line_no,
                    level: lvl.clamp(1, 6),
                    title,
                    page_token,
                });
                continue;
            }
        }
        let mut indent = 0usize;
        for ch in raw.chars() {
            match ch {
                ' ' => indent += 1,
                '\t' => indent += 4,
                _ => break,
            }
        }
        indent_set.insert(indent);
        parsed_lines.push(RawLine::Indented {
            line_no,
            indent,
            text: stripped,
        });
    }

    if parsed_lines.is_empty() {
        return Ok(Vec::new());
    }

    let indent_tiers: Vec<usize> = indent_set.into_iter().collect();
    let has_explicit_indent = indent_tiers.len() > 1;
    let has_parts = parsed_lines.iter().any(|l| match l {
        RawLine::Tab { title, .. } => re_part.is_match(title),
        RawLine::Indented { text, .. } => re_part.is_match(text),
    });

    let parse_page_tok = |tok: &str| -> Result<(i32, bool, bool, String), String> {
        let t = tok.trim();
        if let Some(rest) = t.strip_prefix('@') {
            let v = rest
                .parse::<i32>()
                .map_err(|_| format!("无效绝对页码: {tok}"))?;
            return Ok((v, true, false, String::new()));
        }
        if let Some(rest) = t
            .strip_prefix("P.")
            .or_else(|| t.strip_prefix("p."))
            .or_else(|| t.strip_prefix('P'))
            .or_else(|| t.strip_prefix('p'))
        {
            if let Ok(v) = rest.trim().parse::<i32>() {
                return Ok((v, true, false, String::new()));
            }
        }
        if let Ok(v) = t.parse::<i32>() {
            return Ok((v, false, false, String::new()));
        }
        if let Some(rv) = parse_roman(t, 200) {
            return Ok((rv, false, true, t.to_ascii_lowercase()));
        }
        Err(format!("无效页码标记: {tok}"))
    };

    let mut nodes = Vec::new();
    for item in parsed_lines {
        match item {
            RawLine::Tab {
                line_no,
                level,
                title,
                page_token,
            } => {
                let cleaned = clean_title(&title, false);
                if cleaned.is_empty() {
                    return Err(format!("第 {line_no} 行无效目录（标题为空）: {title}"));
                }
                let (pg, is_abs, is_roman, roman_label) = parse_page_tok(page_token)
                    .map_err(|e| format!("第 {line_no} 行{e}"))?;
                if is_abs && pg < 1 {
                    return Err(format!(
                        "第 {line_no} 行无效绝对页码 '{page_token}'（绝对页码必须 >= 1）"
                    ));
                }
                nodes.push(TocNode {
                    level,
                    title: cleaned,
                    book_page: Some(pg),
                    pdf_page: if is_abs { pg } else { 0 },
                    pdf_end: 0,
                    is_absolute: is_abs,
                    is_roman,
                    roman_label,
                    source_page: 0,
                });
            }
            RawLine::Indented {
                line_no,
                indent,
                text,
            } => {
                let normalized = re_dots.replace_all(text, " ");
                let normalized = normalized.trim();
                let (raw_title, page_val, is_abs, is_roman, roman_label) =
                    if let Some(caps) = re_num.captures(normalized) {
                        let raw_t = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                        let prefix = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                        let num_s = caps.get(3).map(|m| m.as_str()).unwrap_or("0");
                        let v = num_s
                            .parse::<i32>()
                            .map_err(|_| format!("第 {line_no} 行无效页码: {text}"))?;
                        let abs = !prefix.is_empty();
                        if abs && v < 1 {
                            return Err(format!(
                                "第 {line_no} 行无效绝对页码 '{prefix}{num_s}'（绝对页码必须 >= 1）: {text}"
                            ));
                        }
                        (raw_t, v, abs, false, String::new())
                    } else if let Some(caps) = re_rom.captures(normalized) {
                        let raw_t = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                        let rom_s = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                        let rv = parse_roman(rom_s, 200)
                            .ok_or_else(|| format!("第 {line_no} 行无效目录（缺少有效页码）: {text}"))?;
                        (raw_t, rv, false, true, rom_s.to_ascii_lowercase())
                    } else {
                        return Err(format!("第 {line_no} 行无效目录（缺少页码）: {text}"));
                    };

                let title = clean_title(raw_title, false);
                if title.is_empty() {
                    return Err(format!("第 {line_no} 行无效目录（标题为空）: {text}"));
                }
                let level = if has_explicit_indent {
                    indent_tiers
                        .iter()
                        .position(|&t| t == indent)
                        .map(|idx| idx + 1)
                        .unwrap_or(1)
                } else {
                    detect_prefix_level(&title, has_parts).unwrap_or(1)
                };
                nodes.push(TocNode {
                    level: level.clamp(1, 6),
                    title,
                    book_page: Some(page_val),
                    pdf_page: if is_abs { page_val } else { 0 },
                    pdf_end: 0,
                    is_absolute: is_abs,
                    is_roman,
                    roman_label,
                    source_page: 0,
                });
            }
        }
    }

    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roman_and_header_matching() {
        assert_eq!(parse_roman("iv", 80), Some(4));
        assert_eq!(parse_roman("xiv", 80), Some(14));
        assert_eq!(parse_roman("abc", 80), None);
        assert!(is_toc_header("C O N T E N T S"));
        assert!(is_toc_header("目   录"));
        assert!(is_non_toc_list_header("List of Figures"));
    }

    #[test]
    fn parse_simple_toc_and_reject_year_range() {
        let mut pages = BTreeMap::new();
        pages.insert(
            5,
            vec![
                LineBox { text: "Contents".into(), x: 0.4, y: 0.1, w: 0.2, h: 0.03, page: 5, confidence: 1.0 },
                LineBox { text: "1 Introduction".into(), x: 0.1, y: 0.2, w: 0.4, h: 0.02, page: 5, confidence: 1.0 },
                LineBox { text: "1".into(), x: 0.85, y: 0.2, w: 0.03, h: 0.02, page: 5, confidence: 1.0 },
                LineBox { text: "1.1 Overview ... 5".into(), x: 0.14, y: 0.25, w: 0.74, h: 0.02, page: 5, confidence: 1.0 },
                LineBox { text: "2.1.2 2020-2025 Roadmap ... 20".into(), x: 0.18, y: 0.30, w: 0.70, h: 0.02, page: 5, confidence: 1.0 },
            ],
        );
        let nodes = parse_toc_boxes(&pages);
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].level, 1);
        assert_eq!(nodes[0].book_page, Some(1));
        assert_eq!(nodes[1].level, 2);
        assert_eq!(nodes[1].book_page, Some(5));
        assert_eq!(nodes[2].level, 3);
        assert_eq!(nodes[2].book_page, Some(20));
        assert_eq!(detect_prefix_level("2020-2025 Plan", false), None);
    }

    #[test]
    fn clean_title_strips_trailing_ocr_punctuation() {
        assert_eq!(clean_title("第1章 数学预备知识，", false), "第1章 数学预备知识");
        assert_eq!(clean_title("0.2.2 将二进制转化为十进制：", false), "0.2.2 将二进制转化为十进制");
        assert_eq!(clean_title("信号与系统：第二版", false), "信号与系统：第二版");
    }

    #[test]
    fn monotonic_lis_filters_spike() {
        let mk = |bp| TocNode {
            level: 1,
            title: "x".into(),
            book_page: Some(bp),
            ..Default::default()
        };
        let nodes = vec![mk(1), mk(10), mk(430), mk(20), mk(30)];
        let valid = valid_monotonic_indices(&nodes, 100);
        assert!(valid.contains(&0));
        assert!(valid.contains(&1));
        assert!(!valid.contains(&2));
        assert!(valid.contains(&3));
        assert!(valid.contains(&4));
    }

    #[test]
    fn parse_and_format_toc_text_both_formats() {
        let indented = "\
# Comment line
Preface iv
第1章 引言 1
  1.1 背景 ... 3
    1.1.1 动机 @18
";
        let nodes = parse_toc_text(indented).unwrap();
        assert_eq!(nodes.len(), 4);
        assert!(nodes[0].is_roman);
        assert_eq!(nodes[0].roman_label, "iv");
        assert_eq!(nodes[1].level, 1);
        assert_eq!(nodes[1].book_page, Some(1));
        assert_eq!(nodes[2].level, 2);
        assert_eq!(nodes[2].book_page, Some(3));
        assert_eq!(nodes[3].level, 3);
        assert!(nodes[3].is_absolute);
        assert_eq!(nodes[3].pdf_page, 18);

        let formatted = format_toc_text(&nodes, false);
        assert!(formatted.contains("Preface iv"));
        assert!(formatted.contains("    1.1.1 动机 @18"));

        let tabbed = "1\t第1章 引言\t13\nH2\t1.1 背景\tP.15\n";
        let tnodes = parse_toc_text(tabbed).unwrap();
        assert_eq!(tnodes.len(), 2);
        assert_eq!(tnodes[0].level, 1);
        assert_eq!(tnodes[0].book_page, Some(13));
        assert_eq!(tnodes[1].level, 2);
        assert!(tnodes[1].is_absolute);
        assert_eq!(tnodes[1].pdf_page, 15);
    }

    #[test]
    fn parse_toc_text_rejects_invalid_zero_absolute_page_in_both_formats() {
        let err_indented = parse_toc_text("First @0\nSecond @7\n").unwrap_err();
        assert!(err_indented.contains("第 1 行"), "err: {err_indented}");

        let err_tab = parse_toc_text("1\tFirst\t@0\n1\tSecond\t@7\n").unwrap_err();
        assert!(err_tab.contains("第 1 行"), "err: {err_tab}");
    }
}
