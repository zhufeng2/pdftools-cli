use crate::models::{
    AuditPdfReport, InspectInfo, LineBox, Roi, SplitChapterFile, SplitReport, TocNode, WriteInfo,
    FULL_PAGE_ROI,
};
use crate::pdf_lazy::{trim_to_last_eof, LazyPdf};
use crate::toc_parser::{compute_page_spans, normalize_toc_levels};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use fast_image_resize::images::{TypedImage, TypedImageRef};
use fast_image_resize::pixels::{U8x3, U8};
use fast_image_resize::{FilterType as FirFilterType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GrayImage, ImageFormat, RgbImage};
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const PAGE_IMAGE_CACHE_CAP: usize = 16;
const RAW_JPEG_PASSTHROUGH_MAX_SIDE: u32 = 3400;
const RAW_JPEG_PASSTHROUGH_MAX_BYTES: usize = 2_500_000;

/// Normalize CNKI-style `xref <first> <count>` (space after `xref` instead of newline)
/// in-place so byte offsets remain completely unchanged for `lopdf::Document::load_mem`.
fn normalize_xref_header_inplace(buf: &mut [u8]) {
    let Some(sxref_pos) = buf.windows(9).rposition(|w| w == b"startxref") else {
        return;
    };
    let tail = &buf[sxref_pos + 9..];
    let num_str: String = tail
        .iter()
        .skip_while(|&&b| b.is_ascii_whitespace())
        .take_while(|&&b| b.is_ascii_digit())
        .map(|&b| b as char)
        .collect();
    let Ok(off) = num_str.parse::<usize>() else {
        return;
    };
    let hdr_off = buf.windows(5).position(|w| w == b"%PDF-").unwrap_or(0);
    let Some(abs) = hdr_off.checked_add(off) else {
        return;
    };
    let Some(end) = abs.checked_add(5) else {
        return;
    };
    if end <= buf.len() && &buf[abs..abs + 4] == b"xref" && buf[abs + 4] == b' ' {
        buf[abs + 4] = b'\n';
    }
}

/// Resilient `lopdf::Document` loader that tolerates trailing bytes appended after `%%EOF`
/// (such as CNKI dissertation XML footers), `xref 0 N` single-line headers, and
/// empty-user-password DRM encryption.
pub fn load_pdf_resilient(path: &Path) -> Result<Document, String> {
    let decrypt_if_needed = |mut doc: Document| -> Result<Document, String> {
        if doc.is_encrypted() {
            doc.decrypt("").map_err(|e| {
                format!(
                    "PDF 已加密且无法以空密码解密 ({}): {e}",
                    path.display()
                )
            })?;
        }
        Ok(doc)
    };

    match Document::load(path) {
        Ok(doc) => decrypt_if_needed(doc),
        Err(first_err) => {
            let bytes = fs::read(path)
                .map_err(|e| format!("打开 PDF 失败 ({}): {e}", path.display()))?;
            let mut repaired = match trim_to_last_eof(&bytes) {
                Some(trimmed) => trimmed.to_vec(),
                None => bytes,
            };
            normalize_xref_header_inplace(&mut repaired);
            match Document::load_mem(&repaired) {
                Ok(doc) => decrypt_if_needed(doc),
                Err(_) => Err(format!("打开 PDF 失败 ({}): {first_err}", path.display())),
            }
        }
    }
}

enum PdfBackend {
    Lazy(Box<LazyPdf>),
    Eager(Box<Document>, BTreeMap<u32, ObjectId>, HashMap<ObjectId, usize>),
}

/// High-performance read-only PDF handle.
///
/// Uses `LazyPdf` (random-access xref + on-demand object/page-tree loading) as the primary
/// backend and transparently falls back to `load_pdf_resilient` (`lopdf::Document`) for
/// encrypted or structurally exotic PDFs. Also maintains a bounded 16-page decoded image cache
/// and (on Windows/macOS) a lazy OS-native PDF rasterizer fallback (`Windows.Data.Pdf` / `CoreGraphics`).
pub struct PdfDoc {
    path: PathBuf,
    backend: PdfBackend,
    /// `(page_num, rendered_max_side, image)` where `rendered_max_side == 0` denotes native full-res XObject.
    image_cache: Mutex<VecDeque<(usize, u32, Arc<DynamicImage>)>>,
    #[cfg(target_os = "windows")]
    win_renderer: crate::win_pdf_render::WinPdfRenderer,
    #[cfg(target_os = "macos")]
    mac_renderer: crate::macos_pdf_render::MacPdfRenderer,
}

impl PdfDoc {
    pub fn open(path: &Path) -> Result<Self, String> {
        let backend = match LazyPdf::open(path) {
            Ok(lazy) if lazy.total_pages() > 0 => PdfBackend::Lazy(Box::new(lazy)),
            _ => {
                let doc = load_pdf_resilient(path)?;
                let pages = doc.get_pages();
                let id_to_num: HashMap<ObjectId, usize> =
                    pages.iter().map(|(&num, &id)| (id, num as usize)).collect();
                PdfBackend::Eager(Box::new(doc), pages, id_to_num)
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            backend,
            image_cache: Mutex::new(VecDeque::with_capacity(PAGE_IMAGE_CACHE_CAP)),
            #[cfg(target_os = "windows")]
            win_renderer: crate::win_pdf_render::WinPdfRenderer::new(path.to_path_buf()),
            #[cfg(target_os = "macos")]
            mac_renderer: crate::macos_pdf_render::MacPdfRenderer::new(path.to_path_buf()),
        })
    }

    pub fn from_document(doc: Document, path: PathBuf) -> Self {
        let pages = doc.get_pages();
        let id_to_num: HashMap<ObjectId, usize> =
            pages.iter().map(|(&num, &id)| (id, num as usize)).collect();
        Self {
            #[cfg(target_os = "windows")]
            win_renderer: crate::win_pdf_render::WinPdfRenderer::new(path.clone()),
            #[cfg(target_os = "macos")]
            mac_renderer: crate::macos_pdf_render::MacPdfRenderer::new(path.clone()),
            path,
            backend: PdfBackend::Eager(Box::new(doc), pages, id_to_num),
            image_cache: Mutex::new(VecDeque::with_capacity(PAGE_IMAGE_CACHE_CAP)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn total_pages(&self) -> usize {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.total_pages(),
            PdfBackend::Eager(_, pages, _) => pages.len(),
        }
    }

    pub fn trailer(&self) -> &Dictionary {
        match &self.backend {
            PdfBackend::Lazy(lazy) => &lazy.trailer,
            PdfBackend::Eager(doc, _, _) => &doc.trailer,
        }
    }

    pub fn get_object(&self, id: ObjectId) -> Option<Object> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.get_object(id),
            PdfBackend::Eager(doc, _, _) => doc.get_object(id).ok().cloned(),
        }
    }

    pub fn deref_object(&self, obj: &Object) -> Option<Object> {
        match obj {
            Object::Reference(id) => self.get_object(*id),
            other => Some(other.clone()),
        }
    }

    pub fn get_dictionary(&self, id: ObjectId) -> Option<Dictionary> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.get_dictionary(id),
            PdfBackend::Eager(doc, _, _) => doc.get_dictionary(id).ok().cloned(),
        }
    }

    pub fn catalog(&self) -> Option<Dictionary> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.catalog(),
            PdfBackend::Eager(doc, _, _) => doc.catalog().ok().cloned(),
        }
    }

    pub fn get_page_id(&self, page_num_1based: usize) -> Option<ObjectId> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.get_page_id(page_num_1based),
            PdfBackend::Eager(_, pages, _) => pages.get(&(page_num_1based as u32)).copied(),
        }
    }

    pub fn page_num_for_id(&self, page_id: ObjectId) -> Option<usize> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.page_num_for_id(page_id),
            PdfBackend::Eager(_, _, id_to_num) => id_to_num.get(&page_id).copied(),
        }
    }

    pub fn page_dict_val(&self, page_id: ObjectId, key: &[u8]) -> Option<Object> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.page_dict_val(page_id, key),
            PdfBackend::Eager(doc, _, _) => page_dict_val_eager(doc, page_id, key).cloned(),
        }
    }

    pub fn get_page_content(&self, page_id: ObjectId) -> Option<Vec<u8>> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.get_page_content(page_id),
            PdfBackend::Eager(doc, _, _) => doc.get_page_content(page_id).ok(),
        }
    }

    pub fn get_page_resources(&self, page_id: ObjectId) -> Option<Dictionary> {
        let res = self.page_dict_val(page_id, b"Resources")?;
        match self.deref_object(&res)? {
            Object::Dictionary(d) => Some(d),
            _ => None,
        }
    }

    pub fn get_page_fonts(&self, page_id: ObjectId) -> Vec<(Vec<u8>, Dictionary)> {
        match &self.backend {
            PdfBackend::Lazy(lazy) => lazy.get_page_fonts(page_id),
            PdfBackend::Eager(doc, _, _) => doc
                .get_page_fonts(page_id)
                .ok()
                .map(|m| m.into_iter().map(|(k, v)| (k, v.clone())).collect())
                .unwrap_or_default(),
        }
    }

    /// Zero-decode full-page JPEG passthrough for clean single-image `DCTDecode` scanned pages
    /// (`rot == 0`, reasonable dimensions & byte size, non-CMYK, non-inverted, full-page coverage,
    /// and no visible native text).
    pub fn try_get_raw_full_page_jpeg(&self, page_num: usize) -> Option<(Vec<u8>, u32, u32)> {
        let page_id = self.get_page_id(page_num)?;
        let (_, rot) = page_box_and_rotation_pdfdoc(self, page_id);
        if rot != 0 {
            return None;
        }
        let (stream, w, h) = inspect_full_page_image_xobject(self, page_num)?;
        if w < 300 || h < 300 || w.max(h) > RAW_JPEG_PASSTHROUGH_MAX_SIDE {
            return None;
        }
        if stream.content.len() > RAW_JPEG_PASSTHROUGH_MAX_BYTES || stream.content.len() < 128 {
            return None;
        }
        let filters = stream_filters(&stream.dict);
        if filters.len() != 1 || filters[0] != "DCTDecode" {
            return None;
        }
        // Skip CMYK/Indexed/custom-Decode JPEGs so OCR never receives inverted colors
        if stream.dict.has(b"Decode") {
            return None;
        }
        if let Ok(cs_obj) = stream.dict.get(b"ColorSpace") {
            if let Some(cs_resolved) = self.deref_object(cs_obj) {
                match cs_resolved {
                    Object::Name(ref n) if n == b"DeviceCMYK" => return None,
                    Object::Array(ref arr) => {
                        if let Some(Object::Name(first)) = arr.first() {
                            if first == b"Indexed" || first == b"DeviceCMYK" {
                                return None;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Some((stream.content, w, h))
    }

    /// Render a 1-based page into a cached `Arc<DynamicImage>` at `target_max_side` (when OS rasterizing).
    ///
    /// Fast path extracts full-page embedded image XObjects (including Form-XObject-wrapped
    /// images). On Windows, falls back to built-in `Windows.Data.Pdf` multi-worker pool at
    /// `target_max_side` for vector/corrupted-CMap pages, Type3 bitmap fonts, JBIG2/JPX, or tiled scans.
    pub fn render_page_image_cached_sized(
        &self,
        page_num: usize,
        target_max_side: u32,
    ) -> Result<Arc<DynamicImage>, String> {
        let req_side = target_max_side.clamp(640, 2400);
        if let Ok(mut cache) = self.image_cache.lock() {
            if let Some(pos) = cache.iter().position(|(p, cached_side, _)| {
                *p == page_num && (*cached_side == 0 || *cached_side >= req_side)
            }) {
                let entry = cache.remove(pos).unwrap();
                let img = Arc::clone(&entry.2);
                cache.push_back(entry);
                return Ok(img);
            }
        }

        let (img, cached_side) = render_page_image_pdfdoc_sized(self, page_num, req_side)?;
        let arc = Arc::new(img);
        if let Ok(mut cache) = self.image_cache.lock() {
            if let Some(pos) = cache.iter().position(|(p, _, _)| *p == page_num) {
                cache.remove(pos);
            }
            if cache.len() >= PAGE_IMAGE_CACHE_CAP {
                cache.pop_front();
            }
            cache.push_back((page_num, cached_side, Arc::clone(&arc)));
        }
        Ok(arc)
    }

    pub fn render_page_image_cached(&self, page_num: usize) -> Result<Arc<DynamicImage>, String> {
        self.render_page_image_cached_sized(page_num, 1400)
    }

    /// Direct ROI rasterization fast-path for non-XObject pages (vector/Type3) on Windows & macOS:
    /// when the page is not cached and has no usable direct XObject image, renders ONLY the
    /// requested normalized ROI via OS-native `Windows.Data.Pdf` / `CoreGraphics` at `target_max_side`.
    pub fn try_render_page_roi_direct(
        &self,
        page_num: usize,
        roi: Roi,
        target_max_side: u32,
    ) -> Option<Result<DynamicImage, String>> {
        if roi == FULL_PAGE_ROI {
            return None;
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            if self.path.as_os_str().is_empty() || !self.path.is_file() {
                return None;
            }
            // If already cached at sufficient resolution, let caller crop from RAM cache
            if let Ok(cache) = self.image_cache.lock() {
                if cache
                    .iter()
                    .any(|(p, s, _)| *p == page_num && (*s == 0 || *s >= target_max_side))
                {
                    return None;
                }
            }
            // Only bypass full-page path when the page has no direct full-page image XObject
            if page_has_direct_full_image_xobject(self, page_num) {
                return None;
            }
            #[cfg(target_os = "windows")]
            return Some(self.win_renderer.render_page_roi(
                page_num,
                Some(roi),
                target_max_side.clamp(480, 1600),
            ));
            #[cfg(target_os = "macos")]
            return Some(self.mac_renderer.render_page_roi(
                page_num,
                Some(roi),
                target_max_side.clamp(480, 1600),
            ));
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let _ = (page_num, roi, target_max_side);
            None
        }
    }
}

#[cfg(target_os = "windows")]
fn try_decode_windows_cp(bytes: &[u8], codepage: u32) -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }
    const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;
    let len = i32::try_from(bytes.len()).ok()?;
    if len <= 0 {
        return None;
    }
    // SAFETY: MultiByteToWideChar reads `bytes[..len]` and writes to our owned `Vec<u16>`.
    let needed = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    let s = String::from_utf16(&wide).ok()?;
    let has_cjk = s.chars().any(|c| {
        let cp = c as u32;
        (0x3000..=0x303F).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0x4E00..=0x9FFF).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
            || (0xFF00..=0xFFEF).contains(&cp)
    });
    if has_cjk && !s.contains('\u{FFFD}') && count_illegal_control_chars(&s) == 0 {
        Some(s)
    } else {
        None
    }
}

fn pdf_doc_encoding_char(b: u8) -> char {
    match b {
        0x80 => '\u{2022}', // • bullet
        0x81 => '\u{2020}', // † dagger
        0x82 => '\u{2021}', // ‡ double dagger
        0x83 => '\u{2026}', // … ellipsis
        0x84 => '\u{2014}', // — em dash
        0x85 => '\u{2013}', // – en dash
        0x86 => '\u{0192}', // ƒ florin
        0x87 => '\u{2044}', // ⁄ fraction slash
        0x88 => '\u{2039}', // ‹ single left-pointing angle quote
        0x89 => '\u{203A}', // › single right-pointing angle quote
        0x8A => '\u{2212}', // − minus sign
        0x8B => '\u{2030}', // ‰ per mille
        0x8C => '\u{201E}', // „ double low-9 quote
        0x8D => '\u{201C}', // “ left double quote
        0x8E => '\u{201D}', // ” right double quote
        0x8F => '\u{2018}', // ‘ left single quote
        0x90 => '\u{2019}', // ’ right single quote
        0x91 => '\u{201A}', // ‚ single low-9 quote
        0x92 => '\u{2122}', // ™ trade mark
        0x93 => '\u{FB01}', // ﬁ ligature fi
        0x94 => '\u{FB02}', // ﬂ ligature fl
        0x95 => '\u{0141}', // Ł
        0x96 => '\u{0152}', // Œ
        0x97 => '\u{0160}', // Š
        0x98 => '\u{0178}', // Ÿ
        0x99 => '\u{017D}', // Ž
        0x9A => '\u{0131}', // ı
        0x9B => '\u{0142}', // ł
        0x9C => '\u{0153}', // œ
        0x9D => '\u{0161}', // š
        0x9E => '\u{017E}', // ž
        0x9F => '\u{FFFD}', // undefined
        0xA0 => '\u{20AC}', // € Euro sign
        _ => b as char,
    }
}

fn decode_pdf_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    #[cfg(target_os = "windows")]
    if bytes.iter().any(|&b| b >= 0x80) {
        if let Some(s) = try_decode_windows_cp(bytes, 54936)
            .or_else(|| try_decode_windows_cp(bytes, 936))
        {
            return s;
        }
    }
    bytes.iter().map(|&b| pdf_doc_encoding_char(b)).collect()
}

fn encode_utf16be_with_bom(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(&[0xFE, 0xFF]);
    for code_unit in text.encode_utf16() {
        out.extend_from_slice(&code_unit.to_be_bytes());
    }
    out
}

pub fn count_illegal_control_chars(text: &str) -> usize {
    text.chars()
        .filter(|&ch| {
            let cp = ch as u32;
            (cp < 0x20 && !matches!(ch, '\t' | '\n' | '\r' | '\x0c')) || (0x7F..=0x9F).contains(&cp)
        })
        .count()
}

pub fn is_corrupted_text_layer(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let ctrl_cnt = count_illegal_control_chars(text);
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let n = compact.chars().count();
    if n < 10 {
        return ctrl_cnt >= 2;
    }
    if ctrl_cnt >= 4 && (ctrl_cnt as f32 / n as f32) >= 0.012 {
        return true;
    }
    let mut pua_or_repl = 0usize;
    let mut invis_cnt = 0usize;
    let mut garble_cnt = 0usize;
    let mut cjk_cnt = 0usize;
    let mut latin1_supp = 0usize;
    let mut latin1_punct = 0usize;
    let mut latin1_upper_diac = 0usize;
    let mut latin1_lower_diac = 0usize;
    let mut latin1_run_len = 0usize;
    let mut latin1_runs = 0usize;
    for ch in compact.chars() {
        let cp = ch as u32;
        if (0x00A1..=0x00FF).contains(&cp) {
            latin1_supp += 1;
            latin1_run_len += 1;
            if latin1_run_len == 2 {
                latin1_runs += 1;
            }
            if (0x00A1..=0x00BF).contains(&cp) || cp == 0x00D7 || cp == 0x00F7 {
                latin1_punct += 1;
            } else if (0x00C0..=0x00DF).contains(&cp) {
                latin1_upper_diac += 1;
            } else {
                latin1_lower_diac += 1;
            }
        } else {
            latin1_run_len = 0;
        }
        if (0x3400..=0x4DBF).contains(&cp)
            || (0x4E00..=0x9FFF).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
        {
            cjk_cnt += 1;
        }
        if (0xE000..=0xF8FF).contains(&cp) || (0xF0000..=0x10FFFF).contains(&cp) || cp == 0xFFFD {
            pua_or_repl += 1;
            garble_cnt += 1;
            continue;
        }
        if (0x200B..=0x200F).contains(&cp)
            || (0x202A..=0x202E).contains(&cp)
            || (0x2060..=0x206F).contains(&cp)
            || cp == 0xFEFF
        {
            invis_cnt += 1;
            continue;
        }
        if (0x20..=0x7E).contains(&cp)
            || (0x3000..=0x303F).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0x4E00..=0x9FFF).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
            || (0xFF00..=0xFFEF).contains(&cp)
            || (0x00C0..=0x024F).contains(&cp)
            || (0x0370..=0x04FF).contains(&cp)
            || (0xFB00..=0xFB06).contains(&cp)
            || (0x2000..=0x23FF).contains(&cp)
            || (0x25A0..=0x27BF).contains(&cp)
            || (0x1D400..=0x1D7FF).contains(&cp)
        {
            continue;
        }
        if !ch.is_alphanumeric() {
            garble_cnt += 1;
        }
    }
    if (pua_or_repl >= 2 && (pua_or_repl as f32 / n as f32) >= 0.03)
        || (n < 30 && pua_or_repl >= 1)
    {
        return true;
    }
    // Detect GBK/Big5 bytes mistakenly decoded as Latin-1 (e.g. "µÚÒ»ÕÂ À´×ÔÖÐÎÄ")
    if cjk_cnt == 0
        && latin1_supp >= 6
        && (latin1_supp as f32 / n as f32) >= 0.15
        && (latin1_punct >= 2
            || latin1_runs >= 2
            || (latin1_upper_diac >= 3 && latin1_lower_diac >= 2))
    {
        return true;
    }
    if invis_cnt >= 10 && (invis_cnt as f32 / n as f32) >= 0.05 {
        return true;
    }
    if garble_cnt >= 10 && (garble_cnt as f32 / n as f32) >= 0.18 {
        return true;
    }
    if n >= 24 {
        let ascii_sym = compact
            .chars()
            .filter(|&ch| {
                let cp = ch as u32;
                (0x21..=0x7E).contains(&cp)
                    && !ch.is_ascii_alphanumeric()
                    && !".,;:!?()-/'\"•·".contains(ch)
            })
            .count();
        let alnum_or_cjk = compact
            .chars()
            .filter(|&ch| ch.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(&ch))
            .count();
        let min_sym = if n >= 60 { 15 } else { 8 };
        if ascii_sym >= min_sym
            && (ascii_sym as f32 / n as f32) >= 0.30
            && (alnum_or_cjk as f32 / n as f32) < 0.45
        {
            return true;
        }
    }
    false
}

fn page_dict_val_eager<'a>(doc: &'a Document, page_id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut cur_id = Some(page_id);
    for _ in 0..8 {
        let id = cur_id?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(obj) = dict.get(key) {
            return Some(obj);
        }
        cur_id = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
    }
    None
}

fn obj_to_f32(obj: &Object) -> Option<f32> {
    match obj {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(f) => Some(*f),
        _ => None,
    }
}

fn page_box_and_rotation_pdfdoc(doc: &PdfDoc, page_id: ObjectId) -> ((f32, f32, f32, f32), i32) {
    let box_obj = doc
        .page_dict_val(page_id, b"CropBox")
        .or_else(|| doc.page_dict_val(page_id, b"MediaBox"));
    let rect = box_obj
        .and_then(|o| doc.deref_object(&o))
        .and_then(|o| match o {
            Object::Array(arr) if arr.len() >= 4 => Some(arr),
            _ => None,
        })
        .map(|arr| {
            let x0 = obj_to_f32(&arr[0]).unwrap_or(0.0);
            let y0 = obj_to_f32(&arr[1]).unwrap_or(0.0);
            let x1 = obj_to_f32(&arr[2]).unwrap_or(612.0);
            let y1 = obj_to_f32(&arr[3]).unwrap_or(792.0);
            (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
        })
        .unwrap_or((0.0, 0.0, 612.0, 792.0));

    let rot = doc
        .page_dict_val(page_id, b"Rotate")
        .and_then(|o| doc.deref_object(&o))
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360) as i32;
    (rect, rot)
}

#[derive(Clone, Copy)]
struct Matrix([f32; 6]);

impl Matrix {
    fn identity() -> Self {
        Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }

    fn mul(&self, other: &Self) -> Self {
        let a = self.0;
        let b = other.0;
        Self([
            a[0] * b[0] + a[1] * b[2],
            a[0] * b[1] + a[1] * b[3],
            a[2] * b[0] + a[3] * b[2],
            a[2] * b[1] + a[3] * b[3],
            a[4] * b[0] + a[5] * b[2] + b[4],
            a[4] * b[1] + a[5] * b[3] + b[5],
        ])
    }

    fn transform(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.0[0] * x + self.0[2] * y + self.0[4],
            self.0[1] * x + self.0[3] * y + self.0[5],
        )
    }
}

struct FontMetrics {
    is_cid: bool,
    first_char: u32,
    widths: Vec<f32>,
    cid_widths: HashMap<u32, f32>,
    cid_ranges: Vec<(u32, u32, f32)>,
    default_width: f32,
    scale: f32,
    has_explicit_widths: bool,
}

impl Default for FontMetrics {
    fn default() -> Self {
        Self {
            is_cid: false,
            first_char: 0,
            widths: Vec::new(),
            cid_widths: HashMap::new(),
            cid_ranges: Vec::new(),
            default_width: 500.0,
            scale: 1.0,
            has_explicit_widths: false,
        }
    }
}

impl FontMetrics {
    fn from_font_dict(doc: &PdfDoc, dict: &Dictionary) -> Self {
        let subtype = dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            .unwrap_or(b"");

        if subtype == b"Type0" {
            let mut m = Self {
                is_cid: true,
                default_width: 1000.0,
                ..Default::default()
            };
            if let Ok(desc_obj) = dict.get(b"DescendantFonts") {
                if let Some(Object::Array(arr)) = doc.deref_object(desc_obj) {
                    if let Some(first) = arr.first() {
                        if let Some(Object::Dictionary(cid_dict)) = doc.deref_object(first) {
                            if let Ok(dw) = cid_dict.get(b"DW") {
                                if let Some(v) = obj_to_f32(dw) {
                                    if v > 0.0 {
                                        m.default_width = v;
                                    }
                                }
                            }
                            if let Ok(w_obj) = cid_dict.get(b"W") {
                                if let Some(Object::Array(w_arr)) = doc.deref_object(w_obj) {
                                    parse_cid_w_array(doc, &w_arr, &mut m);
                                    m.has_explicit_widths = true;
                                }
                            }
                        }
                    }
                }
            }
            return m;
        }

        let mut m = Self::default();
        if subtype == b"Type3" {
            if let Ok(fm_obj) = dict.get(b"FontMatrix") {
                if let Some(Object::Array(arr)) = doc.deref_object(fm_obj) {
                    if let Some(a) = arr.first().and_then(obj_to_f32) {
                        if a.is_finite() && a.abs() > 1e-6 {
                            m.scale = a.abs() * 1000.0;
                        }
                    }
                }
            }
        }

        if let Ok(fd_obj) = dict.get(b"FontDescriptor") {
            if let Some(Object::Dictionary(fd)) = doc.deref_object(fd_obj) {
                if let Ok(mw) = fd.get(b"MissingWidth") {
                    if let Some(v) = obj_to_f32(mw) {
                        if v > 0.0 {
                            m.default_width = v;
                        }
                    }
                }
            }
        }

        if let Ok(fc) = dict.get(b"FirstChar").and_then(Object::as_i64) {
            if fc >= 0 {
                m.first_char = fc as u32;
            }
        }
        if let Ok(w_obj) = dict.get(b"Widths") {
            if let Some(Object::Array(arr)) = doc.deref_object(w_obj) {
                m.widths = arr
                    .iter()
                    .map(|o| obj_to_f32(o).unwrap_or(m.default_width))
                    .collect();
                if !m.widths.is_empty() {
                    m.has_explicit_widths = true;
                }
            }
        }
        m
    }

    fn cid_width(&self, cid: u32) -> f32 {
        if let Some(&w) = self.cid_widths.get(&cid) {
            return w;
        }
        for &(lo, hi, w) in &self.cid_ranges {
            if cid >= lo && cid <= hi {
                return w;
            }
        }
        self.default_width
    }

    fn simple_width(&self, code: u8) -> f32 {
        let c = code as u32;
        if c >= self.first_char {
            let idx = (c - self.first_char) as usize;
            if let Some(&w) = self.widths.get(idx) {
                if w.is_finite() && w >= 0.0 {
                    return w;
                }
            }
        }
        self.default_width
    }

    /// Compute horizontal advance in unscaled text space (per ISO 32000-1 §9.4.4).
    fn string_advance_text_space(
        &self,
        raw_bytes: &[u8],
        decoded: &str,
        font_size: f32,
        tc: f32,
        tw: f32,
        th: f32,
    ) -> f32 {
        if self.has_explicit_widths {
            let mut total = 0.0_f32;
            if self.is_cid {
                let mut i = 0usize;
                while i < raw_bytes.len() {
                    let cid = if i + 1 < raw_bytes.len() {
                        let v = ((raw_bytes[i] as u32) << 8) | (raw_bytes[i + 1] as u32);
                        i += 2;
                        v
                    } else {
                        let v = raw_bytes[i] as u32;
                        i += 1;
                        v
                    };
                    let w0 = self.cid_width(cid) * self.scale;
                    total += ((w0 / 1000.0) * font_size + tc) * th;
                }
            } else {
                for &b in raw_bytes {
                    let w0 = self.simple_width(b) * self.scale;
                    let word_sp = if b == 0x20 { tw } else { 0.0 };
                    total += ((w0 / 1000.0) * font_size + tc + word_sp) * th;
                }
            }
            return total;
        }
        estimate_string_advance_fallback(decoded, font_size, tc, tw, th)
    }
}

fn parse_cid_w_array(doc: &PdfDoc, arr: &[Object], m: &mut FontMetrics) {
    let mut i = 0usize;
    while i + 1 < arr.len() {
        let Some(c_first) = arr[i].as_i64().ok().filter(|&v| v >= 0).map(|v| v as u32) else {
            i += 1;
            continue;
        };
        let next = doc.deref_object(&arr[i + 1]);
        match next {
            Some(Object::Array(w_list)) => {
                for (k, wo) in w_list.iter().enumerate() {
                    if let Some(w) = obj_to_f32(wo) {
                        m.cid_widths.insert(c_first + k as u32, w);
                    }
                }
                i += 2;
            }
            Some(Object::Integer(c_last)) if c_last >= c_first as i64 && i + 2 < arr.len() => {
                if let Some(w) = obj_to_f32(&arr[i + 2]) {
                    m.cid_ranges.push((c_first, c_last as u32, w));
                }
                i += 3;
            }
            _ => {
                i += 1;
            }
        }
    }
}

fn estimate_char_width_em(ch: char) -> f32 {
    match ch {
        ' ' => 278.0,
        'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '`' => 278.0,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '/' => 333.0,
        'm' | 'w' | 'M' | 'W' => 833.0,
        'A'..='Z' => 667.0,
        '0'..='9' => 556.0,
        c if c.is_ascii() => 520.0,
        _ => 950.0,
    }
}

fn estimate_string_advance_fallback(
    decoded: &str,
    font_size: f32,
    tc: f32,
    tw: f32,
    th: f32,
) -> f32 {
    let mut total = 0.0_f32;
    for ch in decoded.chars() {
        let w0 = estimate_char_width_em(ch);
        let word_sp = if ch == ' ' { tw } else { 0.0 };
        total += ((w0 / 1000.0) * font_size + tc + word_sp) * th;
    }
    total
}

fn is_unmapped_type3_font(fdict: &Dictionary) -> bool {
    let is_type3 = fdict
        .get(b"Subtype")
        .ok()
        .and_then(|o| o.as_name().ok())
        .is_some_and(|n| n == b"Type3");
    if !is_type3 {
        return false;
    }
    if fdict.has(b"ToUnicode") {
        return false;
    }
    let has_std_named_enc = fdict
        .get(b"Encoding")
        .ok()
        .and_then(|o| o.as_name().ok())
        .is_some_and(|n| {
            matches!(
                n,
                b"WinAnsiEncoding" | b"MacRomanEncoding" | b"StandardEncoding" | b"PDFDocEncoding"
            )
        });
    !has_std_named_enc
}

fn decode_text_operand(
    encoding: Option<&lopdf::Encoding<'_>>,
    is_unmapped_type3: bool,
    bytes: &[u8],
) -> String {
    if is_unmapped_type3 {
        return "\u{FFFD}".repeat(bytes.len());
    }
    if let Some(enc) = encoding {
        if let Ok(s) = Document::decode_text(enc, bytes) {
            return s;
        }
    }
    decode_pdf_string(bytes)
}

/// Normalize a PDF text span into CropBox-relative `[0, 1]` coordinates.
/// Drops spans lying completely outside CropBox and guards against NaN / `min > max` clamp panics.
fn build_normalized_span(
    text: &str,
    tx: f32,
    ty: f32,
    fs: f32,
    actual_w: Option<f32>,
    crop: (f32, f32, f32, f32),
    page_num: usize,
) -> Option<LineBox> {
    let clean = text.trim();
    if clean.is_empty() || !tx.is_finite() || !ty.is_finite() || !fs.is_finite() {
        return None;
    }
    let (bx0, by0, bx1, by1) = crop;
    let pw = (bx1 - bx0).max(1.0);
    let ph = (by1 - by0).max(1.0);

    let est_h = fs.abs().max(6.0);
    let fallback_w: f32 = clean
        .chars()
        .map(|c| estimate_char_width_em(c) / 1000.0 * est_h)
        .sum();
    let est_w = actual_w
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(fallback_w);

    let y_top_pdf = ty + est_h * 0.85;
    let y_bot_pdf = ty - est_h * 0.15;

    // Drop bleed/margin text spans lying completely outside the visible CropBox
    if tx + est_w < bx0 - 2.0 || tx > bx1 + 2.0 || y_top_pdf < by0 - 2.0 || y_bot_pdf > by1 + 2.0 {
        return None;
    }

    let x_norm = ((tx - bx0) / pw).clamp(0.0, 1.0);
    let y_norm = ((by1 - y_top_pdf) / ph).clamp(0.0, 1.0);
    let w_norm = (est_w / pw).clamp(0.0, 1.0).min(1.0 - x_norm).max(0.0);
    let h_norm = (est_h / ph).clamp(0.004, 1.0).min(1.0 - y_norm).max(0.0);

    Some(LineBox {
        text: clean.to_owned(),
        x: x_norm,
        y: y_norm,
        w: w_norm,
        h: h_norm,
        page: page_num,
        confidence: 1.0,
    })
}

fn fonts_from_resources(doc: &PdfDoc, resources: &Dictionary) -> Vec<(Vec<u8>, Dictionary)> {
    let Ok(font_obj) = resources.get(b"Font") else {
        return Vec::new();
    };
    let Some(Object::Dictionary(font_dict)) = doc.deref_object(font_obj) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(font_dict.len());
    for (name, val) in font_dict.iter() {
        if let Some(Object::Dictionary(d)) = doc.deref_object(val) {
            out.push((name.clone(), d));
        }
    }
    out
}

#[derive(Debug, Clone)]
struct RawSpan {
    lb: LineBox,
    leading_ws: u8,
    trailing_ws: u8,
    font_size_pt: f32,
}

#[inline]
fn count_leading_ws(s: &str) -> u8 {
    s.chars()
        .take_while(|c| c.is_whitespace())
        .count()
        .min(255) as u8
}

#[inline]
fn count_trailing_ws(s: &str) -> u8 {
    s.chars()
        .rev()
        .take_while(|c| c.is_whitespace())
        .count()
        .min(255) as u8
}

#[inline]
fn is_cjk_ideograph(ch: char) -> bool {
    let cp = ch as u32;
    (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0x9FFF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
}

/// Merge adjacent same-baseline horizontal spans into clean visual phrases/tokens while
/// keeping wide horizontal gaps (`>= 0.035 * page_w`, e.g. columns or right-aligned page numbers)
/// in separate `LineBox`es. Mirrors `core/pdf_engine.py:197-247`.
fn merge_same_line_raw_spans(
    mut spans: Vec<RawSpan>,
    page_w: f32,
    page_h: f32,
) -> Vec<LineBox> {
    if spans.is_empty() {
        return Vec::new();
    }
    let pw = page_w.max(1.0);
    let ph = page_h.max(1.0);

    spans.sort_by(|a, b| {
        a.lb.y_center()
            .total_cmp(&b.lb.y_center())
            .then_with(|| a.lb.x.total_cmp(&b.lb.x))
    });

    // 1. Group spans sharing the same baseline (y_center within 0.5 * min_h)
    let mut rows: Vec<(f32, f32, Vec<RawSpan>)> = Vec::new(); // (sum_yc, sum_h, items)
    for sp in spans {
        let sp_yc = sp.lb.y_center();
        let sp_h = sp.lb.h.max(0.004);
        let mut placed = false;
        let start = rows.len().saturating_sub(4);
        for (sum_yc, sum_h, row) in rows[start..].iter_mut().rev() {
            let n = row.len() as f32;
            let row_yc = *sum_yc / n;
            let row_h = (*sum_h / n).max(0.004);
            let min_h = sp_h.min(row_h);
            if (sp_yc - row_yc).abs() <= 0.35 * min_h {
                *sum_yc += sp_yc;
                *sum_h += sp_h;
                row.push(sp.clone());
                placed = true;
                break;
            }
        }
        if !placed {
            rows.push((sp_yc, sp_h, vec![sp]));
        }
    }

    let mut out = Vec::with_capacity(rows.len());

    // 2. Within each row, sort left-to-right, split at wide gaps (>= 0.035), and merge glyphs/words
    for (_, _, mut row) in rows {
        row.sort_by(|a, b| {
            a.lb.x
                .total_cmp(&b.lb.x)
                .then_with(|| a.lb.y.total_cmp(&b.lb.y))
        });

        let mut groups: Vec<Vec<RawSpan>> = Vec::new();
        let mut cur_grp: Vec<RawSpan> = Vec::new();
        let mut grp_max_x1 = 0.0_f32;
        let mut prev_fs_pt = 10.0_f32;

        for sp in row {
            let sp_fs_pt = if sp.font_size_pt > 0.0 {
                sp.font_size_pt
            } else {
                (sp.lb.h * ph).max(6.0)
            };
            if cur_grp.is_empty() {
                grp_max_x1 = sp.lb.x_right();
                prev_fs_pt = sp_fs_pt;
                cur_grp.push(sp);
            } else {
                let gap_norm = sp.lb.x - grp_max_x1;
                let gap_pt = gap_norm * pw;
                let ref_fs = prev_fs_pt.min(sp_fs_pt).max(6.0);
                // Split on wide page-relative gaps (>= 0.035 * page_w) OR wide column/tab gaps
                // (>= 1.45 * font_size) so two-column TOC gutters never merge across columns.
                if gap_norm >= 0.035 || gap_pt >= ref_fs * 1.45 {
                    groups.push(std::mem::take(&mut cur_grp));
                    grp_max_x1 = sp.lb.x_right();
                    prev_fs_pt = sp_fs_pt;
                    cur_grp.push(sp);
                } else {
                    grp_max_x1 = grp_max_x1.max(sp.lb.x_right());
                    prev_fs_pt = sp_fs_pt;
                    cur_grp.push(sp);
                }
            }
        }
        if !cur_grp.is_empty() {
            groups.push(cur_grp);
        }

        for grp in groups {
            if grp.len() == 1 {
                out.push(grp.into_iter().next().unwrap().lb);
                continue;
            }

            let mut merged_text = String::new();
            let mut prev_x1 = 0.0_f32;
            let mut prev_size_pt = 0.0_f32;
            let mut prev_trailing_ws = 0u8;

            let mut x0 = f32::INFINITY;
            let mut y0 = f32::INFINITY;
            let mut x1 = 0.0_f32;
            let mut y1 = 0.0_f32;
            let page = grp[0].lb.page;

            for sp in &grp {
                let cur_size_pt = if sp.font_size_pt > 0.0 {
                    sp.font_size_pt
                } else {
                    (sp.lb.h * ph).max(6.0)
                };
                if !merged_text.is_empty() {
                    let prev_last = merged_text.chars().last();
                    let cur_first = sp.lb.text.chars().next();
                    let already_ws = prev_last.is_some_and(char::is_whitespace)
                        || cur_first.is_some_and(char::is_whitespace);
                    if !already_ws {
                        let gap_pt = (sp.lb.x - prev_x1) * pw;
                        let ref_size_pt = prev_size_pt.min(cur_size_pt).max(6.0);
                        let both_cjk = prev_last.is_some_and(is_cjk_ideograph)
                            && cur_first.is_some_and(is_cjk_ideograph);
                        let tight_digit_dot = (prev_last == Some('.')
                            && cur_first.is_some_and(|c| c.is_ascii_digit()))
                            || (prev_last.is_some_and(|c| c.is_ascii_digit())
                                && cur_first == Some('.'));
                        let ratio = if both_cjk {
                            0.45
                        } else if tight_digit_dot {
                            0.28
                        } else {
                            0.18
                        };
                        let space_thresh_pt = (ref_size_pt * ratio).max(1.2);
                        let ws_count = prev_trailing_ws.saturating_add(sp.leading_ws);
                        if ws_count >= 2 || (!both_cjk && gap_pt >= ref_size_pt * 0.85) {
                            merged_text.push_str("  ");
                        } else if ws_count >= 1 || gap_pt >= space_thresh_pt {
                            merged_text.push(' ');
                        }
                    }
                }
                merged_text.push_str(&sp.lb.text);
                prev_x1 = prev_x1.max(sp.lb.x_right());
                prev_size_pt = cur_size_pt;
                prev_trailing_ws = sp.trailing_ws;

                x0 = x0.min(sp.lb.x);
                y0 = y0.min(sp.lb.y);
                x1 = x1.max(sp.lb.x_right());
                y1 = y1.max(sp.lb.y_bottom());
            }

            let text = merged_text.trim().to_owned();
            if !text.is_empty() {
                let xc = x0.clamp(0.0, 1.0);
                let yc = y0.clamp(0.0, 1.0);
                out.push(LineBox {
                    text,
                    x: xc,
                    y: yc,
                    w: (x1 - x0).max(0.0).min(1.0 - xc),
                    h: (y1 - y0).max(0.0).min(1.0 - yc),
                    page,
                    confidence: 1.0,
                });
            }
        }
    }

    out.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    out
}

#[cfg(test)]
fn merge_same_line_boxes(boxes: Vec<LineBox>, page_w: f32, page_h: f32) -> Vec<LineBox> {
    let ph = page_h.max(1.0);
    let spans = boxes
        .into_iter()
        .map(|lb| {
            let fs = (lb.h * ph).max(6.0);
            RawSpan {
                lb,
                leading_ws: 0,
                trailing_ws: 0,
                font_size_pt: fs,
            }
        })
        .collect();
    merge_same_line_raw_spans(spans, page_w, page_h)
}

#[allow(clippy::too_many_arguments)]
fn extract_stream_boxes_recursive(
    doc: &PdfDoc,
    content_bytes: &[u8],
    resources: Option<&Dictionary>,
    initial_ctm: Matrix,
    crop: (f32, f32, f32, f32),
    page_num: usize,
    depth: usize,
    visited_forms: &mut HashSet<ObjectId>,
    spans: &mut Vec<RawSpan>,
) {
    if depth > 6 {
        return;
    }
    let Ok(content) = Content::decode(content_bytes) else {
        return;
    };
    let (bx0, _by0, bx1, _by1) = crop;
    let pw = (bx1 - bx0).max(1.0);

    let fonts_vec = resources
        .map(|r| fonts_from_resources(doc, r))
        .unwrap_or_default();

    // Build a tiny per-stream Document holding ONLY font dicts + their /ToUnicode streams
    // so we reuse lopdf's full ToUnicodeCMap + standard encoding tables with zero overhead.
    let mut mini_doc = Document::new();
    let mut font_mini_ids: Vec<(Vec<u8>, ObjectId)> = Vec::with_capacity(fonts_vec.len());
    let mut metrics_map: BTreeMap<Vec<u8>, FontMetrics> = BTreeMap::new();
    let mut unmapped_type3: HashSet<Vec<u8>> = HashSet::new();

    for (name, fdict) in fonts_vec {
        if is_unmapped_type3_font(&fdict) {
            unmapped_type3.insert(name.clone());
        }
        metrics_map.insert(name.clone(), FontMetrics::from_font_dict(doc, &fdict));
        if let Ok(Object::Reference(tu_id)) = fdict.get(b"ToUnicode") {
            if !mini_doc.objects.contains_key(tu_id) {
                if let Some(tu_obj) = doc.get_object(*tu_id) {
                    mini_doc.objects.insert(*tu_id, tu_obj);
                }
            }
        }
        let fid = mini_doc.add_object(Object::Dictionary(fdict));
        font_mini_ids.push((name, fid));
    }

    let encodings: BTreeMap<Vec<u8>, lopdf::Encoding<'_>> = font_mini_ids
        .iter()
        .filter_map(|(name, fid)| {
            let d = mini_doc.get_dictionary(*fid).ok()?;
            d.get_font_encoding(&mini_doc).ok().map(|e| (name.clone(), e))
        })
        .collect();

    struct SavedGState {
        ctm: Matrix,
        tc: f32,
        tw: f32,
        th: f32,
        leading: f32,
        font_size: f32,
        cur_font: Option<Vec<u8>>,
    }

    let mut gs_stack: Vec<SavedGState> = Vec::new();
    let mut ctm = initial_ctm;
    let mut tm = Matrix::identity();
    let mut tlm = Matrix::identity();
    let mut leading = 12.0_f32;
    let mut font_size = 10.0_f32;
    let mut tc = 0.0_f32;
    let mut tw = 0.0_f32;
    let mut th = 1.0_f32;
    let mut cur_font: Option<Vec<u8>> = None;
    let default_metrics = FontMetrics::default();
    let mut pending_ws: Option<(f32, f32, f32, f32, u8)> = None; // (gx, gy, eff_fs, adv_user, ws_count)

    for op in &content.operations {
        match op.operator.as_str() {
            "q" => gs_stack.push(SavedGState {
                ctm,
                tc,
                tw,
                th,
                leading,
                font_size,
                cur_font: cur_font.clone(),
            }),
            "Q" => {
                if let Some(prev) = gs_stack.pop() {
                    ctm = prev.ctm;
                    tc = prev.tc;
                    tw = prev.tw;
                    th = prev.th;
                    leading = prev.leading;
                    font_size = prev.font_size;
                    cur_font = prev.cur_font;
                }
            }
            "cm" if op.operands.len() >= 6 => {
                let m = Matrix([
                    obj_to_f32(&op.operands[0]).unwrap_or(1.0),
                    obj_to_f32(&op.operands[1]).unwrap_or(0.0),
                    obj_to_f32(&op.operands[2]).unwrap_or(0.0),
                    obj_to_f32(&op.operands[3]).unwrap_or(1.0),
                    obj_to_f32(&op.operands[4]).unwrap_or(0.0),
                    obj_to_f32(&op.operands[5]).unwrap_or(0.0),
                ]);
                ctm = m.mul(&ctm);
            }
            "Do" if !op.operands.is_empty() => {
                let Some(res_dict) = resources else {
                    continue;
                };
                let Ok(xobj_name) = op.operands[0].as_name() else {
                    continue;
                };
                let Ok(xobjs_obj) = res_dict.get(b"XObject") else {
                    continue;
                };
                let Some(Object::Dictionary(xobjs_dict)) = doc.deref_object(xobjs_obj) else {
                    continue;
                };
                let Ok(target_val) = xobjs_dict.get(xobj_name) else {
                    continue;
                };
                let target_id_opt = target_val.as_reference().ok();
                if let Some(fid) = target_id_opt {
                    if !visited_forms.insert(fid) {
                        continue;
                    }
                }
                if let Some(Object::Stream(form_stream)) = doc.deref_object(target_val) {
                    let is_form = form_stream
                        .dict
                        .get(b"Subtype")
                        .ok()
                        .and_then(|o| o.as_name().ok())
                        .is_some_and(|n| n == b"Form");
                    if is_form {
                        let form_mat = form_stream
                            .dict
                            .get(b"Matrix")
                            .ok()
                            .and_then(|o| doc.deref_object(o))
                            .and_then(|o| match o {
                                Object::Array(a) if a.len() >= 6 => Some(Matrix([
                                    obj_to_f32(&a[0]).unwrap_or(1.0),
                                    obj_to_f32(&a[1]).unwrap_or(0.0),
                                    obj_to_f32(&a[2]).unwrap_or(0.0),
                                    obj_to_f32(&a[3]).unwrap_or(1.0),
                                    obj_to_f32(&a[4]).unwrap_or(0.0),
                                    obj_to_f32(&a[5]).unwrap_or(0.0),
                                ])),
                                _ => None,
                            })
                            .unwrap_or_else(Matrix::identity);
                        let sub_ctm = form_mat.mul(&ctm);
                        let sub_res_owned = form_stream
                            .dict
                            .get(b"Resources")
                            .ok()
                            .and_then(|o| doc.deref_object(o))
                            .and_then(|o| match o {
                                Object::Dictionary(d) => Some(d),
                                _ => None,
                            });
                        let sub_res = sub_res_owned.as_ref().or(resources);
                        let sub_bytes = if form_stream.dict.has(b"Filter") {
                            form_stream
                                .decompressed_content()
                                .unwrap_or_else(|_| form_stream.content.clone())
                        } else {
                            form_stream.content.clone()
                        };
                        extract_stream_boxes_recursive(
                            doc,
                            &sub_bytes,
                            sub_res,
                            sub_ctm,
                            crop,
                            page_num,
                            depth + 1,
                            visited_forms,
                            spans,
                        );
                    }
                }
                if let Some(fid) = target_id_opt {
                    visited_forms.remove(&fid);
                }
            }
            "BT" => {
                tm = Matrix::identity();
                tlm = Matrix::identity();
            }
            "Tc" if !op.operands.is_empty() => {
                if let Some(v) = obj_to_f32(&op.operands[0]) {
                    if v.is_finite() {
                        tc = v;
                    }
                }
            }
            "Tw" if !op.operands.is_empty() => {
                if let Some(v) = obj_to_f32(&op.operands[0]) {
                    if v.is_finite() {
                        tw = v;
                    }
                }
            }
            "Tz" if !op.operands.is_empty() => {
                if let Some(v) = obj_to_f32(&op.operands[0]) {
                    if v.is_finite() && v > 0.0 {
                        th = v / 100.0;
                    }
                }
            }
            "Tf" if op.operands.len() >= 2 => {
                if let Ok(name) = op.operands[0].as_name() {
                    cur_font = Some(name.to_vec());
                }
                if let Some(sz) = obj_to_f32(&op.operands[1]) {
                    if sz.is_finite() {
                        font_size = sz;
                    }
                }
            }
            "TL" if !op.operands.is_empty() => {
                if let Some(l) = obj_to_f32(&op.operands[0]) {
                    if l.is_finite() {
                        leading = l;
                    }
                }
            }
            "Tm" if op.operands.len() >= 6 => {
                tm = Matrix([
                    obj_to_f32(&op.operands[0]).unwrap_or(1.0),
                    obj_to_f32(&op.operands[1]).unwrap_or(0.0),
                    obj_to_f32(&op.operands[2]).unwrap_or(0.0),
                    obj_to_f32(&op.operands[3]).unwrap_or(1.0),
                    obj_to_f32(&op.operands[4]).unwrap_or(0.0),
                    obj_to_f32(&op.operands[5]).unwrap_or(0.0),
                ]);
                tlm = tm;
            }
            "Td" if op.operands.len() >= 2 => {
                let tx = obj_to_f32(&op.operands[0]).unwrap_or(0.0);
                let ty = obj_to_f32(&op.operands[1]).unwrap_or(0.0);
                tlm = Matrix([1.0, 0.0, 0.0, 1.0, tx, ty]).mul(&tlm);
                tm = tlm;
            }
            "TD" if op.operands.len() >= 2 => {
                let tx = obj_to_f32(&op.operands[0]).unwrap_or(0.0);
                let ty = obj_to_f32(&op.operands[1]).unwrap_or(0.0);
                leading = -ty;
                tlm = Matrix([1.0, 0.0, 0.0, 1.0, tx, ty]).mul(&tlm);
                tm = tlm;
            }
            "T*" => {
                tlm = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -leading]).mul(&tlm);
                tm = tlm;
            }
            "Tj" | "'" | "\"" => {
                if op.operator == "\"" && op.operands.len() >= 3 {
                    if let Some(aw) = obj_to_f32(&op.operands[0]) {
                        tw = aw;
                    }
                    if let Some(ac) = obj_to_f32(&op.operands[1]) {
                        tc = ac;
                    }
                    tlm = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -leading]).mul(&tlm);
                    tm = tlm;
                } else if op.operator == "'" {
                    tlm = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -leading]).mul(&tlm);
                    tm = tlm;
                }
                let txt_op = if op.operator == "\"" {
                    op.operands.get(2)
                } else {
                    op.operands.first()
                };
                if let Some(Object::String(bytes, _)) = txt_op {
                    let enc = cur_font.as_ref().and_then(|f| encodings.get(f));
                    let is_t3_unmapped = cur_font
                        .as_ref()
                        .is_some_and(|f| unmapped_type3.contains(f));
                    let fm = cur_font
                        .as_ref()
                        .and_then(|f| metrics_map.get(f))
                        .unwrap_or(&default_metrics);
                    let s = decode_text_operand(enc, is_t3_unmapped, bytes);
                    let full = tm.mul(&ctm);
                    let (gx, gy) = full.transform(0.0, 0.0);
                    let scale_x = full.0[0].hypot(full.0[1]);
                    let eff_fs = (font_size * scale_x).abs().max(6.0);
                    let adv_text =
                        fm.string_advance_text_space(bytes, &s, font_size, tc, tw, th);
                    let adv_user = (adv_text * scale_x).abs();
                    if s.trim().is_empty() {
                        if !s.is_empty() && gx.is_finite() && gy.is_finite() {
                            let ws_cnt = count_leading_ws(&s).max(1);
                            pending_ws = Some((gx, gy, eff_fs, adv_user, ws_cnt));
                        }
                    } else {
                        let pending_cnt = pending_ws
                            .take()
                            .filter(|&(wx, wy, wfs, wadv, _)| {
                                (gy - wy).abs() <= wfs.min(eff_fs) * 0.5
                                    && gx >= wx - eff_fs * 0.5
                                    && gx <= wx + wadv + eff_fs * 1.5
                            })
                            .map(|(_, _, _, _, c)| c)
                            .unwrap_or(0);
                        let leading_ws = pending_cnt.saturating_add(count_leading_ws(&s));
                        let trailing_ws = count_trailing_ws(&s);
                        if let Some(lb) = build_normalized_span(
                            &s,
                            gx,
                            gy,
                            eff_fs,
                            Some(adv_user),
                            crop,
                            page_num,
                        ) {
                            spans.push(RawSpan {
                                lb,
                                leading_ws,
                                trailing_ws,
                                font_size_pt: eff_fs,
                            });
                        }
                    }
                    // ISO 32000-1 §9.4.4: advance Tm horizontally by glyph displacement
                    if adv_text.is_finite() {
                        tm = Matrix([1.0, 0.0, 0.0, 1.0, adv_text, 0.0]).mul(&tm);
                    }
                }
            }
            "TJ" => {
                if let Some(Object::Array(arr)) = op.operands.first() {
                    let enc = cur_font.as_ref().and_then(|f| encodings.get(f));
                    let is_t3_unmapped = cur_font
                        .as_ref()
                        .is_some_and(|f| unmapped_type3.contains(f));
                    let fm = cur_font
                        .as_ref()
                        .and_then(|f| metrics_map.get(f))
                        .unwrap_or(&default_metrics);
                    let full = tm.mul(&ctm);
                    let (gx, gy) = full.transform(0.0, 0.0);
                    let scale_x = full.0[0].hypot(full.0[1]);
                    let eff_fs = (font_size * scale_x).abs().max(6.0);

                    let mut buf = String::new();
                    let mut cur_x = gx;
                    let mut cur_tx_text = 0.0_f32;
                    let mut span_start_x = cur_x;

                    let flush = |b: &mut String,
                                 sx: f32,
                                 ex: f32,
                                 pws: &mut Option<(f32, f32, f32, f32, u8)>,
                                 out_spans: &mut Vec<RawSpan>| {
                        if !b.trim().is_empty() {
                            let text = std::mem::take(b);
                            let pending_cnt = pws
                                .take()
                                .filter(|&(wx, wy, wfs, wadv, _)| {
                                    (gy - wy).abs() <= wfs.min(eff_fs) * 0.5
                                        && sx >= wx - eff_fs * 0.5
                                        && sx <= wx + wadv + eff_fs * 1.5
                                })
                                .map(|(_, _, _, _, c)| c)
                                .unwrap_or(0);
                            let leading_ws = pending_cnt.saturating_add(count_leading_ws(&text));
                            let trailing_ws = count_trailing_ws(&text);
                            let span_w = (ex - sx).abs();
                            if let Some(lb) = build_normalized_span(
                                &text,
                                sx,
                                gy,
                                eff_fs,
                                if span_w > 0.5 { Some(span_w) } else { None },
                                crop,
                                page_num,
                            ) {
                                out_spans.push(RawSpan {
                                    lb,
                                    leading_ws,
                                    trailing_ws,
                                    font_size_pt: eff_fs,
                                });
                            }
                        } else {
                            if !b.is_empty() && sx.is_finite() && gy.is_finite() {
                                let ws_cnt = count_leading_ws(b).max(1);
                                *pws = Some((sx, gy, eff_fs, (ex - sx).abs(), ws_cnt));
                            }
                            b.clear();
                        }
                    };

                    for item in arr {
                        match item {
                            Object::String(bytes, _) => {
                                let s = decode_text_operand(enc, is_t3_unmapped, bytes);
                                let adv_text = fm.string_advance_text_space(
                                    bytes, &s, font_size, tc, tw, th,
                                );
                                let adv_user = adv_text * scale_x;
                                if buf.is_empty() {
                                    span_start_x = cur_x;
                                }
                                buf.push_str(&s);
                                if adv_text.is_finite() {
                                    cur_tx_text += adv_text;
                                    cur_x += adv_user;
                                }
                            }
                            Object::Integer(n) => {
                                let shift_text = -(*n as f32) / 1000.0 * font_size * th;
                                let shift_user = shift_text * scale_x;
                                if shift_user >= 0.035 * pw {
                                    flush(&mut buf, span_start_x, cur_x, &mut pending_ws, spans);
                                } else if shift_user >= eff_fs * 0.22
                                    && !buf.ends_with(' ')
                                    && !buf.is_empty()
                                {
                                    buf.push(' ');
                                }
                                if shift_text.is_finite() {
                                    cur_tx_text += shift_text;
                                    cur_x += shift_user;
                                }
                            }
                            Object::Real(f) => {
                                let shift_text = -(*f) / 1000.0 * font_size * th;
                                let shift_user = shift_text * scale_x;
                                if shift_user >= 0.035 * pw {
                                    flush(&mut buf, span_start_x, cur_x, &mut pending_ws, spans);
                                } else if shift_user >= eff_fs * 0.22
                                    && !buf.ends_with(' ')
                                    && !buf.is_empty()
                                {
                                    buf.push(' ');
                                }
                                if shift_text.is_finite() {
                                    cur_tx_text += shift_text;
                                    cur_x += shift_user;
                                }
                            }
                            _ => {}
                        }
                    }
                    flush(&mut buf, span_start_x, cur_x, &mut pending_ws, spans);
                    // ISO 32000-1 §9.4.4: advance Tm by total TJ displacement
                    if cur_tx_text.is_finite() {
                        tm = Matrix([1.0, 0.0, 0.0, 1.0, cur_tx_text, 0.0]).mul(&tm);
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn extract_native_page_lines_pdfdoc(
    doc: &PdfDoc,
    pages: &[usize],
) -> BTreeMap<usize, Vec<LineBox>> {
    let mut out = BTreeMap::new();

    for &page_num in pages {
        let Some(page_id) = doc.get_page_id(page_num) else {
            continue;
        };
        let (crop, _rot) = page_box_and_rotation_pdfdoc(doc, page_id);
        let page_w = (crop.2 - crop.0).max(1.0);
        let page_h = (crop.3 - crop.1).max(1.0);
        let page_resources = doc.get_page_resources(page_id);
        let mut raw_spans: Vec<RawSpan> = Vec::new();
        let mut visited_forms = HashSet::new();

        if let Some(bytes) = doc.get_page_content(page_id) {
            extract_stream_boxes_recursive(
                doc,
                &bytes,
                page_resources.as_ref(),
                Matrix::identity(),
                crop,
                page_num,
                0,
                &mut visited_forms,
                &mut raw_spans,
            );
        }

        let mut boxes = merge_same_line_raw_spans(raw_spans, page_w, page_h);

        // Fallback to lopdf::Document::extract_text when eager doc yielded no boxes
        if boxes.is_empty() {
            if let PdfBackend::Eager(ref eager_doc, _, _) = doc.backend {
                if let Ok(text) = eager_doc.extract_text(&[page_num as u32]) {
                    let lines: Vec<&str> = text
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect();
                    let step = (0.86 / lines.len().max(1) as f32).min(0.035);
                    for (i, line) in lines.iter().enumerate() {
                        boxes.push(LineBox {
                            text: (*line).to_owned(),
                            x: 0.08,
                            y: (0.06 + i as f32 * step).min(0.95),
                            w: 0.84,
                            h: step.max(0.012),
                            page: page_num,
                            confidence: 1.0,
                        });
                    }
                }
            }
        }

        boxes.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
        out.insert(page_num, boxes);
    }

    out
}

pub fn extract_native_page_lines(doc: &Document, pages: &[usize]) -> BTreeMap<usize, Vec<LineBox>> {
    let wrapped = PdfDoc::from_document(doc.clone(), PathBuf::new());
    extract_native_page_lines_pdfdoc(&wrapped, pages)
}

pub fn has_native_text_layer_pdfdoc(doc: &PdfDoc, sample_pages: &[usize]) -> bool {
    let total = doc.total_pages();
    if total == 0 {
        return false;
    }
    let pages: Vec<usize> = if sample_pages.is_empty() {
        (1..=total.min(25)).collect()
    } else {
        sample_pages
            .iter()
            .copied()
            .filter(|&p| p >= 1 && p <= total)
            .collect()
    };
    if pages.is_empty() {
        return false;
    }

    let extracted = extract_native_page_lines_pdfdoc(doc, &pages);
    let mut clean_non_empty = 0usize;
    let mut corrupted = 0usize;
    let mut total_chars = 0usize;
    let mut total_ascii_digits = 0usize;

    for &p in &pages {
        let joined = extracted
            .get(&p)
            .map(|bs| bs.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let compact: String = joined.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.chars().count() >= 20 {
            total_chars += compact.chars().count();
            total_ascii_digits += compact.chars().filter(|c| c.is_ascii_digit()).count();
            if is_corrupted_text_layer(&joined) {
                corrupted += 1;
            } else {
                clean_non_empty += 1;
            }
        }
    }

    let non_empty = clean_non_empty + corrupted;
    if corrupted >= non_empty.div_ceil(2).max(2) {
        return false;
    }
    if total >= 20 && pages.len() >= 10 && total_chars >= 1500 && total_ascii_digits < 5 {
        return false;
    }
    clean_non_empty >= (pages.len() / 3).clamp(1, 3)
}

pub fn has_native_text_layer(doc: &Document, sample_pages: &[usize]) -> bool {
    let wrapped = PdfDoc::from_document(doc.clone(), PathBuf::new());
    has_native_text_layer_pdfdoc(&wrapped, sample_pages)
}

fn stream_filters(dict: &Dictionary) -> Vec<String> {
    match dict.get(b"Filter") {
        Ok(Object::Name(name)) => vec![String::from_utf8_lossy(name).into_owned()],
        Ok(Object::Array(arr)) => arr
            .iter()
            .filter_map(|o| o.as_name().ok())
            .map(|n| String::from_utf8_lossy(n).into_owned())
            .collect(),
        _ => Vec::new(),
    }
}

fn decode_ccitt_image(stream: &Stream, width: u32, height: u32) -> Result<DynamicImage, String> {
    let params = stream.dict.get(b"DecodeParms").ok().and_then(|o| match o {
        Object::Dictionary(d) => Some(d),
        Object::Array(a) => a.first().and_then(|x| x.as_dict().ok()),
        _ => None,
    });

    let k = params
        .and_then(|d| d.get(b"K").ok())
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    let columns = params
        .and_then(|d| d.get(b"Columns").ok())
        .and_then(|o| o.as_i64().ok())
        .map(|v| v as u32)
        .unwrap_or(width);
    let black_is_1 = params
        .and_then(|d| d.get(b"BlackIs1").ok())
        .and_then(|o| o.as_bool().ok())
        .unwrap_or(false);

    let data = &stream.content;
    let w_u16 = u16::try_from(columns).map_err(|_| format!("CCITT 图像过宽: {columns}"))?;
    let h_opt = if height > 0 {
        u16::try_from(height).ok()
    } else {
        None
    };

    let decode_with = |use_g4: bool| -> Vec<Vec<u8>> {
        let mut out_rows: Vec<Vec<u8>> = Vec::with_capacity(height as usize);
        let mut push_line = |transitions: &[u16]| {
            if out_rows.len() >= height as usize {
                return;
            }
            let mut row = vec![255u8; width as usize];
            for (x, color) in fax::decoder::pels(transitions, w_u16)
                .take(width as usize)
                .enumerate()
            {
                let is_black = matches!(color, fax::Color::Black);
                let pixel_black = if black_is_1 { !is_black } else { is_black };
                row[x] = if pixel_black { 0 } else { 255 };
            }
            out_rows.push(row);
        };
        if use_g4 {
            let _ = fax::decoder::decode_g4(data.iter().copied(), w_u16, h_opt, &mut push_line);
        } else {
            let _ = fax::decoder::decode_g3(data.iter().copied(), &mut push_line);
        }
        out_rows
    };

    let primary_g4 = k != 0;
    let mut rows = decode_with(primary_g4);
    if rows.is_empty() {
        rows = decode_with(!primary_g4);
    }
    if rows.is_empty() {
        return Err("CCITTFaxDecode 解码失败".to_owned());
    }

    let mut img = GrayImage::from_pixel(width, height, image::Luma([255u8]));
    for (y, row) in rows.iter().enumerate() {
        for (x, &val) in row.iter().enumerate() {
            img.put_pixel(x as u32, y as u32, image::Luma([val]));
        }
    }
    Ok(DynamicImage::ImageLuma8(img))
}

fn decode_flate_image(stream: &Stream, width: u32, height: u32) -> Result<DynamicImage, String> {
    let raw = if stream.dict.has(b"Filter") {
        stream
            .decompressed_content()
            .map_err(|e| format!("FlateDecode 解压失败: {e}"))?
    } else {
        stream.content.clone()
    };
    let bpc = stream
        .dict
        .get(b"BitsPerComponent")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(8) as u32;
    let cs = stream
        .dict
        .get(b"ColorSpace")
        .ok()
        .and_then(|o| o.as_name().ok())
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .unwrap_or_default();

    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| format!("图像尺寸溢出 ({width}x{height})"))?;
    if pixels == 0 || pixels > 100_000_000 {
        return Err(format!("图像像素数超出安全限制 ({width}x{height})"));
    }
    if bpc == 1 {
        let row_bytes = (width as usize).div_ceil(8);
        let mut img = GrayImage::from_pixel(width, height, image::Luma([255u8]));
        for y in 0..height as usize {
            for x in 0..width as usize {
                let idx = y * row_bytes + (x / 8);
                if let Some(&byte) = raw.get(idx) {
                    let bit = (byte >> (7 - (x % 8))) & 1;
                    let v = if bit == 0 { 0 } else { 255 };
                    img.put_pixel(x as u32, y as u32, image::Luma([v]));
                }
            }
        }
        return Ok(DynamicImage::ImageLuma8(img));
    }

    let raw_len = raw.len();
    let rgb_need = pixels.checked_mul(3);
    if cs == "DeviceRGB" || rgb_need.is_some_and(|need| raw_len >= need) {
        if let Some(need) = rgb_need {
            if raw_len >= need {
                let mut rgb_raw = raw;
                rgb_raw.truncate(need);
                if let Some(img) = RgbImage::from_raw(width, height, rgb_raw) {
                    return Ok(DynamicImage::ImageRgb8(img));
                }
                return Err(format!(
                    "不支持的 Flate RGB 图像格式 ({width}x{height}, bpc={bpc}, cs={cs}, bytes={raw_len})"
                ));
            }
        }
    }

    if raw_len >= pixels {
        let mut gray_raw = raw;
        gray_raw.truncate(pixels);
        if let Some(img) = GrayImage::from_raw(width, height, gray_raw) {
            return Ok(DynamicImage::ImageLuma8(img));
        }
    }

    Err(format!(
        "不支持的 Flate 图像格式 ({width}x{height}, bpc={bpc}, cs={cs}, bytes={raw_len})"
    ))
}

/// Pure-Rust SIMD JPEG decode via `zune-jpeg` with graceful fallback to `image` crate
/// for CMYK / YCCK / exotic JPEG streams.
fn decode_jpeg_simd(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut dec = zune_jpeg::JpegDecoder::new(Cursor::new(bytes));
    if dec.decode_headers().is_ok() {
        if let (Some(info), Some(out_cs)) = (dec.info(), dec.output_colorspace()) {
            let (w, h) = (info.width as u32, info.height as u32);
            if w > 0 && h > 0 {
                match out_cs {
                    zune_jpeg::zune_core::colorspace::ColorSpace::RGB => {
                        if let Ok(pixels) = dec.decode() {
                            if let Some(img) = RgbImage::from_raw(w, h, pixels) {
                                return Ok(DynamicImage::ImageRgb8(img));
                            }
                        }
                    }
                    zune_jpeg::zune_core::colorspace::ColorSpace::Luma => {
                        if let Ok(pixels) = dec.decode() {
                            if let Some(img) = GrayImage::from_raw(w, h, pixels) {
                                return Ok(DynamicImage::ImageLuma8(img));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    image::load_from_memory_with_format(bytes, ImageFormat::Jpeg)
        .map_err(|e| format!("JPEG 解码失败: {e}"))
}

fn ctm_mul(cur: [f32; 6], m: [f32; 6]) -> [f32; 6] {
    [
        m[0] * cur[0] + m[1] * cur[2],
        m[0] * cur[1] + m[1] * cur[3],
        m[2] * cur[0] + m[3] * cur[2],
        m[2] * cur[1] + m[3] * cur[3],
        m[4] * cur[0] + m[5] * cur[2] + cur[4],
        m[4] * cur[1] + m[5] * cur[3] + cur[5],
    ]
}

fn ctm_unit_square_bbox(ctm: [f32; 6]) -> (f32, f32, f32, f32) {
    let corners = [(0.0f32, 0.0f32), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (x, y) in corners {
        let tx = ctm[0] * x + ctm[2] * y + ctm[4];
        let ty = ctm[1] * x + ctm[3] * y + ctm[5];
        min_x = min_x.min(tx);
        min_y = min_y.min(ty);
        max_x = max_x.max(tx);
        max_y = max_y.max(ty);
    }
    (min_x, min_y, max_x, max_y)
}

struct DrawnImageEntry {
    stream: Stream,
    w: u32,
    h: u32,
    bbox: (f32, f32, f32, f32),
}

struct ContentDrawScan {
    has_visible_text: bool,
    drawn_images: Vec<DrawnImageEntry>,
}

fn scan_drawn_content_stream(
    doc: &PdfDoc,
    content_bytes: &[u8],
    resources_dict: &Dictionary,
    init_ctm: [f32; 6],
    depth: usize,
    visited_forms: &mut HashSet<ObjectId>,
    out: &mut ContentDrawScan,
) {
    if depth > 4 || out.has_visible_text {
        return;
    }
    let Ok(content) = Content::decode(content_bytes) else {
        return;
    };
    let xobj_dict = resources_dict
        .get(b"XObject")
        .ok()
        .and_then(|o| doc.deref_object(o))
        .and_then(|o| match o {
            Object::Dictionary(d) => Some(d),
            _ => None,
        });

    let mut ctm = init_ctm;
    let mut tr_mode: i64 = 0;
    let mut stack: Vec<([f32; 6], i64)> = Vec::new();

    for op in &content.operations {
        match op.operator.as_str() {
            "q" => stack.push((ctm, tr_mode)),
            "Q" => {
                if let Some((prev_ctm, prev_tr)) = stack.pop() {
                    ctm = prev_ctm;
                    tr_mode = prev_tr;
                }
            }
            "cm" if op.operands.len() >= 6 => {
                if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                    obj_to_f32(&op.operands[0]),
                    obj_to_f32(&op.operands[1]),
                    obj_to_f32(&op.operands[2]),
                    obj_to_f32(&op.operands[3]),
                    obj_to_f32(&op.operands[4]),
                    obj_to_f32(&op.operands[5]),
                ) {
                    ctm = ctm_mul(ctm, [a, b, c, d, e, f]);
                }
            }
            "Tr" => {
                if let Some(m) = op.operands.first().and_then(|o| o.as_i64().ok()) {
                    tr_mode = m;
                }
            }
            "Tj" | "'" | "\"" => {
                if tr_mode != 3 {
                    let has_non_ws = op.operands.iter().any(|o| match o {
                        Object::String(bytes, _) => bytes.iter().any(|&b| !b.is_ascii_whitespace()),
                        _ => false,
                    });
                    if has_non_ws {
                        out.has_visible_text = true;
                        return;
                    }
                }
            }
            "TJ" => {
                if tr_mode != 3 {
                    let has_non_ws = op.operands.first().is_some_and(|o| match o {
                        Object::Array(arr) => arr.iter().any(|item| match item {
                            Object::String(bytes, _) => {
                                bytes.iter().any(|&b| !b.is_ascii_whitespace())
                            }
                            _ => false,
                        }),
                        _ => false,
                    });
                    if has_non_ws {
                        out.has_visible_text = true;
                        return;
                    }
                }
            }
            "Do" => {
                let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else {
                    continue;
                };
                let Some(ref xobjs) = xobj_dict else {
                    continue;
                };
                let Ok(val) = xobjs.get(name) else {
                    continue;
                };
                let Ok(id) = val.as_reference() else {
                    continue;
                };
                let Some(Object::Stream(stream)) = doc.get_object(id) else {
                    continue;
                };
                let subtype = stream
                    .dict
                    .get(b"Subtype")
                    .ok()
                    .and_then(|o| o.as_name().ok());
                match subtype {
                    Some(b"Image") => {
                        let is_mask = stream
                            .dict
                            .get(b"ImageMask")
                            .ok()
                            .and_then(|o| o.as_bool().ok())
                            .unwrap_or(false);
                        if is_mask {
                            continue;
                        }
                        let w = stream
                            .dict
                            .get(b"Width")
                            .ok()
                            .and_then(|o| o.as_i64().ok())
                            .unwrap_or(0) as u32;
                        let h = stream
                            .dict
                            .get(b"Height")
                            .ok()
                            .and_then(|o| o.as_i64().ok())
                            .unwrap_or(0) as u32;
                        if w == 0 || h == 0 {
                            continue;
                        }
                        let bbox = ctm_unit_square_bbox(ctm);
                        out.drawn_images.push(DrawnImageEntry {
                            stream,
                            w,
                            h,
                            bbox,
                        });
                    }
                    Some(b"Form") => {
                        if !visited_forms.insert(id) {
                            continue;
                        }
                        let mut form_ctm = ctm;
                        if let Ok(mat_obj) = stream.dict.get(b"Matrix") {
                            if let Some(Object::Array(arr)) = doc.deref_object(mat_obj) {
                                if arr.len() >= 6 {
                                    if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                                        obj_to_f32(&arr[0]),
                                        obj_to_f32(&arr[1]),
                                        obj_to_f32(&arr[2]),
                                        obj_to_f32(&arr[3]),
                                        obj_to_f32(&arr[4]),
                                        obj_to_f32(&arr[5]),
                                    ) {
                                        form_ctm = ctm_mul(form_ctm, [a, b, c, d, e, f]);
                                    }
                                }
                            }
                        }
                        let sub_res = stream
                            .dict
                            .get(b"Resources")
                            .ok()
                            .and_then(|o| doc.deref_object(o))
                            .and_then(|o| match o {
                                Object::Dictionary(d) => Some(d),
                                _ => None,
                            })
                            .unwrap_or_else(|| resources_dict.clone());
                        let mut decoded = stream.clone();
                        let _ = decoded.decompress();
                        scan_drawn_content_stream(
                            doc,
                            &decoded.content,
                            &sub_res,
                            form_ctm,
                            depth + 1,
                            visited_forms,
                            out,
                        );
                        visited_forms.remove(&id);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Inspect a page's actual drawn content stream and return its embedded Image XObject ONLY
/// when the page is a genuine single full-page raster scan (no visible native text, single
/// dominant image whose drawn CTM bounding box covers >= 72% of page width and height).
/// Prevents corner illustrations/figures on text pages from bypassing OS-native full-page rendering.
fn inspect_full_page_image_xobject(doc: &PdfDoc, page_num: usize) -> Option<(Stream, u32, u32)> {
    let page_id = doc.get_page_id(page_num)?;
    let ((bx0, by0, bx1, by1), _) = page_box_and_rotation_pdfdoc(doc, page_id);
    let pw = (bx1 - bx0).max(1.0);
    let ph = (by1 - by0).max(1.0);
    let resources_dict = doc.get_page_resources(page_id)?;
    let content_bytes = doc.get_page_content(page_id)?;

    let mut scan = ContentDrawScan {
        has_visible_text: false,
        drawn_images: Vec::new(),
    };
    let mut visited_forms = HashSet::new();
    scan_drawn_content_stream(
        doc,
        &content_bytes,
        &resources_dict,
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        0,
        &mut visited_forms,
        &mut scan,
    );

    if scan.has_visible_text || scan.drawn_images.is_empty() {
        return None;
    }

    // Check drawn coverage of each image against the page box
    let mut full_page_candidate: Option<(f32, Stream, u32, u32)> = None;
    let mut distinct_non_tiny = 0usize;
    for DrawnImageEntry {
        stream,
        w,
        h,
        bbox: (ix0, iy0, ix1, iy1),
    } in scan.drawn_images
    {
        let cx0 = ix0.max(bx0);
        let cy0 = iy0.max(by0);
        let cx1 = ix1.min(bx1);
        let cy1 = iy1.min(by1);
        let dw = (cx1 - cx0).max(0.0);
        let dh = (cy1 - cy0).max(0.0);
        let w_cov = dw / pw;
        let h_cov = dh / ph;
        let area_cov = w_cov * h_cov;
        if w_cov >= 0.08 && h_cov >= 0.08 {
            distinct_non_tiny += 1;
        }
        if w >= 300
            && h >= 300
            && w_cov >= 0.72
            && h_cov >= 0.72
            && area_cov >= 0.65
            && area_cov > full_page_candidate.as_ref().map(|c| c.0).unwrap_or(0.0)
        {
            full_page_candidate = Some((area_cov, stream, w, h));
        }
    }

    // If multiple sizable images are drawn (tiled scan or multi-figure page), prefer OS full-page render
    if distinct_non_tiny > 1 {
        return None;
    }
    full_page_candidate.map(|(_, s, w, h)| (s, w, h))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn page_has_direct_full_image_xobject(doc: &PdfDoc, page_num: usize) -> bool {
    let Some((stream, _, _)) = inspect_full_page_image_xobject(doc, page_num) else {
        return false;
    };
    let filters = stream_filters(&stream.dict);
    filters.is_empty()
        || filters
            .iter()
            .any(|f| f == "DCTDecode" || f == "CCITTFaxDecode" || f == "FlateDecode")
}

fn try_extract_direct_page_image(doc: &PdfDoc, page_num: usize) -> Result<DynamicImage, String> {
    let page_id = doc
        .get_page_id(page_num)
        .ok_or_else(|| format!("页码越界: {page_num}"))?;
    let (_, rot) = page_box_and_rotation_pdfdoc(doc, page_id);

    let (stream, w, h) = inspect_full_page_image_xobject(doc, page_num)
        .ok_or_else(|| format!("第 {page_num} 页非纯整页扫描图（含可见正文或局部插图），需整页栅格化"))?;

    let filters = stream_filters(&stream.dict);
    let mut img = if filters.iter().any(|f| f == "DCTDecode") {
        decode_jpeg_simd(&stream.content)?
    } else if filters.iter().any(|f| f == "CCITTFaxDecode") {
        decode_ccitt_image(&stream, w, h)?
    } else if filters.iter().any(|f| f == "FlateDecode") || filters.is_empty() {
        decode_flate_image(&stream, w, h)?
    } else {
        return Err(format!("暂不支持的扫描图像编码: {filters:?}"));
    };

    img = match rot {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    };
    Ok(img)
}

fn render_page_image_pdfdoc_sized(
    doc: &PdfDoc,
    page_num: usize,
    target_max_side: u32,
) -> Result<(DynamicImage, u32), String> {
    match try_extract_direct_page_image(doc, page_num) {
        Ok(img) => Ok((img, 0)),
        Err(direct_err) => {
            #[cfg(target_os = "windows")]
            {
                if !doc.path().as_os_str().is_empty() && doc.path().is_file() {
                    let img = doc
                        .win_renderer
                        .render_page(page_num, target_max_side)
                        .map_err(|win_err| {
                            format!("{direct_err}；Windows.Data.Pdf 渲染回退失败: {win_err}")
                        })?;
                    return Ok((img, target_max_side));
                }
            }
            #[cfg(target_os = "macos")]
            {
                if !doc.path().as_os_str().is_empty() && doc.path().is_file() {
                    let img = doc
                        .mac_renderer
                        .render_page(page_num, target_max_side)
                        .map_err(|mac_err| {
                            format!("{direct_err}；CoreGraphics 渲染回退失败: {mac_err}")
                        })?;
                    return Ok((img, target_max_side));
                }
            }
            let _ = target_max_side;
            Err(direct_err)
        }
    }
}

pub fn render_page_image_pdfdoc(doc: &PdfDoc, page_num: usize) -> Result<DynamicImage, String> {
    render_page_image_pdfdoc_sized(doc, page_num, 1400).map(|(img, _)| img)
}

pub fn render_page_image(doc: &Document, page_num: usize) -> Result<DynamicImage, String> {
    let wrapped = PdfDoc::from_document(doc.clone(), PathBuf::new());
    render_page_image_pdfdoc(&wrapped, page_num)
}

/// Lightweight zero-allocation 256-byte LUT adaptive contrast & gamma darkening pass for OCR.
///
/// - Samples pixels with an adaptive stride (every 16th pixel on full pages) into a stack
///   histogram to estimate `p1` (darkest 1% ink) and `p95` (paper background).
/// - Faint/low-contrast scans (`(p1 > 30 || p95 - p1 < 180) && p95 > 120`): applies combined
///   linear stretch `[p1..p95] -> [0..255]` + gentle `gamma = 1.5`.
/// - Grayscale anti-aliased scans (`p95 > 200 && p1 > 0` and not already pure 1-bit): applies
///   gentle `gamma = 1.6` to darken thin strokes and isolated digits for DBNet recall.
/// - Pure 1-bit black/white scans and blank/uniform images are left untouched.
pub(crate) fn enhance_scan_contrast_inplace(img: &mut DynamicImage) {
    let mut hist = [0u32; 256];
    let total_samples: u32 = match img {
        DynamicImage::ImageLuma8(gray) => {
            let raw = gray.as_raw();
            let stride = (raw.len() / 4096).clamp(1, 16);
            let mut cnt = 0u32;
            for &v in raw.iter().step_by(stride) {
                hist[v as usize] += 1;
                cnt += 1;
            }
            cnt
        }
        DynamicImage::ImageRgb8(rgb) => {
            let raw = rgb.as_raw();
            let n_px = raw.len() / 3;
            let stride = (n_px / 4096).clamp(1, 16);
            let mut cnt = 0u32;
            for px in raw.as_chunks::<3>().0.iter().step_by(stride) {
                let y = ((px[0] as u32 * 77 + px[1] as u32 * 150 + px[2] as u32 * 29) >> 8) as usize;
                hist[y] += 1;
                cnt += 1;
            }
            cnt
        }
        _ => return,
    };

    if total_samples < 16 {
        return;
    }

    let target_p1 = (total_samples / 100).max(1);
    let target_p95 = ((total_samples as u64 * 95) / 100).max(1) as u32;
    let mut acc = 0u32;
    let mut p1 = 0u8;
    let mut p95 = 255u8;
    let mut found_p1 = false;
    let mut found_p95 = false;
    for (v, &c) in hist.iter().enumerate() {
        acc += c;
        if !found_p1 && acc >= target_p1 {
            p1 = v as u8;
            found_p1 = true;
        }
        if !found_p95 && acc >= target_p95 {
            p95 = v as u8;
            found_p95 = true;
        }
    }

    // Blank / uniform / inverted-dark image guard
    if p95 <= p1.saturating_add(12) {
        return;
    }

    let mid_cnt: u32 = hist[8..=247].iter().sum();
    let is_pure_1bit = mid_cnt.saturating_mul(200) < total_samples;

    let mut lut = [0u8; 256];
    let is_faint_or_low_contrast =
        p95 > 120 && (p1 > 30 || p95.saturating_sub(p1) < 180);
    let is_antialiased_gray = p95 > 200 && p1 > 0 && !is_pure_1bit;

    if is_faint_or_low_contrast {
        let lo = p1 as f32;
        let span = (p95 - p1).max(1) as f32;
        for (i, slot) in lut.iter_mut().enumerate() {
            let norm = ((i as f32 - lo) / span).clamp(0.0, 1.0);
            *slot = (norm.powf(1.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    } else if is_antialiased_gray {
        for (i, slot) in lut.iter_mut().enumerate() {
            let norm = i as f32 / 255.0;
            *slot = (norm.powf(1.6) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    } else {
        return;
    }

    match img {
        DynamicImage::ImageLuma8(gray) => {
            for b in gray.as_mut().iter_mut() {
                *b = lut[*b as usize];
            }
        }
        DynamicImage::ImageRgb8(rgb) => {
            for b in rgb.as_mut().iter_mut() {
                *b = lut[*b as usize];
            }
        }
        _ => {}
    }
}

/// Pure-Rust SIMD crop + Bilinear resize via typed `fast_image_resize` (`U8` and `U8x3` only,
/// letting LTO dead-code-eliminate the other 12 pixel types to keep release binary size tiny).
///
/// Scales relative to the full page dimension `iw.max(ih)` (matching PyMuPDF's render matrix)
/// so header/footer/banner strips don't get oversized before GPU OCR.
fn crop_and_resize(img: &DynamicImage, roi: Roi, max_side: u32) -> DynamicImage {
    let (iw, ih) = (img.width(), img.height());
    let x0 = (roi.0.clamp(0.0, 1.0) * iw as f32).floor() as u32;
    let y0 = (roi.1.clamp(0.0, 1.0) * ih as f32).floor() as u32;
    let x1 = (roi.2.clamp(0.0, 1.0) * iw as f32).ceil() as u32;
    let y1 = (roi.3.clamp(0.0, 1.0) * ih as f32).ceil() as u32;
    let cw = x1
        .saturating_sub(x0)
        .max(1)
        .min(iw.saturating_sub(x0).max(1));
    let ch = y1
        .saturating_sub(y0)
        .max(1)
        .min(ih.saturating_sub(y0).max(1));

    let page_largest = iw.max(ih).max(1);
    let scale = if max_side > 0 && page_largest > max_side {
        max_side as f32 / page_largest as f32
    } else {
        1.0
    };
    let nw = (cw as f32 * scale).round().max(1.0) as u32;
    let nh = (ch as f32 * scale).round().max(1.0) as u32;

    let mut out = if x0 == 0 && y0 == 0 && cw == iw && ch == ih && nw == iw && nh == ih {
        img.clone()
    } else {
        // Fast typed SIMD crop+resize in a single pass for RGB8 / Luma8 (zero intermediate crop copy)
        let mut fast_out: Option<DynamicImage> = None;
        if nw != cw || nh != ch {
            let opts = ResizeOptions::new()
                .use_alpha(false)
                .crop(x0 as f64, y0 as f64, cw as f64, ch as f64)
                .resize_alg(ResizeAlg::Convolution(FirFilterType::Bilinear));
            match img {
                DynamicImage::ImageRgb8(rgb) => {
                    if let Ok(src) = TypedImageRef::<U8x3>::from_buffer(iw, ih, rgb.as_raw()) {
                        let mut out_buf = vec![0u8; nw as usize * nh as usize * 3];
                        if let Ok(mut dst) = TypedImage::<U8x3>::from_buffer(nw, nh, &mut out_buf) {
                            let mut resizer = Resizer::new();
                            if resizer.resize_typed(&src, &mut dst, Some(&opts)).is_ok() {
                                if let Some(out_img) = RgbImage::from_raw(nw, nh, out_buf) {
                                    fast_out = Some(DynamicImage::ImageRgb8(out_img));
                                }
                            }
                        }
                    }
                }
                DynamicImage::ImageLuma8(gray) => {
                    if let Ok(src) = TypedImageRef::<U8>::from_buffer(iw, ih, gray.as_raw()) {
                        let mut out_buf = vec![0u8; nw as usize * nh as usize];
                        if let Ok(mut dst) = TypedImage::<U8>::from_buffer(nw, nh, &mut out_buf) {
                            let mut resizer = Resizer::new();
                            if resizer.resize_typed(&src, &mut dst, Some(&opts)).is_ok() {
                                if let Some(out_img) = GrayImage::from_raw(nw, nh, out_buf) {
                                    fast_out = Some(DynamicImage::ImageLuma8(out_img));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(done) = fast_out {
            done
        } else {
            let cropped = if x0 == 0 && y0 == 0 && cw == iw && ch == ih {
                img.clone()
            } else {
                img.crop_imm(x0, y0, cw, ch)
            };
            if nw != cw || nh != ch {
                cropped.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
            } else {
                cropped
            }
        }
    };

    enhance_scan_contrast_inplace(&mut out);
    out
}

pub fn crop_roi_to_png_base64(
    img: &DynamicImage,
    roi: Roi,
    max_side: u32,
) -> Result<(String, u32, u32), String> {
    let resized = crop_and_resize(img, roi, max_side);
    let (rw, rh) = (resized.width(), resized.height());
    let mut png_bytes = Cursor::new(Vec::new());
    resized
        .write_to(&mut png_bytes, ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败: {e}"))?;
    Ok((BASE64_STANDARD.encode(png_bytes.into_inner()), rw, rh))
}

/// Encode an already-sized `DynamicImage` (e.g. directly rendered ROI) to JPEG base64 (q=82).
pub fn encode_image_to_jpeg_base64(img: &DynamicImage) -> Result<(String, u32, u32), String> {
    match img {
        DynamicImage::ImageLuma8(gray) => {
            let (rw, rh) = (gray.width(), gray.height());
            let mut buf = Vec::with_capacity((rw as usize * rh as usize) / 8 + 512);
            let mut enc = JpegEncoder::new_with_quality(&mut buf, 82);
            enc.encode(gray.as_raw(), rw, rh, image::ExtendedColorType::L8)
                .map_err(|e| format!("JPEG 编码失败: {e}"))?;
            Ok((BASE64_STANDARD.encode(&buf), rw, rh))
        }
        DynamicImage::ImageRgb8(rgb) => {
            let (rw, rh) = (rgb.width(), rgb.height());
            let mut buf = Vec::with_capacity((rw as usize * rh as usize) / 6 + 512);
            let mut enc = JpegEncoder::new_with_quality(&mut buf, 82);
            enc.encode(rgb.as_raw(), rw, rh, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("JPEG 编码失败: {e}"))?;
            Ok((BASE64_STANDARD.encode(&buf), rw, rh))
        }
        other => {
            let rgb = other.to_rgb8();
            let (rw, rh) = (rgb.width(), rgb.height());
            let mut buf = Vec::with_capacity((rw as usize * rh as usize) / 6 + 512);
            let mut enc = JpegEncoder::new_with_quality(&mut buf, 82);
            enc.encode(rgb.as_raw(), rw, rh, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("JPEG 编码失败: {e}"))?;
            Ok((BASE64_STANDARD.encode(&buf), rw, rh))
        }
    }
}

/// Fast SIMD crop/resize + JPEG-encoded ROI base64 (q=82) for OCR IPC.
pub fn crop_roi_to_jpeg_base64(
    img: &DynamicImage,
    roi: Roi,
    max_side: u32,
) -> Result<(String, u32, u32), String> {
    let resized = crop_and_resize(img, roi, max_side);
    encode_image_to_jpeg_base64(&resized)
}

fn dest_obj_to_page_num(doc: &PdfDoc, obj: &Object) -> Option<i32> {
    let resolved = doc.deref_object(obj)?;
    let arr = match resolved {
        Object::Array(a) => a,
        Object::Dictionary(d) => {
            let inner = d.get(b"D").ok()?;
            match doc.deref_object(inner)? {
                Object::Array(a) => a,
                _ => return None,
            }
        }
        _ => return None,
    };
    match arr.first()? {
        Object::Reference(page_ref) => doc.page_num_for_id(*page_ref).map(|n| n as i32),
        Object::Integer(idx) if *idx >= 0 => {
            let p = (*idx as usize) + 1;
            if p <= doc.total_pages() {
                Some(p as i32)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn walk_dest_name_tree(
    doc: &PdfDoc,
    node: &Dictionary,
    depth: usize,
    out: &mut HashMap<Vec<u8>, i32>,
) {
    if depth > 24 {
        return;
    }
    if let Ok(names_obj) = node.get(b"Names") {
        if let Some(Object::Array(arr)) = doc.deref_object(names_obj) {
            for [k_obj, v_obj] in arr.as_chunks::<2>().0 {
                let key = match doc.deref_object(k_obj) {
                    Some(Object::String(b, _)) | Some(Object::Name(b)) => b,
                    _ => continue,
                };
                if let Some(pg) = dest_obj_to_page_num(doc, v_obj) {
                    out.insert(key, pg);
                }
            }
        }
    }
    if let Ok(kids_obj) = node.get(b"Kids") {
        if let Some(Object::Array(kids)) = doc.deref_object(kids_obj) {
            for kid in &kids {
                if let Some(Object::Dictionary(kid_dict)) = doc.deref_object(kid) {
                    walk_dest_name_tree(doc, &kid_dict, depth + 1, out);
                }
            }
        }
    }
}

fn collect_named_dests_pdfdoc(doc: &PdfDoc) -> HashMap<Vec<u8>, i32> {
    let mut map = HashMap::new();
    let Some(catalog) = doc.catalog() else {
        return map;
    };
    // PDF 1.1: /Catalog /Dests dictionary
    if let Ok(dests_obj) = catalog.get(b"Dests") {
        if let Some(Object::Dictionary(dests_dict)) = doc.deref_object(dests_obj) {
            for (k, v) in dests_dict.iter() {
                if let Some(pg) = dest_obj_to_page_num(doc, v) {
                    map.insert(k.clone(), pg);
                }
            }
        }
    }
    // PDF 1.2+: /Catalog /Names /Dests name tree
    if let Ok(names_obj) = catalog.get(b"Names") {
        if let Some(Object::Dictionary(names_dict)) = doc.deref_object(names_obj) {
            if let Ok(dests_tree_obj) = names_dict.get(b"Dests") {
                if let Some(Object::Dictionary(tree_dict)) = doc.deref_object(dests_tree_obj) {
                    walk_dest_name_tree(doc, &tree_dict, 0, &mut map);
                }
            }
        }
    }
    map
}

fn resolve_dest_page_pdfdoc(
    doc: &PdfDoc,
    dict: &Dictionary,
    named_dests: &mut Option<HashMap<Vec<u8>, i32>>,
) -> Option<i32> {
    let dest_obj = dict.get(b"Dest").ok().cloned().or_else(|| {
        let action = dict.get(b"A").ok()?;
        let Object::Dictionary(action_dict) = doc.deref_object(action)? else {
            return None;
        };
        let is_goto = action_dict
            .get(b"S")
            .ok()
            .and_then(|o| o.as_name().ok())
            .map(|n| n == b"GoTo")
            .unwrap_or(false);
        if is_goto {
            action_dict.get(b"D").ok().cloned()
        } else {
            None
        }
    })?;

    if let Some(pg) = dest_obj_to_page_num(doc, &dest_obj) {
        return Some(pg);
    }

    // Named destination (String or Name -> /Catalog /Dests or /Catalog /Names /Dests)
    let key = match doc.deref_object(&dest_obj)? {
        Object::String(b, _) | Object::Name(b) => b,
        _ => return None,
    };
    let map = named_dests.get_or_insert_with(|| collect_named_dests_pdfdoc(doc));
    map.get(&key).copied()
}

fn walk_outline_items_pdfdoc(
    doc: &PdfDoc,
    first_id: ObjectId,
    level: usize,
    out: &mut Vec<TocNode>,
    visited: &mut HashSet<ObjectId>,
    named_dests: &mut Option<HashMap<Vec<u8>, i32>>,
) {
    if level > 64 {
        return;
    }
    let mut cur = Some(first_id);
    while let Some(id) = cur {
        if !visited.insert(id) {
            break;
        }
        let Some(dict) = doc.get_dictionary(id) else {
            break;
        };
        let title = dict
            .get(b"Title")
            .ok()
            .and_then(|o| doc.deref_object(o))
            .and_then(|o| o.as_str().ok().map(decode_pdf_string))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let page = resolve_dest_page_pdfdoc(doc, &dict, named_dests).unwrap_or(1);
        out.push(TocNode {
            level,
            title,
            book_page: None,
            pdf_page: page,
            pdf_end: 0,
            is_absolute: true,
            is_roman: false,
            roman_label: String::new(),
            source_page: 0,
        });
        if let Ok(child_ref) = dict.get(b"First").and_then(|o| o.as_reference()) {
            walk_outline_items_pdfdoc(doc, child_ref, level + 1, out, visited, named_dests);
        }
        cur = dict.get(b"Next").ok().and_then(|o| o.as_reference().ok());
    }
}

pub fn read_outline_from_pdfdoc(doc: &PdfDoc, max_level: Option<usize>) -> (Vec<TocNode>, usize) {
    let total_pages = doc.total_pages();
    let mut nodes = Vec::new();
    if let Some(catalog) = doc.catalog() {
        if let Ok(outlines_ref) = catalog.get(b"Outlines").and_then(|o| o.as_reference()) {
            if let Some(outlines_dict) = doc.get_dictionary(outlines_ref) {
                if let Ok(first_ref) = outlines_dict.get(b"First").and_then(|o| o.as_reference()) {
                    let mut visited = HashSet::new();
                    let mut named_dests = None;
                    walk_outline_items_pdfdoc(
                        doc,
                        first_ref,
                        1,
                        &mut nodes,
                        &mut visited,
                        &mut named_dests,
                    );
                }
            }
        }
    }

    compute_page_spans(&mut nodes, total_pages);
    if let Some(cap) = max_level {
        nodes.retain(|n| n.level <= cap);
    }
    (nodes, total_pages)
}

pub fn read_outline_from_doc(doc: &Document, max_level: Option<usize>) -> (Vec<TocNode>, usize) {
    let wrapped = PdfDoc::from_document(doc.clone(), PathBuf::new());
    read_outline_from_pdfdoc(&wrapped, max_level)
}

fn count_page_labels_pdfdoc(doc: &PdfDoc) -> usize {
    let Some(catalog) = doc.catalog() else {
        return 0;
    };
    let Ok(pl_obj) = catalog.get(b"PageLabels") else {
        return 0;
    };
    let Some(Object::Dictionary(pl_dict)) = doc.deref_object(pl_obj) else {
        return 0;
    };
    pl_dict
        .get(b"Nums")
        .ok()
        .and_then(|o| doc.deref_object(o))
        .and_then(|o| match o {
            Object::Array(a) => Some(a.len() / 2),
            _ => None,
        })
        .unwrap_or(0)
}

fn read_info_str_pdfdoc(doc: &PdfDoc, key: &[u8]) -> String {
    let Ok(info_ref) = doc.trailer().get(b"Info").and_then(|o| o.as_reference()) else {
        return String::new();
    };
    let Some(info_dict) = doc.get_dictionary(info_ref) else {
        return String::new();
    };
    info_dict
        .get(key)
        .ok()
        .and_then(|o| doc.deref_object(o))
        .and_then(|o| o.as_str().ok().map(decode_pdf_string))
        .unwrap_or_default()
}

pub fn inspect_pdf(pdf_path: &Path) -> Result<InspectInfo, String> {
    let size = fs::metadata(pdf_path)
        .map_err(|e| format!("读取文件信息失败 ({}): {e}", pdf_path.display()))?
        .len();
    let doc = PdfDoc::open(pdf_path)?;
    let total_pages = doc.total_pages();
    let sample: Vec<usize> = (1..=total_pages.min(25)).collect();
    let is_scanned = !has_native_text_layer_pdfdoc(&doc, &sample);
    let (outline, _) = read_outline_from_pdfdoc(&doc, None);
    Ok(InspectInfo {
        pdf_path: pdf_path.display().to_string(),
        file_size_bytes: size,
        total_pages,
        is_scanned,
        can_save_incrementally: false,
        bookmark_count: outline.len(),
        page_labels_count: count_page_labels_pdfdoc(&doc),
        title: read_info_str_pdfdoc(&doc, b"Title"),
        author: read_info_str_pdfdoc(&doc, b"Author"),
    })
}

pub fn get_outline(
    pdf_path: &Path,
    max_level: Option<usize>,
) -> Result<(Vec<TocNode>, usize), String> {
    let doc = PdfDoc::open(pdf_path)?;
    Ok(read_outline_from_pdfdoc(&doc, max_level))
}

fn build_page_labels_dict(
    offset: i32,
    total_pages: usize,
    roman_start_page: Option<i32>,
) -> Dictionary {
    let mut nums: Vec<Object> = Vec::new();
    if offset <= 0 || offset as usize >= total_pages {
        let mut d = Dictionary::new();
        d.set("S", Object::Name(b"D".to_vec()));
        d.set("St", Object::Integer(1));
        nums.push(Object::Integer(0));
        nums.push(Object::Dictionary(d));
    } else {
        if let Some(rs) = roman_start_page {
            if rs >= 2 && rs <= offset {
                let mut cover = Dictionary::new();
                cover.set("S", Object::Name(b"A".to_vec()));
                cover.set("St", Object::Integer(1));
                nums.push(Object::Integer(0));
                nums.push(Object::Dictionary(cover));

                let mut rom = Dictionary::new();
                rom.set("S", Object::Name(b"r".to_vec()));
                rom.set("St", Object::Integer(1));
                nums.push(Object::Integer((rs - 1) as i64));
                nums.push(Object::Dictionary(rom));
            } else {
                let mut rom = Dictionary::new();
                rom.set("S", Object::Name(b"r".to_vec()));
                rom.set("St", Object::Integer(1));
                nums.push(Object::Integer(0));
                nums.push(Object::Dictionary(rom));
            }
        } else {
            let mut rom = Dictionary::new();
            rom.set("S", Object::Name(b"r".to_vec()));
            rom.set("St", Object::Integer(1));
            nums.push(Object::Integer(0));
            nums.push(Object::Dictionary(rom));
        }

        let mut body = Dictionary::new();
        body.set("S", Object::Name(b"D".to_vec()));
        body.set("St", Object::Integer(1));
        nums.push(Object::Integer(offset as i64));
        nums.push(Object::Dictionary(body));
    }
    let mut pl = Dictionary::new();
    pl.set("Nums", Object::Array(nums));
    pl
}

#[cfg(target_os = "windows")]
fn atomic_replace_file(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
    }

    let src_w: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_w: Vec<u16> = dest.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "windows"))]
fn atomic_replace_file(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    fs::rename(tmp, dest)
}

fn apply_outlines_and_labels_to_doc(
    doc: &mut Document,
    catalog_id: ObjectId,
    pages: &BTreeMap<u32, ObjectId>,
    nodes: &mut [TocNode],
    offset: i32,
    write_page_labels: bool,
    roman_start_page: Option<i32>,
) -> bool {
    let total_pages = pages.len();
    normalize_toc_levels(nodes);

    let outlines_id = doc.new_object_id();
    let item_ids: Vec<ObjectId> = nodes.iter().map(|_| doc.new_object_id()).collect();

    let n = nodes.len();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut root_children: Vec<usize> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();

    for (i, node) in nodes.iter().enumerate() {
        while stack.last().is_some_and(|&(lvl, _)| lvl >= node.level) {
            stack.pop();
        }
        if let Some(&(_, pidx)) = stack.last() {
            parent[i] = Some(pidx);
            children[pidx].push(i);
        } else {
            root_children.push(i);
        }
        stack.push((node.level, i));
    }

    let mut visible_count: Vec<i64> = vec![0; n];
    for i in (0..n).rev() {
        let mut c = 0i64;
        for &ch in &children[i] {
            c += 1 + visible_count[ch].max(0);
        }
        visible_count[i] = if nodes[i].level >= 2 && c > 0 { -c } else { c };
    }

    for (i, node) in nodes.iter().enumerate() {
        let mut dict = Dictionary::new();
        dict.set(
            "Title",
            Object::String(encode_utf16be_with_bom(&node.title), StringFormat::Literal),
        );
        let parent_id = parent[i].map(|p| item_ids[p]).unwrap_or(outlines_id);
        dict.set("Parent", Object::Reference(parent_id));

        let siblings = match parent[i] {
            Some(p) => &children[p],
            None => &root_children,
        };
        if let Some(pos) = siblings.iter().position(|&idx| idx == i) {
            if pos > 0 {
                dict.set("Prev", Object::Reference(item_ids[siblings[pos - 1]]));
            }
            if pos + 1 < siblings.len() {
                dict.set("Next", Object::Reference(item_ids[siblings[pos + 1]]));
            }
        }
        if !children[i].is_empty() {
            dict.set(
                "First",
                Object::Reference(item_ids[*children[i].first().unwrap()]),
            );
            dict.set(
                "Last",
                Object::Reference(item_ids[*children[i].last().unwrap()]),
            );
            dict.set("Count", Object::Integer(visible_count[i]));
        }
        if let Some(&page_id) = pages.get(&(node.pdf_page as u32)) {
            dict.set(
                "Dest",
                Object::Array(vec![
                    Object::Reference(page_id),
                    Object::Name(b"XYZ".to_vec()),
                    Object::Null,
                    Object::Null,
                    Object::Null,
                ]),
            );
        }
        doc.set_object(item_ids[i], Object::Dictionary(dict));
    }

    let mut outlines_dict = Dictionary::new();
    outlines_dict.set("Type", Object::Name(b"Outlines".to_vec()));
    if let (Some(&first), Some(&last)) = (root_children.first(), root_children.last()) {
        outlines_dict.set("First", Object::Reference(item_ids[first]));
        outlines_dict.set("Last", Object::Reference(item_ids[last]));
        let total_open: i64 = root_children
            .iter()
            .map(|&idx| 1 + visible_count[idx].max(0))
            .sum();
        outlines_dict.set("Count", Object::Integer(total_open));
    } else {
        outlines_dict.set("Count", Object::Integer(0));
    }
    doc.set_object(outlines_id, Object::Dictionary(outlines_dict));

    let labels_written = write_page_labels && offset > 0 && (offset as usize) < total_pages;
    if let Ok(cat) = doc.get_dictionary_mut(catalog_id) {
        cat.set("Outlines", Object::Reference(outlines_id));
        if labels_written {
            cat.set(
                "PageLabels",
                Object::Dictionary(build_page_labels_dict(offset, total_pages, roman_start_page)),
            );
        }
    }
    labels_written
}

pub fn write_bookmarks_and_labels(
    pdf_path: &Path,
    nodes: &mut [TocNode],
    offset: i32,
    output_path: Option<&Path>,
    write_page_labels: bool,
    roman_start_page: Option<i32>,
) -> Result<WriteInfo, String> {
    let t0 = Instant::now();
    normalize_toc_levels(nodes);

    let mut doc = load_pdf_resilient(pdf_path)?;
    let pages = doc.get_pages();
    let total_pages = pages.len();

    for node in nodes.iter() {
        if node.pdf_page < 1 || node.pdf_page as usize > total_pages {
            return Err(format!(
                "书签 '{}' 页码越界: {} (1..{total_pages})",
                node.title, node.pdf_page
            ));
        }
    }

    let catalog_id = doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|_| "PDF 缺少 Catalog /Root".to_owned())?;

    let labels_written = apply_outlines_and_labels_to_doc(
        &mut doc,
        catalog_id,
        &pages,
        nodes,
        offset,
        write_page_labels,
        roman_start_page,
    );

    let dest = output_path.unwrap_or(pdf_path);
    let save_mode = if output_path.is_some() {
        "explicit_output"
    } else {
        "atomic_replace"
    };
    let parent_dir = dest.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent_dir).map_err(|e| format!("创建输出目录失败: {e}"))?;

    let tmp_path = parent_dir.join(format!(
        ".{}_{}.pdf.tmp",
        dest.file_stem().and_then(|s| s.to_str()).unwrap_or("out"),
        std::process::id()
    ));

    let save_res = doc.save(&tmp_path);
    if let Err(e) = save_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("保存 PDF 失败: {e}"));
    }

    if let Err(e) = atomic_replace_file(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("原子替换 PDF 失败: {e}"));
    }

    Ok(WriteInfo {
        output_path: dest.display().to_string(),
        save_mode: save_mode.to_owned(),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        bookmark_count: nodes.len(),
        page_labels_written: labels_written,
    })
}

fn walk_outline_raw_audit(
    doc: &PdfDoc,
    first_id: ObjectId,
    level: usize,
    out: &mut Vec<(usize, Option<i32>)>,
    visited: &mut HashSet<ObjectId>,
    named_dests: &mut Option<HashMap<Vec<u8>, i32>>,
) {
    if level > 64 {
        return;
    }
    let mut cur = Some(first_id);
    while let Some(id) = cur {
        if !visited.insert(id) {
            break;
        }
        let Some(dict) = doc.get_dictionary(id) else {
            break;
        };
        let page = resolve_dest_page_pdfdoc(doc, &dict, named_dests);
        out.push((level, page));
        if let Ok(child_ref) = dict.get(b"First").and_then(|o| o.as_reference()) {
            walk_outline_raw_audit(doc, child_ref, level + 1, out, visited, named_dests);
        }
        cur = dict.get(b"Next").ok().and_then(|o| o.as_reference().ok());
    }
}

/// Read-only bookmark, hierarchy, text-layer, and `/PageLabels` health audit for a single PDF.
pub fn audit_pdf(pdf_path: &Path) -> Result<AuditPdfReport, String> {
    let doc = PdfDoc::open(pdf_path)?;
    let total_pages = doc.total_pages();
    let sample: Vec<usize> = (1..=total_pages.min(15)).collect();
    let is_scanned = !has_native_text_layer_pdfdoc(&doc, &sample);
    let page_label_count = count_page_labels_pdfdoc(&doc);

    let mut raw_toc: Vec<(usize, Option<i32>)> = Vec::new();
    if let Some(catalog) = doc.catalog() {
        if let Ok(outlines_ref) = catalog.get(b"Outlines").and_then(|o| o.as_reference()) {
            if let Some(outlines_dict) = doc.get_dictionary(outlines_ref) {
                if let Ok(first_ref) = outlines_dict.get(b"First").and_then(|o| o.as_reference()) {
                    let mut visited = HashSet::new();
                    let mut named_dests = None;
                    walk_outline_raw_audit(
                        &doc,
                        first_ref,
                        1,
                        &mut raw_toc,
                        &mut visited,
                        &mut named_dests,
                    );
                }
            }
        }
    }

    let mut invalid_page_targets = 0usize;
    let mut non_monotonic_entries = 0usize;
    let mut level_set = std::collections::BTreeSet::new();
    let mut prev_p = 0i32;

    for &(lvl, page_opt) in &raw_toc {
        level_set.insert(lvl);
        match page_opt {
            Some(pg) if pg >= 1 && (pg as usize) <= total_pages => {
                if pg < prev_p {
                    non_monotonic_entries += 1;
                }
                prev_p = pg;
            }
            _ => {
                invalid_page_targets += 1;
            }
        }
    }

    let levels: Vec<usize> = level_set.into_iter().collect();
    let mut issues = Vec::new();
    if raw_toc.is_empty() {
        issues.push("missing_outline".to_owned());
    }
    if invalid_page_targets > 0 {
        issues.push(format!("invalid_page_targets:{invalid_page_targets}"));
    }
    if raw_toc.len() >= 15 && levels == [1] {
        issues.push("flat_hierarchy_only_level_1".to_owned());
    }
    if page_label_count == 0 {
        issues.push("missing_page_labels".to_owned());
    }
    if non_monotonic_entries > 0 {
        issues.push(format!("non_monotonic_entries:{non_monotonic_entries}"));
    }

    Ok(AuditPdfReport {
        pdf_path: pdf_path.display().to_string(),
        total_pages,
        is_scanned,
        bookmark_count: raw_toc.len(),
        levels,
        page_label_count,
        invalid_page_targets,
        non_monotonic_entries,
        healthy: issues.is_empty(),
        issues,
    })
}

fn safe_chapter_filename(title: &str) -> String {
    let mut cleaned = String::with_capacity(title.len());
    let mut last_space = false;
    for ch in title.trim().chars() {
        let bad = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || ch.is_control();
        if bad {
            cleaned.push('_');
            last_space = false;
        } else if ch.is_whitespace() {
            if !last_space {
                cleaned.push(' ');
                last_space = true;
            }
        } else {
            cleaned.push(ch);
            last_space = false;
        }
    }
    let trimmed = cleaned.trim_matches([' ', '.', '_']);
    if trimmed.is_empty() {
        return "section".to_owned();
    }
    let limited: String = trimmed.chars().take(60).collect();
    limited.trim_end_matches([' ', '.', '_']).to_owned()
}

fn is_external_tree_obj(src: &Document, id: ObjectId) -> bool {
    if let Ok(Object::Dictionary(d)) = src.get_object(id) {
        if let Ok(Object::Name(t)) = d.get(b"Type") {
            return t == b"Pages" || t == b"Catalog";
        }
    }
    false
}

fn copy_pdf_object(
    src: &Document,
    dst: &mut Document,
    obj: &Object,
    id_map: &mut HashMap<ObjectId, ObjectId>,
    all_page_ids: &HashSet<ObjectId>,
    chapter_page_ids: &HashSet<ObjectId>,
) -> Object {
    match obj {
        Object::Reference(old_id) => {
            if let Some(&mapped) = id_map.get(old_id) {
                return Object::Reference(mapped);
            }
            if (all_page_ids.contains(old_id) && !chapter_page_ids.contains(old_id))
                || is_external_tree_obj(src, *old_id)
            {
                return Object::Null;
            }
            let Some(target) = src.objects.get(old_id).cloned() else {
                return Object::Null;
            };
            let new_id = dst.new_object_id();
            id_map.insert(*old_id, new_id);
            let copied = copy_pdf_object(
                src,
                dst,
                &target,
                id_map,
                all_page_ids,
                chapter_page_ids,
            );
            dst.objects.insert(new_id, copied);
            Object::Reference(new_id)
        }
        Object::Array(arr) => Object::Array(
            arr.iter()
                .map(|item| {
                    copy_pdf_object(src, dst, item, id_map, all_page_ids, chapter_page_ids)
                })
                .collect(),
        ),
        Object::Dictionary(dict) => {
            let mut new_d = Dictionary::new();
            for (k, v) in dict.iter() {
                if k == b"Parent" || k == b"StructParents" {
                    continue;
                }
                let nv = copy_pdf_object(src, dst, v, id_map, all_page_ids, chapter_page_ids);
                new_d.set(k.clone(), nv);
            }
            Object::Dictionary(new_d)
        }
        Object::Stream(stream) => {
            let mut new_d = Dictionary::new();
            for (k, v) in stream.dict.iter() {
                let nv = copy_pdf_object(src, dst, v, id_map, all_page_ids, chapter_page_ids);
                new_d.set(k.clone(), nv);
            }
            Object::Stream(Stream::new(new_d, stream.content.clone()))
        }
        other => other.clone(),
    }
}

fn build_chapter_document(
    src_doc: &Document,
    src_pages: &BTreeMap<u32, ObjectId>,
    all_page_ids: &HashSet<ObjectId>,
    start_p: usize,
    end_p: usize,
    sub_nodes: &mut [TocNode],
) -> Result<Document, String> {
    let mut out_doc = Document::with_version(src_doc.version.clone());
    let out_pages_id = out_doc.new_object_id();

    let mut chapter_page_ids = HashSet::new();
    let mut id_map: HashMap<ObjectId, ObjectId> = HashMap::new();
    let mut new_page_ids: Vec<(usize, ObjectId, ObjectId)> = Vec::new();

    for p in start_p..=end_p {
        let Some(&old_pid) = src_pages.get(&(p as u32)) else {
            return Err(format!("拆分页码缺失: P.{p}"));
        };
        let new_pid = out_doc.new_object_id();
        chapter_page_ids.insert(old_pid);
        id_map.insert(old_pid, new_pid);
        new_page_ids.push((p, old_pid, new_pid));
    }

    let mut kids = Vec::with_capacity(new_page_ids.len());
    let mut out_pages_map: BTreeMap<u32, ObjectId> = BTreeMap::new();

    for (idx, (_orig_p, old_pid, new_pid)) in new_page_ids.into_iter().enumerate() {
        let orig_dict = src_doc
            .get_dictionary(old_pid)
            .map_err(|_| format!("无法读取页面字典 {:?}", old_pid))?
            .clone();

        let mut page_dict = Dictionary::new();
        for (k, v) in orig_dict.iter() {
            if k == b"Parent" || k == b"StructParents" || k == b"B" || k == b"Thumb" {
                continue;
            }
            let copied = copy_pdf_object(
                src_doc,
                &mut out_doc,
                v,
                &mut id_map,
                all_page_ids,
                &chapter_page_ids,
            );
            page_dict.set(k.clone(), copied);
        }
        // Materialize inherited page properties if missing directly on the page dict
        for inherit_key in [b"Resources".as_slice(), b"MediaBox", b"CropBox", b"Rotate"] {
            if !page_dict.has(inherit_key) {
                if let Some(val) = page_dict_val_eager(src_doc, old_pid, inherit_key) {
                    let copied = copy_pdf_object(
                        src_doc,
                        &mut out_doc,
                        val,
                        &mut id_map,
                        all_page_ids,
                        &chapter_page_ids,
                    );
                    page_dict.set(inherit_key.to_vec(), copied);
                }
            }
        }
        page_dict.set("Type", Object::Name(b"Page".to_vec()));
        page_dict.set("Parent", Object::Reference(out_pages_id));

        out_doc.objects.insert(new_pid, Object::Dictionary(page_dict));
        kids.push(Object::Reference(new_pid));
        out_pages_map.insert((idx + 1) as u32, new_pid);
    }

    let count = kids.len() as i64;
    out_doc.objects.insert(
        out_pages_id,
        Object::Dictionary(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Pages".to_vec())),
            ("Kids", Object::Array(kids)),
            ("Count", Object::Integer(count)),
        ])),
    );
    let catalog_id = out_doc.add_object(Dictionary::from_iter(vec![
        ("Type", Object::Name(b"Catalog".to_vec())),
        ("Pages", Object::Reference(out_pages_id)),
    ]));
    out_doc.trailer.set("Root", Object::Reference(catalog_id));

    if !sub_nodes.is_empty() {
        apply_outlines_and_labels_to_doc(
            &mut out_doc,
            catalog_id,
            &out_pages_map,
            sub_nodes,
            0,
            false,
            None,
        );
    }

    Ok(out_doc)
}

/// Split a PDF by bookmark level into standalone chapter PDFs while preserving shifted sub-bookmarks.
pub fn split_pdf_by_level(
    pdf_path: &Path,
    level: usize,
    output_dir: Option<&Path>,
) -> Result<SplitReport, String> {
    let level = level.max(1);
    let src_canon = fs::canonicalize(pdf_path).unwrap_or_else(|_| pdf_path.to_path_buf());
    let (nodes, total_pages) = get_outline(pdf_path, None)?;
    if nodes.is_empty() {
        return Err("PDF 没有书签目录，请先执行自动目录识别写入。".to_owned());
    }

    let out_dir = match output_dir {
        Some(d) => d.to_path_buf(),
        None => {
            let stem = pdf_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("book");
            pdf_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(format!("{stem}_chapters"))
        }
    };
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("创建拆分输出目录失败 ({}): {e}", out_dir.display()))?;

    let target_indices: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.level == level && n.pdf_page >= 1 && (n.pdf_page as usize) <= total_pages)
        .map(|(i, _)| i)
        .collect();
    if target_indices.is_empty() {
        return Err(format!("未在层级 L{level} 找到有效书签条目"));
    }

    let src_doc = load_pdf_resilient(pdf_path)?;
    let src_pages = src_doc.get_pages();
    let all_page_ids: HashSet<ObjectId> = src_pages.values().copied().collect();

    let mut created = Vec::with_capacity(target_indices.len());
    for (seq_zero, idx) in target_indices.into_iter().enumerate() {
        let seq = seq_zero + 1;
        let chap = &nodes[idx];
        let start_p = chap.pdf_page as usize;
        let end_p = (chap.pdf_end.max(chap.pdf_page) as usize).min(total_pages);

        let mut sub_nodes: Vec<TocNode> = Vec::new();
        for (j, cand) in nodes.iter().enumerate().skip(idx) {
            if j > idx && cand.level <= level {
                break;
            }
            let cp = cand.pdf_page as usize;
            if cp >= start_p && cp <= end_p {
                sub_nodes.push(TocNode {
                    level: cand.level.saturating_sub(level).saturating_add(1).max(1),
                    title: cand.title.clone(),
                    book_page: None,
                    pdf_page: (cp - start_p + 1) as i32,
                    pdf_end: 0,
                    is_absolute: true,
                    is_roman: false,
                    roman_label: String::new(),
                    source_page: 0,
                });
            }
        }
        normalize_toc_levels(&mut sub_nodes);

        let filename = format!("{seq:02}_{}.pdf", safe_chapter_filename(&chap.title));
        let out_path = out_dir.join(&filename);
        let out_canon = fs::canonicalize(&out_path).unwrap_or_else(|_| out_path.clone());
        if out_canon == src_canon {
            return Err(format!(
                "拆分输出路径将覆盖原文件，已拒绝: {}",
                out_path.display()
            ));
        }

        let mut chap_doc = build_chapter_document(
            &src_doc,
            &src_pages,
            &all_page_ids,
            start_p,
            end_p,
            &mut sub_nodes,
        )?;

        let tmp_path = out_dir.join(format!(
            ".split_{}_{}.pdf.tmp",
            seq,
            std::process::id()
        ));
        if let Err(e) = chap_doc.save(&tmp_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("保存章节 PDF 失败 ({filename}): {e}"));
        }
        if let Err(e) = atomic_replace_file(&tmp_path, &out_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("原子替换章节 PDF 失败 ({filename}): {e}"));
        }

        created.push(SplitChapterFile {
            index: seq,
            title: chap.title.clone(),
            path: out_path.display().to_string(),
            source_pages: [start_p, end_p],
            page_count: end_p.saturating_sub(start_p) + 1,
            sub_bookmarks: sub_nodes.len(),
        });
    }

    Ok(SplitReport {
        source_pdf: pdf_path.display().to_string(),
        output_dir: out_dir.display().to_string(),
        level,
        chapters_created: created.len(),
        files: created,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::Operation;

    fn make_test_pdf(path: &Path) {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ]));
        let resources_id = doc.add_object(Dictionary::from_iter(vec![(
            "Font",
            Object::Dictionary(Dictionary::from_iter(vec![("F1", Object::Reference(font_id))])),
        )]));

        let mut kids = Vec::new();
        for p in 1..=5 {
            let text = if p == 1 {
                "Contents".to_owned()
            } else {
                format!("Chapter {} Body Text - Sample Digital Content Page", p - 1)
            };
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(14)]),
                    Operation::new("Td", vec![Object::Integer(72), Object::Integer(700)]),
                    Operation::new("Tj", vec![Object::String(text.into_bytes(), StringFormat::Literal)]),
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
    fn write_and_read_chinese_outline_roundtrip() {
        let path = std::env::temp_dir().join(format!("pdftools_rt_{}.pdf", std::process::id()));
        make_test_pdf(&path);

        let mut nodes = vec![
            TocNode {
                level: 1,
                title: "第1章 引言".into(),
                pdf_page: 2,
                ..Default::default()
            },
            TocNode {
                level: 2,
                title: "1.1 Background".into(),
                pdf_page: 3,
                ..Default::default()
            },
            TocNode {
                level: 1,
                title: "第2章 结论".into(),
                pdf_page: 4,
                ..Default::default()
            },
        ];
        let info = write_bookmarks_and_labels(&path, &mut nodes, 1, None, true, None).unwrap();
        assert_eq!(info.bookmark_count, 3);
        assert!(info.page_labels_written);

        let (read_back, total) = get_outline(&path, None).unwrap();
        assert_eq!(total, 5);
        assert_eq!(read_back.len(), 3);
        assert_eq!(read_back[0].title, "第1章 引言");
        assert_eq!(read_back[0].pdf_page, 2);
        assert_eq!(read_back[0].pdf_end, 3);
        assert_eq!(read_back[1].level, 2);
        assert_eq!(read_back[1].title, "1.1 Background");
        assert_eq!(read_back[2].pdf_page, 4);
        assert_eq!(read_back[2].pdf_end, 5);

        let insp = inspect_pdf(&path).unwrap();
        assert_eq!(insp.bookmark_count, 3);
        assert_eq!(insp.page_labels_count, 2);
        assert!(!insp.is_scanned);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn cropbox_bleed_span_does_not_panic() {
        let crop = (45.0, 45.0, 657.0, 828.0);
        // Span completely below CropBox (y = 10 < 45) -> dropped cleanly without clamp panic
        assert!(build_normalized_span("bleed mark", 100.0, 10.0, 10.0, None, crop, 1).is_none());
        // Span straddling the exact bottom edge (y_top_pdf == 45.0 -> y_norm == 1.0)
        let edge = build_normalized_span("edge", 100.0, 36.5, 10.0, None, crop, 1);
        assert!(edge.is_some());
        let lb = edge.unwrap();
        assert!((0.0..=1.0).contains(&lb.y));
        assert!((0.0..=1.0).contains(&lb.h));
        // NaN inputs never panic
        assert!(build_normalized_span("nan", f32::NAN, 100.0, 10.0, None, crop, 1).is_none());
    }

    #[test]
    fn resilient_loader_handles_trailing_cnki_xml_and_inline_xref() {
        let path = std::env::temp_dir().join(format!("pdftools_cnki_{}.pdf", std::process::id()));
        make_test_pdf(&path);
        let mut raw = fs::read(&path).unwrap();
        // Simulate CNKI quirk: `\nxref\n0 N` -> `\nxref 0 N` + XML footer after %%EOF
        if let Some(pos) = raw.windows(6).rposition(|w| w == b"\nxref\n") {
            raw[pos + 5] = b' ';
        }
        raw.extend_from_slice(
            b"\nWebFastLoad<FileProperty><Doi>10.1234</Doi><Type>DISSERTATION</Type></FileProperty>",
        );
        fs::write(&path, raw).unwrap();

        let insp = inspect_pdf(&path).unwrap();
        assert_eq!(insp.total_pages, 5);
        assert!(!insp.is_scanned);

        let doc = load_pdf_resilient(&path).unwrap();
        assert_eq!(doc.get_pages().len(), 5);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn tj_advances_tm_for_subsequent_right_aligned_page_number() {
        // Mirrors pdftex output in Deisenroth (Mathematics for ML) page 3
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let widths: Vec<Object> = (32..=122).map(|_| Object::Integer(500)).collect();
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
            ("FirstChar", Object::Integer(32)),
            ("LastChar", Object::Integer(122)),
            ("Widths", Object::Array(widths)),
        ]));
        let resources_id = doc.add_object(Dictionary::from_iter(vec![(
            "Font",
            Object::Dictionary(Dictionary::from_iter(vec![("F1", Object::Reference(font_id))])),
        )]));
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(10.0)]),
                Operation::new("Td", vec![Object::Real(72.0), Object::Real(600.0)]),
                Operation::new(
                    "TJ",
                    vec![Object::Array(vec![
                        Object::String(b"2.1".to_vec(), StringFormat::Literal),
                        Object::Integer(-1410),
                        Object::String(b"Systems".to_vec(), StringFormat::Literal),
                        Object::Integer(-278),
                        Object::String(b"of".to_vec(), StringFormat::Literal),
                        Object::Integer(-278),
                        Object::String(b"Linear".to_vec(), StringFormat::Literal),
                        Object::Integer(-278),
                        Object::String(b"Equations".to_vec(), StringFormat::Literal),
                    ])],
                ),
                Operation::new(
                    "TJ",
                    vec![Object::Array(vec![
                        Object::Integer(-17423),
                        Object::String(b"19".to_vec(), StringFormat::Literal),
                    ])],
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
                Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
            ),
            ("Contents", Object::Reference(cid)),
        ]));
        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(vec![Object::Reference(pid)])),
                ("Count", Object::Integer(1)),
            ])),
        );
        let cat_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(cat_id));

        let boxes = extract_native_page_lines(&doc, &[1]);
        let page_boxes = &boxes[&1];
        assert_eq!(page_boxes.len(), 2, "expected separate title and page number boxes: {page_boxes:?}");
        assert_eq!(page_boxes[0].text, "2.1 Systems of Linear Equations");
        assert_eq!(page_boxes[1].text, "19");
        // With Tm advanced (~150pt) + 174.23pt shift, "19" lands near x ~ (72+150+174)/595 ~ 0.67
        assert!(
            page_boxes[1].x > 0.60,
            "expected '19' right-aligned after Tm advance, got x={}",
            page_boxes[1].x
        );
        let gap = page_boxes[1].x - page_boxes[0].x_right();
        assert!(gap > 0.20, "expected clear gap before page number, got {gap}");
    }

    #[test]
    fn atomic_replace_overwrites_existing_file() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let dest = dir.join(format!("pdftools_atomic_dst_{pid}.txt"));
        let tmp = dir.join(format!("pdftools_atomic_tmp_{pid}.txt"));
        fs::write(&dest, b"old-content").unwrap();
        fs::write(&tmp, b"new-content").unwrap();
        atomic_replace_file(&tmp, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new-content");
        assert!(!tmp.exists());
        let _ = fs::remove_file(&dest);
    }

    #[test]
    fn form_xobject_do_extracts_nested_text() {
        // Mirrors CNKI dissertation wrapping page text inside a Form XObject `/I6 Do`
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ]));
        let form_res = Dictionary::from_iter(vec![(
            "Font",
            Object::Dictionary(Dictionary::from_iter(vec![("F1", Object::Reference(font_id))])),
        )]);
        let form_content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Integer(14)]),
                Operation::new("Td", vec![Object::Integer(72), Object::Integer(700)]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Chapter 1 Inside Form XObject".to_vec(), StringFormat::Literal)],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let form_id = doc.add_object(Stream::new(
            Dictionary::from_iter(vec![
                ("Type", Object::Name(b"XObject".to_vec())),
                ("Subtype", Object::Name(b"Form".to_vec())),
                ("Matrix", Object::Array(vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()])),
                ("Resources", Object::Dictionary(form_res)),
            ]),
            form_content.encode().unwrap(),
        ));
        let page_res_id = doc.add_object(Dictionary::from_iter(vec![(
            "XObject",
            Object::Dictionary(Dictionary::from_iter(vec![("I6", Object::Reference(form_id))])),
        )]));
        let page_content = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new("Do", vec![Object::Name(b"I6".to_vec())]),
                Operation::new("Q", vec![]),
            ],
        };
        let cid = doc.add_object(Stream::new(Dictionary::new(), page_content.encode().unwrap()));
        let pid = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Page".to_vec())),
            ("Parent", Object::Reference(pages_id)),
            ("Resources", Object::Reference(page_res_id)),
            ("MediaBox", Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()])),
            ("Contents", Object::Reference(cid)),
        ]));
        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(vec![Object::Reference(pid)])),
                ("Count", Object::Integer(1)),
            ])),
        );
        let cat_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(cat_id));

        let boxes = extract_native_page_lines(&doc, &[1]);
        let p1 = &boxes[&1];
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].text, "Chapter 1 Inside Form XObject");
    }

    #[test]
    fn simd_jpeg_decode_and_fast_crop_resize_rgb_and_luma() {
        let rgb = DynamicImage::ImageRgb8(RgbImage::from_pixel(1600, 2000, image::Rgb([200, 180, 160])));
        let (b64_rgb, w_rgb, h_rgb) = crop_roi_to_jpeg_base64(&rgb, (0.0, 0.0, 1.0, 0.4), 960).unwrap();
        // Full-page-relative scaling: 960/2000 = 0.48 -> 1600*0.48=768, 800*0.48=384
        assert_eq!(w_rgb, 768);
        assert_eq!(h_rgb, 384);
        let raw_rgb = BASE64_STANDARD.decode(&b64_rgb).unwrap();
        let dec_rgb = decode_jpeg_simd(&raw_rgb).unwrap();
        assert_eq!((dec_rgb.width(), dec_rgb.height()), (768, 384));

        let luma = DynamicImage::ImageLuma8(GrayImage::from_pixel(2000, 2500, image::Luma([128])));
        let (b64_l, w_l, h_l) = crop_roi_to_jpeg_base64(&luma, FULL_PAGE_ROI, 1280).unwrap();
        assert_eq!(w_l, 1024);
        assert_eq!(h_l, 1280);
        let raw_l = BASE64_STANDARD.decode(&b64_l).unwrap();
        let dec_l = decode_jpeg_simd(&raw_l).unwrap();
        assert_eq!((dec_l.width(), dec_l.height()), (1024, 1280));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_native_pdf_rasterizer_renders_vector_page_and_roi_parallel() {
        let path = std::env::temp_dir().join(format!("pdftools_winrt_{}.pdf", std::process::id()));
        make_test_pdf(&path);
        let doc = PdfDoc::open(&path).unwrap();
        let doc_ref = &doc;
        // Test parallel multi-worker rendering across 4 pages
        std::thread::scope(|s| {
            let hs: Vec<_> = (1..=4)
                .map(|p| s.spawn(move || doc_ref.render_page_image_cached_sized(p, 1024).unwrap()))
                .collect();
            for h in hs {
                let img = h.join().unwrap();
                assert!(img.width() >= 400 && img.height() >= 400);
            }
        });
        // Test direct SourceRect ROI rendering on uncached page 5
        let roi_img = doc
            .try_render_page_roi_direct(5, (0.0, 0.0, 1.0, 0.4), 960)
            .expect("page 5 has no image XObject -> direct ROI render")
            .unwrap();
        assert!(roi_img.width() > roi_img.height());
        let _ = fs::remove_file(&path);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_native_pdf_rasterizer_renders_vector_page_and_roi_parallel() {
        let path = std::env::temp_dir().join(format!("pdftools_cgpdf_{}.pdf", std::process::id()));
        make_test_pdf(&path);
        let doc = PdfDoc::open(&path).unwrap();
        let doc_ref = &doc;
        // Test parallel multi-worker CoreGraphics rendering across 4 pages
        std::thread::scope(|s| {
            let hs: Vec<_> = (1..=4)
                .map(|p| s.spawn(move || doc_ref.render_page_image_cached_sized(p, 1024).unwrap()))
                .collect();
            for h in hs {
                let img = h.join().unwrap();
                assert!(img.width() >= 400 && img.height() >= 400);
            }
        });
        // Test direct CoreGraphics SourceRect ROI rendering on uncached page 5
        let roi_img = doc
            .try_render_page_roi_direct(5, (0.0, 0.0, 1.0, 0.4), 960)
            .expect("page 5 has no image XObject -> direct CoreGraphics ROI render")
            .unwrap();
        assert!(roi_img.width() > roi_img.height());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn audit_and_split_preserve_pages_and_shifted_sub_bookmarks() {
        let base = std::env::temp_dir().join(format!("pdftools_split_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let src = base.join("book.pdf");
        make_test_pdf(&src);

        // Before bookmarks: audit flags missing_outline & missing_page_labels
        let pre = audit_pdf(&src).unwrap();
        assert!(!pre.healthy);
        assert!(pre.issues.iter().any(|s| s == "missing_outline"));
        assert!(pre.issues.iter().any(|s| s == "missing_page_labels"));

        // Write 2 chapters with a nested H2 inside Chapter 1
        let mut nodes = vec![
            TocNode {
                level: 1,
                title: "第1章 引言".into(),
                pdf_page: 2,
                ..Default::default()
            },
            TocNode {
                level: 2,
                title: "1.1 背景".into(),
                pdf_page: 3,
                ..Default::default()
            },
            TocNode {
                level: 1,
                title: "第2章 实战".into(),
                pdf_page: 4,
                ..Default::default()
            },
        ];
        write_bookmarks_and_labels(&src, &mut nodes, 1, None, true, None).unwrap();

        let post = audit_pdf(&src).unwrap();
        assert!(post.healthy, "unexpected audit issues: {:?}", post.issues);
        assert_eq!(post.bookmark_count, 3);
        assert_eq!(post.levels, vec![1, 2]);

        // Split at level 1
        let out_dir = base.join("chapters");
        let rep = split_pdf_by_level(&src, 1, Some(&out_dir)).unwrap();
        assert_eq!(rep.chapters_created, 2);
        assert_eq!(rep.files[0].source_pages, [2, 3]);
        assert_eq!(rep.files[0].page_count, 2);
        assert_eq!(rep.files[0].sub_bookmarks, 2);
        assert_eq!(rep.files[1].source_pages, [4, 5]);
        assert_eq!(rep.files[1].page_count, 2);
        assert_eq!(rep.files[1].sub_bookmarks, 1);

        // Verify chapter 1 PDF opens cleanly, has 2 pages, and shifted sub-bookmarks (P.1 & P.2)
        let (c1_out, c1_total) = get_outline(Path::new(&rep.files[0].path), None).unwrap();
        assert_eq!(c1_total, 2);
        assert_eq!(c1_out.len(), 2);
        assert_eq!(c1_out[0].level, 1);
        assert_eq!(c1_out[0].title, "第1章 引言");
        assert_eq!(c1_out[0].pdf_page, 1);
        assert_eq!(c1_out[1].level, 2);
        assert_eq!(c1_out[1].title, "1.1 背景");
        assert_eq!(c1_out[1].pdf_page, 2);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn normalize_xref_header_handles_usize_max_without_overflow() {
        let mut buf = format!("%PDF-1.4\nstartxref\n{}\n%%EOF", usize::MAX).into_bytes();
        let orig = buf.clone();
        normalize_xref_header_inplace(&mut buf);
        assert_eq!(buf, orig);
    }

    #[test]
    fn load_pdf_resilient_rejects_non_empty_user_password_pdf() {
        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "pdftools_enc_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir(&base).unwrap();
        let _guard = TempDirGuard(base.clone());
        let src = base.join("locked.pdf");
        make_test_pdf(&src);

        let mut doc = Document::load(&src).unwrap();
        let enc_dict = Dictionary::from_iter(vec![
            ("Filter", Object::Name(b"Standard".to_vec())),
            ("V", Object::Integer(1)),
            ("R", Object::Integer(2)),
            ("Length", Object::Integer(40)),
            ("P", Object::Integer(-4)),
            ("O", Object::String(vec![0u8; 32], StringFormat::Literal)),
            ("U", Object::String(vec![0u8; 32], StringFormat::Literal)),
        ]);
        let enc_id = doc.add_object(Object::Dictionary(enc_dict));
        doc.trailer.set("Encrypt", Object::Reference(enc_id));
        doc.trailer.set(
            "ID",
            Object::Array(vec![
                Object::String(vec![1u8; 16], StringFormat::Hexadecimal),
                Object::String(vec![1u8; 16], StringFormat::Hexadecimal),
            ]),
        );
        doc.save(&src).unwrap();

        let err = load_pdf_resilient(&src).unwrap_err();
        assert!(
            err.contains("已加密"),
            "expected decryption error, got: {err}"
        );
    }

    #[test]
    fn decode_pdf_string_handles_utf16le_gbk_and_pdfdoc_encoding() {
        // UTF-16LE with BOM ("第一章")
        let mut utf16le = vec![0xFF, 0xFE];
        for cu in "第一章".encode_utf16() {
            utf16le.extend_from_slice(&cu.to_le_bytes());
        }
        assert_eq!(decode_pdf_string(&utf16le), "第一章");

        // PDFDocEncoding 0x80..=0xA0 punctuation/symbols
        let doc_enc = b"Ch.1 \x84 \x8DIntro\x8E \x80 \x83 \xA010";
        assert_eq!(decode_pdf_string(doc_enc), "Ch.1 — “Intro” • … €10");

        // GBK bytes for "第一章 绪论"
        #[cfg(target_os = "windows")]
        {
            let gbk: &[u8] = &[0xB5, 0xDA, 0xD2, 0xBB, 0xD5, 0xC2, 0x20, 0xD0, 0xF7, 0xC2, 0xDB];
            assert_eq!(decode_pdf_string(gbk), "第一章 绪论");
        }
    }

    #[test]
    fn is_corrupted_text_layer_catches_gbk_latin1_mojibake_and_allows_clean_text() {
        assert!(is_corrupted_text_layer("µÚÒ»ÕÂ À´×ÔÖÐÎÄÄ¿Â¼ 1.1 Ð÷ÂÛ"));
        assert!(is_corrupted_text_layer("Chapter 1 \u{E001} Intro"));
        assert!(!is_corrupted_text_layer("第一章 绪论 1.1 研究背景与意义"));
        assert!(!is_corrupted_text_layer(
            "Überblick über die Einführung in die Grundlagen der Physik"
        ));
    }

    #[test]
    fn merge_same_line_spans_handles_founder_per_glyph_toc_header_and_english_words() {
        let pw = 500.0_f32;
        let ph = 700.0_f32;
        let mk = |text: &str, x_pt: f32, y_pt: f32, w_pt: f32, h_pt: f32| LineBox {
            text: text.to_owned(),
            x: x_pt / pw,
            y: y_pt / ph,
            w: w_pt / pw,
            h: h_pt / ph,
            page: 5,
            confidence: 1.0,
        };

        // (a) Per-glyph Founder TOC line: "1",".","1",".","2","频","域","麦","克","斯","韦","1","3"
        let toc_boxes = vec![
            mk("1", 83.8, 280.0, 9.7, 9.7),
            mk(".", 91.7, 280.0, 9.7, 9.7),
            mk("1", 94.3, 280.0, 9.7, 9.7),
            mk(".", 102.2, 280.0, 9.7, 9.7),
            mk("2", 104.8, 280.0, 9.7, 9.7),
            // Gap ~8.2pt before CJK title -> space inserted
            mk("频", 122.7, 280.2, 9.7, 9.7),
            mk("域", 132.5, 280.2, 9.7, 9.7),
            mk("麦", 142.3, 280.2, 9.7, 9.7),
            mk("克", 152.1, 280.2, 9.7, 9.7),
            mk("斯", 161.9, 280.2, 9.7, 9.7),
            mk("韦", 171.7, 280.2, 9.7, 9.7),
            // Right-aligned page number "13" separated by wide gap (>= 0.035 * pw)
            mk("1", 420.9, 280.0, 9.7, 9.7),
            mk("3", 426.2, 280.0, 9.7, 9.7),
        ];
        let merged_toc = merge_same_line_boxes(toc_boxes, pw, ph);
        assert_eq!(merged_toc.len(), 2, "expected title + detached page box: {merged_toc:?}");
        assert_eq!(merged_toc[0].text, "1.1.2 频域麦克斯韦");
        assert_eq!(merged_toc[1].text, "13");

        // (b) Per-glyph body header "8","8" -> "88" (also verify via full PDF content stream)
        let hdr_boxes = vec![
            mk("8", 68.56, 645.22, 10.61, 10.61),
            mk("8", 74.48, 645.22, 10.61, 10.61),
        ];
        let merged_hdr = merge_same_line_boxes(hdr_boxes, pw, ph);
        assert_eq!(merged_hdr.len(), 1);
        assert_eq!(merged_hdr[0].text, "88");

        // (c) English word spacing preserved: "2.1", "Vector", "Spaces" -> "2.1 Vector Spaces"
        let en_pw = 595.0_f32;
        let en_ph = 842.0_f32;
        let mk_en = |text: &str, x_pt: f32, y_pt: f32, w_pt: f32, h_pt: f32| LineBox {
            text: text.to_owned(),
            x: x_pt / en_pw,
            y: y_pt / en_ph,
            w: w_pt / en_pw,
            h: h_pt / en_ph,
            page: 3,
            confidence: 1.0,
        };
        let en_boxes = vec![
            mk_en("2.1", 72.0, 200.0, 14.0, 10.0),
            mk_en("Vector", 92.0, 200.0, 30.0, 10.0),
            mk_en("Spaces", 125.0, 200.0, 33.0, 10.0),
            mk_en("19", 510.0, 200.0, 11.0, 10.0),
        ];
        let merged_en = merge_same_line_boxes(en_boxes, en_pw, en_ph);
        assert_eq!(merged_en.len(), 2, "expected English title + detached page number: {merged_en:?}");
        assert_eq!(merged_en[0].text, "2.1 Vector Spaces");
        assert_eq!(merged_en[1].text, "19");
    }

    #[test]
    fn extract_native_page_lines_merges_per_glyph_tj_header_and_preserves_trailing_space_word() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ]));
        let resources_id = doc.add_object(Dictionary::from_iter(vec![(
            "Font",
            Object::Dictionary(Dictionary::from_iter(vec![("F1", Object::Reference(font_id))])),
        )]));
        let content = Content {
            operations: vec![
                // Per-glyph header "88" followed by an overlapping space quirk (like Founder p.100)
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(10.61)]),
                Operation::new("Td", vec![Object::Real(68.56), Object::Real(750.0)]),
                Operation::new("Tj", vec![Object::String(b"8".to_vec(), StringFormat::Literal)]),
                Operation::new("Td", vec![Object::Real(5.919), Object::Real(0.0)]),
                Operation::new("Tj", vec![Object::String(b"8".to_vec(), StringFormat::Literal)]),
                Operation::new("Td", vec![Object::Real(-5.3), Object::Real(0.0)]),
                Operation::new("Tj", vec![Object::String(b" ".to_vec(), StringFormat::Literal)]),
                Operation::new("ET", vec![]),
                // English heading with trailing-space Tj ("Chapter " + "1" + " " + "Linear Algebra")
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(10.0)]),
                Operation::new("Td", vec![Object::Real(72.0), Object::Real(600.0)]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Chapter ".to_vec(), StringFormat::Literal)],
                ),
                Operation::new("Tj", vec![Object::String(b"1".to_vec(), StringFormat::Literal)]),
                Operation::new("Tj", vec![Object::String(b" ".to_vec(), StringFormat::Literal)]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Linear".to_vec(), StringFormat::Literal)],
                ),
                Operation::new("Td", vec![Object::Real(76.0), Object::Real(0.0)]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Algebra".to_vec(), StringFormat::Literal)],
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
                Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
            ),
            ("Contents", Object::Reference(cid)),
        ]));
        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(vec![Object::Reference(pid)])),
                ("Count", Object::Integer(1)),
            ])),
        );
        let cat_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(cat_id));

        let extracted = extract_native_page_lines(&doc, &[1]);
        let lines = &extracted[&1];
        assert_eq!(lines.len(), 2, "expected 2 merged lines: {lines:?}");
        assert_eq!(lines[0].text, "88");
        assert_eq!(lines[1].text, "Chapter 1 Linear Algebra");
    }

    #[test]
    fn q_restores_tc_and_preserves_double_space_and_column_gutter() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ]));
        let resources_id = doc.add_object(Dictionary::from_iter(vec![(
            "Font",
            Object::Dictionary(Dictionary::from_iter(vec![("F1", Object::Reference(font_id))])),
        )]));
        let content = Content {
            operations: vec![
                // Line 1: q ... 0.5 Tc (dot leader) ... Q must restore Tc=0 so line 2 doesn't inflate width
                Operation::new("q", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tc", vec![Object::Real(5.0)]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(10.0)]),
                Operation::new("Td", vec![Object::Real(72.0), Object::Real(700.0)]),
                Operation::new("Tj", vec![Object::String(b"....".to_vec(), StringFormat::Literal)]),
                Operation::new("ET", vec![]),
                Operation::new("Q", vec![]),
                // Line 2: "9.7.3" followed 12pt later by "Loss" -> must preserve space (Tc restored to 0)
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(10.0)]),
                Operation::new("Td", vec![Object::Real(72.0), Object::Real(660.0)]),
                Operation::new("Tj", vec![Object::String(b"9.7.3".to_vec(), StringFormat::Literal)]),
                Operation::new("ET", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(10.0)]),
                Operation::new("Td", vec![Object::Real(102.0), Object::Real(660.0)]),
                Operation::new("Tj", vec![Object::String(b"Loss".to_vec(), StringFormat::Literal)]),
                Operation::new("ET", vec![]),
                // Line 3: Hecht-style double space `(  )` between title and inline page number + column gutter
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(11.0)]),
                Operation::new("Td", vec![Object::Real(60.0), Object::Real(620.0)]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"1.1 Prolegomenon".to_vec(), StringFormat::Literal)],
                ),
                Operation::new("ET", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(11.0)]),
                Operation::new("Td", vec![Object::Real(152.0), Object::Real(620.0)]),
                Operation::new("Tj", vec![Object::String(b"  ".to_vec(), StringFormat::Literal)]),
                Operation::new("ET", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(11.0)]),
                Operation::new("Td", vec![Object::Real(160.0), Object::Real(620.0)]),
                Operation::new("Tj", vec![Object::String(b"9".to_vec(), StringFormat::Literal)]),
                Operation::new("ET", vec![]),
                // Right column separated by 18pt gutter (< 0.035*612=21.4pt, >= 1.45*11=15.95pt)
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), Object::Real(11.0)]),
                Operation::new("Td", vec![Object::Real(185.0), Object::Real(620.0)]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Table 1".to_vec(), StringFormat::Literal)],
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
        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(vec![Object::Reference(pid)])),
                ("Count", Object::Integer(1)),
            ])),
        );
        let cat_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(cat_id));

        let extracted = extract_native_page_lines(&doc, &[1]);
        let lines = &extracted[&1];
        assert_eq!(lines.len(), 4, "expected 4 boxes (dots, 9.7.3 Loss, left col, right col): {lines:?}");
        assert_eq!(lines[1].text, "9.7.3 Loss");
        assert_eq!(lines[2].text, "1.1 Prolegomenon  9");
        assert_eq!(lines[3].text, "Table 1");
    }

    #[test]
    fn enhance_scan_contrast_darkens_faint_text_preserves_white_and_1bit() {
        // 1. Faint gray text (120) on off-white/light-gray background (230) with pure white margin (255)
        let mut faint = GrayImage::from_pixel(100, 100, image::Luma([230u8]));
        for y in 10..20 {
            for x in 10..50 {
                faint.put_pixel(x, y, image::Luma([120u8]));
            }
        }
        for x in 0..100 {
            faint.put_pixel(x, 0, image::Luma([255u8]));
        }
        let mut faint_dyn = DynamicImage::ImageLuma8(faint);
        enhance_scan_contrast_inplace(&mut faint_dyn);
        let out_faint = faint_dyn.as_luma8().unwrap();
        let ink = out_faint.get_pixel(20, 15).0[0];
        let paper = out_faint.get_pixel(80, 80).0[0];
        let white = out_faint.get_pixel(50, 0).0[0];
        assert!(ink <= 15, "faint ink 120 should be darkened near black, got {ink}");
        assert_eq!(paper, 255, "light paper background 230 should stretch to clean white");
        assert_eq!(white, 255, "pure white 255 must stay 255");

        // 2. Grayscale anti-aliased scan (p1=20, midtones=128, background=255) -> gamma 1.6 darkening
        let mut aa = GrayImage::from_pixel(100, 100, image::Luma([255u8]));
        for y in 10..14 {
            for x in 0..100 {
                aa.put_pixel(x, y, image::Luma([20u8]));
            }
        }
        for y in 20..25 {
            for x in 0..100 {
                aa.put_pixel(x, y, image::Luma([128u8]));
            }
        }
        let mut aa_dyn = DynamicImage::ImageLuma8(aa);
        enhance_scan_contrast_inplace(&mut aa_dyn);
        let out_aa = aa_dyn.as_luma8().unwrap();
        let stroke = out_aa.get_pixel(50, 22).0[0];
        assert!(
            stroke < 100 && stroke > 60,
            "anti-aliased midtone 128 should darken via gamma=1.6 (~84), got {stroke}"
        );
        assert_eq!(out_aa.get_pixel(50, 80).0[0], 255);

        // 3. Pure 1-bit black (0) & white (255) image stays untouched
        let mut bin = GrayImage::from_pixel(100, 100, image::Luma([255u8]));
        for y in 10..20 {
            for x in 10..50 {
                bin.put_pixel(x, y, image::Luma([0u8]));
            }
        }
        let mut bin_dyn = DynamicImage::ImageLuma8(bin);
        enhance_scan_contrast_inplace(&mut bin_dyn);
        let out_bin = bin_dyn.as_luma8().unwrap();
        assert_eq!(out_bin.get_pixel(20, 15).0[0], 0);
        assert_eq!(out_bin.get_pixel(80, 80).0[0], 255);
    }

    #[test]
    fn corner_illustration_with_text_is_not_mistaken_for_full_page_scan() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        // Build a valid 600x600 JPEG stream
        let mut jpeg_bytes = Vec::new();
        let img = RgbImage::from_pixel(600, 600, image::Rgb([240, 240, 240]));
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut jpeg_bytes), ImageFormat::Jpeg)
            .unwrap();
        let img_id = doc.add_object(Stream::new(
            Dictionary::from_iter(vec![
                ("Type", Object::Name(b"XObject".to_vec())),
                ("Subtype", Object::Name(b"Image".to_vec())),
                ("Width", Object::Integer(600)),
                ("Height", Object::Integer(600)),
                ("ColorSpace", Object::Name(b"DeviceRGB".to_vec())),
                ("BitsPerComponent", Object::Integer(8)),
                ("Filter", Object::Name(b"DCTDecode".to_vec())),
            ]),
            jpeg_bytes.clone(),
        ));
        let font_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Font".to_vec())),
            ("Subtype", Object::Name(b"Type1".to_vec())),
            ("BaseFont", Object::Name(b"Helvetica".to_vec())),
        ]));
        let res_id = doc.add_object(Dictionary::from_iter(vec![
            (
                "XObject",
                Object::Dictionary(Dictionary::from_iter(vec![(
                    "Im1",
                    Object::Reference(img_id),
                )])),
            ),
            (
                "Font",
                Object::Dictionary(Dictionary::from_iter(vec![(
                    "F1",
                    Object::Reference(font_id),
                )])),
            ),
        ]));

        // Page 1: 600x600 corner figure (150x150 pt) + visible body text -> MUST NOT direct-extract
        let c1 = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![150.into(), 0.into(), 0.into(), 150.into(), 400.into(), 600.into()],
                ),
                Operation::new("Do", vec![Object::Name(b"Im1".to_vec())]),
                Operation::new("Q", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 12.into()]),
                Operation::new("Td", vec![72.into(), 700.into()]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Visible body paragraph".to_vec(), StringFormat::Literal)],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let c1_id = doc.add_object(Stream::new(Dictionary::new(), c1.encode().unwrap()));
        let p1_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Page".to_vec())),
            ("Parent", Object::Reference(pages_id)),
            ("MediaBox", Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()])),
            ("Resources", Object::Reference(res_id)),
            ("Contents", Object::Reference(c1_id)),
        ]));

        // Page 2: 600x600 full-page scan (595x842 pt) with invisible 3 Tr OCR overlay -> MUST direct-extract
        let c2 = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![595.into(), 0.into(), 0.into(), 842.into(), 0.into(), 0.into()],
                ),
                Operation::new("Do", vec![Object::Name(b"Im1".to_vec())]),
                Operation::new("Q", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tr", vec![3.into()]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 12.into()]),
                Operation::new(
                    "Tj",
                    vec![Object::String(b"Invisible OCR layer".to_vec(), StringFormat::Literal)],
                ),
                Operation::new("ET", vec![]),
            ],
        };
        let c2_id = doc.add_object(Stream::new(Dictionary::new(), c2.encode().unwrap()));
        let p2_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Page".to_vec())),
            ("Parent", Object::Reference(pages_id)),
            ("MediaBox", Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()])),
            ("Resources", Object::Reference(res_id)),
            ("Contents", Object::Reference(c2_id)),
        ]));

        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Count", Object::Integer(2)),
                ("Kids", Object::Array(vec![Object::Reference(p1_id), Object::Reference(p2_id)])),
            ])),
        );
        let cat_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Catalog".to_vec())),
            ("Pages", Object::Reference(pages_id)),
        ]));
        doc.trailer.set("Root", Object::Reference(cat_id));

        let pdf = PdfDoc::from_document(doc, PathBuf::new());
        assert!(
            pdf.try_get_raw_full_page_jpeg(1).is_none(),
            "corner illustration + body text must not bypass OS rasterizer"
        );
        assert!(try_extract_direct_page_image(&pdf, 1).is_err());

        assert!(
            pdf.try_get_raw_full_page_jpeg(2).is_some(),
            "full-page scan with invisible 3 Tr OCR text should keep fast JPEG passthrough"
        );
        assert!(try_extract_direct_page_image(&pdf, 2).is_ok());
    }
}
