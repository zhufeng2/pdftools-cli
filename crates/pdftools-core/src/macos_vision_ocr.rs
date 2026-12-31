#![cfg(target_os = "macos")]

use crate::models::{LineBox, Roi, FULL_PAGE_ROI};
use crate::ocr::OcrBackend;
use crate::pdf_io::{enhance_scan_contrast_inplace, PdfDoc};
use image::DynamicImage;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

extern "C" {
    fn pdftools_macos_vision_ocr_rgba(
        rgba: *const u8,
        width: usize,
        height: usize,
        fast: c_int,
        err_out: *mut *mut c_char,
    ) -> *mut c_char;
    fn pdftools_macos_vision_free(ptr: *mut c_char);
}

#[derive(Deserialize)]
struct VisionLine {
    text: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    confidence: f32,
}

fn crop_roi_image(img: &DynamicImage, roi: Roi) -> DynamicImage {
    if roi == FULL_PAGE_ROI {
        return img.clone();
    }
    let iw = img.width().max(1);
    let ih = img.height().max(1);
    let x0 = ((roi.0.clamp(0.0, 1.0) * iw as f32) as u32).min(iw.saturating_sub(1));
    let y0 = ((roi.1.clamp(0.0, 1.0) * ih as f32) as u32).min(ih.saturating_sub(1));
    let x1 = ((roi.2.clamp(0.0, 1.0) * iw as f32).ceil() as u32).clamp(x0 + 1, iw);
    let y1 = ((roi.3.clamp(0.0, 1.0) * ih as f32).ceil() as u32).clamp(y0 + 1, ih);
    img.crop_imm(x0, y0, x1 - x0, y1 - y0)
}

fn recognize_image_vision(
    img: &DynamicImage,
    page: usize,
    roi: Roi,
    fast: bool,
) -> Result<Vec<LineBox>, String> {
    let mut enhanced = img.clone();
    enhance_scan_contrast_inplace(&mut enhanced);
    let rgba = enhanced.to_rgba8();
    let w = rgba.width() as usize;
    let h = rgba.height() as usize;
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    let mut err_ptr: *mut c_char = std::ptr::null_mut();
    let json_ptr = unsafe {
        pdftools_macos_vision_ocr_rgba(
            rgba.as_raw().as_ptr(),
            w,
            h,
            c_int::from(fast),
            &mut err_ptr,
        )
    };
    if json_ptr.is_null() {
        let msg = if err_ptr.is_null() {
            "Apple Vision OCR 失败".to_owned()
        } else {
            let s = unsafe { CStr::from_ptr(err_ptr) }
                .to_string_lossy()
                .into_owned();
            unsafe { pdftools_macos_vision_free(err_ptr) };
            s
        };
        return Err(msg);
    }

    let json_str = unsafe { CStr::from_ptr(json_ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { pdftools_macos_vision_free(json_ptr) };
    if !err_ptr.is_null() {
        unsafe { pdftools_macos_vision_free(err_ptr) };
    }

    let items: Vec<VisionLine> = serde_json::from_str(&json_str)
        .map_err(|e| format!("解析 Apple Vision OCR 结果失败: {e}"))?;

    let (rx0, ry0, rx1, ry1) = roi;
    let rw = (rx1 - rx0).max(1e-6);
    let rh = (ry1 - ry0).max(1e-6);
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = item.text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        out.push(LineBox {
            text,
            x: (rx0 + item.x.clamp(0.0, 1.0) * rw).clamp(0.0, 1.0),
            y: (ry0 + item.y.clamp(0.0, 1.0) * rh).clamp(0.0, 1.0),
            w: (item.w.clamp(0.0, 1.0) * rw).clamp(0.0, 1.0),
            h: (item.h.clamp(0.0, 1.0) * rh).clamp(0.0, 1.0),
            page,
            confidence: item.confidence,
        });
    }
    out.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    Ok(out)
}

/// Built-in macOS 12+ zero-dependency OCR backend using Apple's `Vision.framework`
/// (`VNRecognizeTextRequest` with `zh-Hans`, `zh-Hant`, `en-US` support).
pub struct AppleVisionOcrBackend {
    cancel: Option<Arc<AtomicBool>>,
}

impl AppleVisionOcrBackend {
    pub fn new(cancel: Option<Arc<AtomicBool>>) -> Self {
        Self { cancel }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

impl OcrBackend for AppleVisionOcrBackend {
    fn name(&self) -> &str {
        "apple_vision"
    }

    fn is_available(&self) -> bool {
        true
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
        let render_side = if fast { 1024 } else { 1400 };
        let single_sub_roi = eff_rois.len() == 1 && eff_rois[0] != FULL_PAGE_ROI;

        let mut out: HashMap<usize, Vec<LineBox>> = HashMap::new();
        for &p in pages {
            if self.is_cancelled() {
                return Err("已取消识别".to_owned());
            }
            if single_sub_roi {
                let roi = eff_rois[0];
                if let Some(roi_res) = doc.try_render_page_roi_direct(p, roi, render_side) {
                    let roi_img = roi_res?;
                    let boxes = recognize_image_vision(&roi_img, p, roi, fast)?;
                    out.insert(p, boxes);
                    continue;
                }
            }
            let page_img = doc.render_page_image_cached_sized(p, render_side)?;
            let mut page_boxes = Vec::new();
            for &roi in &eff_rois {
                if self.is_cancelled() {
                    return Err("已取消识别".to_owned());
                }
                let cropped = crop_roi_image(&page_img, roi);
                page_boxes.extend(recognize_image_vision(&cropped, p, roi, fast)?);
            }
            page_boxes.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
            out.insert(p, page_boxes);
        }
        Ok(out)
    }
}
