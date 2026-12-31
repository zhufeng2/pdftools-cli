#![cfg(target_os = "macos")]

use crate::models::{Roi, FULL_PAGE_ROI};
use image::{DynamicImage, RgbImage};
use std::collections::VecDeque;
use std::f64::consts::{FRAC_PI_2, PI};
use std::ffi::{c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;

const K_CG_PDF_MEDIA_BOX: i32 = 0;
const K_CG_PDF_CROP_BOX: i32 = 1;
const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
const K_CG_INTERPOLATION_HIGH: i32 = 3;
const MAC_RENDER_POOL_WORKERS: usize = 4;
const MAX_BITMAP_SIDE: f64 = 4096.0;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void,
        buffer: *const u8,
        buf_len: isize,
        is_directory: u8,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPDFDocumentCreateWithURL(url: *const c_void) -> *const c_void;
    fn CGPDFDocumentRelease(document: *const c_void);
    fn CGPDFDocumentIsEncrypted(document: *const c_void) -> bool;
    fn CGPDFDocumentUnlockWithPassword(document: *const c_void, password: *const c_char) -> bool;
    fn CGPDFDocumentGetNumberOfPages(document: *const c_void) -> usize;
    fn CGPDFDocumentGetPage(document: *const c_void, page_number: usize) -> *const c_void;
    fn CGPDFPageGetBoxRect(page: *const c_void, box_type: i32) -> CGRect;
    fn CGPDFPageGetRotationAngle(page: *const c_void) -> c_int;
    fn CGColorSpaceCreateDeviceRGB() -> *const c_void;
    fn CGColorSpaceRelease(space: *const c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *const c_void,
        bitmap_info: u32,
    ) -> *const c_void;
    fn CGContextRelease(c: *const c_void);
    fn CGContextSaveGState(c: *const c_void);
    fn CGContextRestoreGState(c: *const c_void);
    fn CGContextSetRGBFillColor(c: *const c_void, red: f64, green: f64, blue: f64, alpha: f64);
    fn CGContextFillRect(c: *const c_void, rect: CGRect);
    fn CGContextClipToRect(c: *const c_void, rect: CGRect);
    fn CGContextTranslateCTM(c: *const c_void, tx: f64, ty: f64);
    fn CGContextScaleCTM(c: *const c_void, sx: f64, sy: f64);
    fn CGContextRotateCTM(c: *const c_void, angle: f64);
    fn CGContextSetInterpolationQuality(c: *const c_void, quality: i32);
    fn CGContextSetShouldAntialias(c: *const c_void, should_antialias: bool);
    fn CGContextSetShouldSmoothFonts(c: *const c_void, should_smooth_fonts: bool);
    fn CGContextDrawPDFPage(c: *const c_void, page: *const c_void);
}

struct CfUrl(*const c_void);

impl Drop for CfUrl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

struct CgPdfDoc(*const c_void);

impl Drop for CgPdfDoc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CGPDFDocumentRelease(self.0) };
        }
    }
}

struct CgColorSpace(*const c_void);

impl Drop for CgColorSpace {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CGColorSpaceRelease(self.0) };
        }
    }
}

struct CgContext(*const c_void);

impl Drop for CgContext {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CGContextRelease(self.0) };
        }
    }
}

unsafe fn open_cg_pdf_document(path: &Path) -> Result<CgPdfDoc, String> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() {
        return Err("CoreGraphics PDF 路径为空".to_owned());
    }
    let url_raw = CFURLCreateFromFileSystemRepresentation(
        std::ptr::null(),
        bytes.as_ptr(),
        bytes.len() as isize,
        0,
    );
    if url_raw.is_null() {
        return Err(format!("无法创建 CoreFoundation URL: {}", path.display()));
    }
    let url = CfUrl(url_raw);

    let doc_raw = CGPDFDocumentCreateWithURL(url.0);
    if doc_raw.is_null() {
        return Err(format!("CGPDFDocumentCreateWithURL 失败: {}", path.display()));
    }
    let doc = CgPdfDoc(doc_raw);

    if CGPDFDocumentIsEncrypted(doc.0) {
        let empty = b"\0";
        if !CGPDFDocumentUnlockWithPassword(doc.0, empty.as_ptr().cast::<c_char>()) {
            return Err(format!(
                "CoreGraphics 无法以空密码解密 PDF: {}",
                path.display()
            ));
        }
    }
    Ok(doc)
}

#[derive(Clone, Copy, Debug)]
struct RenderGeometry {
    roi_left_px: f64,
    roi_bottom_px: f64,
    scale: f64,
    dest_w: usize,
    dest_h: usize,
    clip_w_px: f64,
    clip_h_px: f64,
}

fn is_valid_page_box(b: CGRect) -> bool {
    b.size.width.is_finite()
        && b.size.height.is_finite()
        && b.size.width > 0.0
        && b.size.height > 0.0
}

fn select_page_box(crop_box: CGRect, media_box: CGRect) -> CGRect {
    if is_valid_page_box(crop_box) {
        crop_box
    } else if is_valid_page_box(media_box) {
        media_box
    } else {
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: 612.0,
                height: 792.0,
            },
        }
    }
}

fn compute_render_geometry(
    page_box: CGRect,
    rot: i32,
    roi: Option<Roi>,
    target_max_side: u32,
) -> Result<RenderGeometry, String> {
    let (disp_w, disp_h) = if rot == 90 || rot == 270 {
        (page_box.size.height, page_box.size.width)
    } else {
        (page_box.size.width, page_box.size.height)
    };

    let eff_roi = roi.filter(|&r| r != FULL_PAGE_ROI);
    let (roi_x0, roi_y0, roi_w, roi_h) = if let Some((rx0, ry0, rx1, ry1)) = eff_roi {
        if !rx0.is_finite() || !ry0.is_finite() || !rx1.is_finite() || !ry1.is_finite() {
            return Err("CoreGraphics ROI 坐标包含非有限值 (NaN/Inf)".to_owned());
        }
        let nx0 = (rx0 as f64).clamp(0.0, 1.0);
        let ny0 = (ry0 as f64).clamp(0.0, 1.0);
        let nx1 = (rx1 as f64).clamp(0.0, 1.0);
        let ny1 = (ry1 as f64).clamp(0.0, 1.0);
        let x0 = nx0 * disp_w;
        let y0 = ny0 * disp_h;
        let rw = (nx1 * disp_w) - x0;
        let rh = (ny1 * disp_h) - y0;
        if !(rw > 0.0 && rh > 0.0) {
            return Err(format!(
                "CoreGraphics ROI 区域无效: ({rx0}, {ry0}, {rx1}, {ry1})"
            ));
        }
        (x0, y0, rw, rh)
    } else {
        (0.0, 0.0, disp_w, disp_h)
    };

    // Scale relative to full page dimension so SourceRect ROI strips match full-page DPI,
    // capped so the rendered ROI never exceeds MAX_BITMAP_SIDE without losing aspect ratio.
    let page_max_dim = disp_w.max(disp_h);
    let base_scale = (target_max_side as f64 / page_max_dim).clamp(0.4, 4.0);
    let max_roi_scale = (MAX_BITMAP_SIDE / roi_w).min(MAX_BITMAP_SIDE / roi_h);
    let scale = base_scale.min(max_roi_scale);
    if !scale.is_finite() || scale <= 0.0 {
        return Err("CoreGraphics 渲染缩放比例无效".to_owned());
    }

    let raw_w_px = roi_w * scale;
    let raw_h_px = roi_h * scale;
    let dest_w = raw_w_px.ceil().clamp(1.0, MAX_BITMAP_SIDE) as usize;
    let dest_h = raw_h_px.ceil().clamp(1.0, MAX_BITMAP_SIDE) as usize;
    let clip_w_px = raw_w_px.min(dest_w as f64);
    let clip_h_px = raw_h_px.min(dest_h as f64);
    let roi_left_px = roi_x0 * scale;
    let roi_bottom_px = (disp_h - (roi_y0 + roi_h)).max(0.0) * scale;

    Ok(RenderGeometry {
        roi_left_px,
        roi_bottom_px,
        scale,
        dest_w,
        dest_h,
        clip_w_px,
        clip_h_px,
    })
}

unsafe fn render_page_on_doc(
    pdf_doc: &CgPdfDoc,
    page_num_1based: usize,
    roi: Option<Roi>,
    target_max_side: u32,
) -> Result<DynamicImage, String> {
    let num_pages = CGPDFDocumentGetNumberOfPages(pdf_doc.0);
    if page_num_1based < 1 || page_num_1based > num_pages {
        return Err(format!(
            "CoreGraphics 页码越界: {page_num_1based} (1..{num_pages})"
        ));
    }

    let page = CGPDFDocumentGetPage(pdf_doc.0, page_num_1based);
    if page.is_null() {
        return Err(format!("CGPDFDocumentGetPage({page_num_1based}) 返回空指针"));
    }

    let crop_box = CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX);
    let media_box = if is_valid_page_box(crop_box) {
        crop_box
    } else {
        CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX)
    };
    let page_box = select_page_box(crop_box, media_box);

    let rot = CGPDFPageGetRotationAngle(page).rem_euclid(360);
    let geom = compute_render_geometry(page_box, rot, roi, target_max_side)?;
    let dest_w = geom.dest_w;
    let dest_h = geom.dest_h;

    let bytes_per_row = dest_w
        .checked_mul(4)
        .ok_or_else(|| "CoreGraphics 位图行字节数溢出".to_owned())?;
    let total_bytes = bytes_per_row
        .checked_mul(dest_h)
        .ok_or_else(|| "CoreGraphics 位图缓冲区大小溢出".to_owned())?;
    let mut rgba = vec![255u8; total_bytes];

    let cs_raw = CGColorSpaceCreateDeviceRGB();
    if cs_raw.is_null() {
        return Err("CGColorSpaceCreateDeviceRGB 失败".to_owned());
    }
    let color_space = CgColorSpace(cs_raw);

    let ctx_raw = CGBitmapContextCreate(
        rgba.as_mut_ptr().cast::<c_void>(),
        dest_w,
        dest_h,
        8,
        bytes_per_row,
        color_space.0,
        K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
    );
    if ctx_raw.is_null() {
        return Err(format!(
            "CGBitmapContextCreate 失败 ({dest_w}x{dest_h})"
        ));
    }
    let ctx = CgContext(ctx_raw);

    // Fill crisp opaque white background before drawing the PDF page
    CGContextSetRGBFillColor(ctx.0, 1.0, 1.0, 1.0, 1.0);
    CGContextFillRect(
        ctx.0,
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: dest_w as f64,
                height: dest_h as f64,
            },
        },
    );
    CGContextSetInterpolationQuality(ctx.0, K_CG_INTERPOLATION_HIGH);
    CGContextSetShouldAntialias(ctx.0, true);
    CGContextSetShouldSmoothFonts(ctx.0, true);

    // Map top-down ROI in upright page points onto bottom-left CGBitmapContext pixels,
    // clipping strictly to the exact requested ROI pixel extent.
    CGContextSaveGState(ctx.0);
    CGContextClipToRect(
        ctx.0,
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: geom.clip_w_px,
                height: geom.clip_h_px,
            },
        },
    );
    CGContextTranslateCTM(ctx.0, -geom.roi_left_px, -geom.roi_bottom_px);
    CGContextScaleCTM(ctx.0, geom.scale, geom.scale);
    match rot {
        90 => {
            CGContextTranslateCTM(ctx.0, 0.0, page_box.size.width);
            CGContextRotateCTM(ctx.0, -FRAC_PI_2);
        }
        180 => {
            CGContextTranslateCTM(ctx.0, page_box.size.width, page_box.size.height);
            CGContextRotateCTM(ctx.0, PI);
        }
        270 => {
            CGContextTranslateCTM(ctx.0, page_box.size.height, 0.0);
            CGContextRotateCTM(ctx.0, FRAC_PI_2);
        }
        _ => {}
    }
    CGContextTranslateCTM(ctx.0, -page_box.origin.x, -page_box.origin.y);
    CGContextClipToRect(ctx.0, page_box);
    CGContextDrawPDFPage(ctx.0, page);
    CGContextRestoreGState(ctx.0);

    // Release CGContext before reading the backing RGBA buffer
    drop(ctx);
    drop(color_space);

    let mut rgb = Vec::with_capacity(dest_w * dest_h * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    RgbImage::from_raw(dest_w as u32, dest_h as u32, rgb)
        .map(DynamicImage::ImageRgb8)
        .ok_or_else(|| "构造 CoreGraphics RgbImage 失败".to_owned())
}

struct RenderReq {
    page_num_1based: usize,
    roi: Option<Roi>,
    target_max_side: u32,
    reply: mpsc::SyncSender<Result<DynamicImage, String>>,
}

struct PoolQueue {
    tasks: VecDeque<RenderReq>,
    shutdown: bool,
}

struct WorkerPool {
    shared: Arc<(Mutex<PoolQueue>, Condvar)>,
    workers: Vec<thread::JoinHandle<()>>,
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            if let Ok(mut q) = lock.lock() {
                q.shutdown = true;
                cv.notify_all();
            }
        }
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
    }
}

/// Thread-safe lazy macOS-native PDF page rasterizer pool using built-in `CoreGraphics` +
/// `CoreFoundation` frameworks (`CGPDFDocument` / `CGBitmapContext`).
///
/// Mirrors `WinPdfRenderer`: runs a pool of independent worker threads (each owning its own
/// read-only `CGPDFDocumentRef`) so concurrent OCR prep and preview render pages in true
/// parallel with zero external crates and zero binary bloat.
pub struct MacPdfRenderer {
    path: PathBuf,
    pool: Mutex<Option<WorkerPool>>,
}

impl MacPdfRenderer {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            pool: Mutex::new(None),
        }
    }

    fn ensure_pool(&self) -> Result<Arc<(Mutex<PoolQueue>, Condvar)>, String> {
        let mut guard = self.pool.lock().map_err(|_| "渲染池锁异常".to_owned())?;
        if let Some(pool) = guard.as_ref() {
            return Ok(Arc::clone(&pool.shared));
        }

        let shared = Arc::new((
            Mutex::new(PoolQueue {
                tasks: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));

        let n_workers = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, MAC_RENDER_POOL_WORKERS))
            .unwrap_or(MAC_RENDER_POOL_WORKERS);

        let mut init_rxs = Vec::with_capacity(n_workers);
        // Construct WorkerPool upfront so Drop shuts down and joins any already-spawned
        // workers if a subsequent thread spawn fails or initialization aborts.
        let mut pool = WorkerPool {
            shared: Arc::clone(&shared),
            workers: Vec::with_capacity(n_workers),
        };
        let mut first_err: Option<String> = None;

        for worker_idx in 0..n_workers {
            let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
            let pdf_path = self.path.clone();
            let q_shared = Arc::clone(&shared);
            let spawn_res = thread::Builder::new()
                .name(format!("cgpdf-worker-{worker_idx}"))
                .spawn(move || {
                    let pdf_doc = match unsafe { open_cg_pdf_document(&pdf_path) } {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = init_tx.send(Err(e));
                            return;
                        }
                    };
                    let _ = init_tx.send(Ok(()));

                    let (lock, cv) = &*q_shared;
                    loop {
                        let req = {
                            let Ok(mut q) = lock.lock() else {
                                break;
                            };
                            while q.tasks.is_empty() && !q.shutdown {
                                let Ok(next_q) = cv.wait(q) else {
                                    return;
                                };
                                q = next_q;
                            }
                            if let Some(r) = q.tasks.pop_front() {
                                r
                            } else {
                                break;
                            }
                        };
                        let res = unsafe {
                            render_page_on_doc(
                                &pdf_doc,
                                req.page_num_1based,
                                req.roi,
                                req.target_max_side,
                            )
                        };
                        let _ = req.reply.send(res);
                    }
                    drop(pdf_doc);
                });

            match spawn_res {
                Ok(handle) => {
                    pool.workers.push(handle);
                    init_rxs.push(init_rx);
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(format!("创建 CoreGraphics 渲染线程失败: {e}"));
                    }
                    break;
                }
            }
        }

        let mut ok_count = 0usize;
        for rx in init_rxs {
            match rx.recv() {
                Ok(Ok(())) => ok_count += 1,
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(_) => {
                    if first_err.is_none() {
                        first_err = Some("CoreGraphics 渲染线程初始化异常退出".to_owned());
                    }
                }
            }
        }
        if ok_count == 0 {
            drop(pool);
            return Err(first_err.unwrap_or_else(|| "CoreGraphics PDF 初始化失败".to_owned()));
        }

        *guard = Some(pool);
        Ok(shared)
    }

    pub fn render_page_roi(
        &self,
        page_num_1based: usize,
        roi: Option<Roi>,
        target_max_side: u32,
    ) -> Result<DynamicImage, String> {
        if page_num_1based < 1 {
            return Err(format!("无效页码: {page_num_1based}"));
        }
        let shared = self.ensure_pool()?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        {
            let (lock, cv) = &*shared;
            let mut q = lock.lock().map_err(|_| "渲染队列锁异常".to_owned())?;
            if q.shutdown {
                return Err("CoreGraphics 渲染池已关闭".to_owned());
            }
            q.tasks.push_back(RenderReq {
                page_num_1based,
                roi,
                target_max_side,
                reply: reply_tx,
            });
            cv.notify_one();
        }
        reply_rx
            .recv()
            .map_err(|_| "CoreGraphics 未返回渲染结果".to_owned())?
    }

    pub fn render_page(
        &self,
        page_num_1based: usize,
        target_max_side: u32,
    ) -> Result<DynamicImage, String> {
        self.render_page_roi(page_num_1based, None, target_max_side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: f64, h: f64) -> CGRect {
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: w,
                height: h,
            },
        }
    }

    #[test]
    fn small_roi_does_not_inflate_bitmap_or_clip_bounds() {
        let g = compute_render_geometry(
            rect(1024.0, 1024.0),
            0,
            Some((0.25, 0.25, 0.25 + 8.0 / 1024.0, 0.25 + 8.0 / 1024.0)),
            1024,
        )
        .expect("valid 8pt ROI");
        assert_eq!(g.dest_w, 8);
        assert_eq!(g.dest_h, 8);
        assert!((g.clip_w_px - 8.0).abs() < 1e-6);
        assert!((g.clip_h_px - 8.0).abs() < 1e-6);

        // Fractional pixel extent (8.25px) must ceil to 9px so coverage is never truncated.
        let gf = compute_render_geometry(
            rect(1024.0, 1024.0),
            0,
            Some((0.25, 0.25, 0.25 + 8.25 / 1024.0, 0.25 + 8.25 / 1024.0)),
            1024,
        )
        .expect("valid 8.25pt ROI");
        assert_eq!(gf.dest_w, 9);
        assert_eq!(gf.dest_h, 9);
        assert!((gf.clip_w_px - 8.25).abs() < 1e-4);
        assert!((gf.clip_h_px - 8.25).abs() < 1e-4);
    }

    #[test]
    fn subpoint_roi_preserves_fractional_extent() {
        let g = compute_render_geometry(
            rect(512.0, 512.0),
            0,
            Some((0.5, 0.0, 0.5 + 0.5 / 512.0, 0.5)),
            512,
        )
        .expect("valid 0.5pt ROI");
        assert_eq!(g.dest_w, 1);
        assert!((g.clip_w_px - 0.5).abs() < 1e-6);
    }

    #[test]
    fn nan_and_empty_rois_are_rejected() {
        assert!(compute_render_geometry(rect(612.0, 792.0), 0, Some((f32::NAN, 0.0, 1.0, 1.0)), 1000).is_err());
        assert!(compute_render_geometry(rect(612.0, 792.0), 0, Some((0.5, 0.0, 0.5, 1.0)), 1000).is_err());
        assert!(compute_render_geometry(rect(612.0, 792.0), 0, Some((0.8, 0.0, 0.2, 1.0)), 1000).is_err());
    }

    #[test]
    fn positive_one_point_crop_box_is_preserved() {
        let crop = rect(1.0, 1.0);
        let media = rect(612.0, 792.0);
        let chosen = select_page_box(crop, media);
        assert_eq!(chosen.size.width, 1.0);
        assert_eq!(chosen.size.height, 1.0);

        let fallback = select_page_box(rect(0.0, 10.0), media);
        assert_eq!(fallback.size.width, 612.0);
        assert_eq!(fallback.size.height, 792.0);
    }
}
