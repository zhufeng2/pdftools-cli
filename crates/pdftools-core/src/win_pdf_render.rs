#![cfg(target_os = "windows")]

use crate::models::{Roi, FULL_PAGE_ROI};
use image::{DynamicImage, RgbImage};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type HResult = i32;
type HString = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

impl Guid {
    const fn from_u128(v: u128) -> Self {
        let b = v.to_be_bytes();
        Self {
            data1: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            data2: u16::from_be_bytes([b[4], b[5]]),
            data3: u16::from_be_bytes([b[6], b[7]]),
            data4: [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinSize {
    width: f32,
    height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinRect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

// Verified WinRT / COM IIDs from Windows.Data.Pdf / Windows.Foundation / Windows.Storage.Streams
const IID_IPDF_DOCUMENT_STATICS: Guid = Guid::from_u128(0x433a0b5f_c007_4788_90f2_08143d922599);
const IID_IPDF_PAGE_RENDER_OPTIONS: Guid = Guid::from_u128(0x3c98056f_b7cf_4c29_9a04_52d90267f425);
const IID_IRANDOM_ACCESS_STREAM: Guid = Guid::from_u128(0x905a0fe1_bc53_11df_8c49_001e4fc686da);
const IID_IASYNC_INFO: Guid = Guid::from_u128(0x00000036_0000_0000_c000_000000000046);
const IID_ICLOSABLE: Guid = Guid::from_u128(0x30d5a829_7fa4_4026_83bb_d75bae4ea99e);
const IID_ISTREAM: Guid = Guid::from_u128(0x0000000c_0000_0000_c000_000000000046);
const BMP_ENCODER_ID: Guid = Guid::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782);

const RO_INIT_MULTITHREADED: i32 = 1;
const FILE_ACCESS_MODE_READ: u32 = 0;
const WIN_RENDER_POOL_WORKERS: usize = 4;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
}

type FnRoInitialize = unsafe extern "system" fn(i32) -> HResult;
type FnWindowsCreateString = unsafe extern "system" fn(*const u16, u32, *mut HString) -> HResult;
type FnWindowsDeleteString = unsafe extern "system" fn(HString) -> HResult;
type FnRoGetActivationFactory =
    unsafe extern "system" fn(HString, *const Guid, *mut *mut c_void) -> HResult;
type FnRoActivateInstance = unsafe extern "system" fn(HString, *mut *mut c_void) -> HResult;
type FnCreateRandomAccessStreamOnFile =
    unsafe extern "system" fn(*const u16, u32, *const Guid, *mut *mut c_void) -> HResult;
type FnCreateStreamOverRandomAccessStream =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult;

struct WinRtApi {
    ro_initialize: FnRoInitialize,
    win_create_string: FnWindowsCreateString,
    win_delete_string: FnWindowsDeleteString,
    ro_get_activation_factory: FnRoGetActivationFactory,
    ro_activate_instance: FnRoActivateInstance,
    create_ras_on_file: FnCreateRandomAccessStreamOnFile,
    create_stream_over_ras: FnCreateStreamOverRandomAccessStream,
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

unsafe fn load_proc<T>(module: *mut c_void, name: &[u8]) -> Result<T, String> {
    let p = GetProcAddress(module, name.as_ptr());
    if p.is_null() {
        return Err(format!(
            "GetProcAddress 失败: {}",
            String::from_utf8_lossy(name)
        ));
    }
    Ok(std::mem::transmute_copy(&p))
}

impl WinRtApi {
    fn load() -> Result<Self, String> {
        unsafe {
            let combase = LoadLibraryW(wide_z("combase.dll").as_ptr());
            if combase.is_null() {
                return Err("无法加载 combase.dll".to_owned());
            }
            let shcore = LoadLibraryW(wide_z("shcore.dll").as_ptr());
            if shcore.is_null() {
                return Err("无法加载 shcore.dll".to_owned());
            }
            Ok(Self {
                ro_initialize: load_proc(combase, b"RoInitialize\0")?,
                win_create_string: load_proc(combase, b"WindowsCreateString\0")?,
                win_delete_string: load_proc(combase, b"WindowsDeleteString\0")?,
                ro_get_activation_factory: load_proc(combase, b"RoGetActivationFactory\0")?,
                ro_activate_instance: load_proc(combase, b"RoActivateInstance\0")?,
                create_ras_on_file: load_proc(shcore, b"CreateRandomAccessStreamOnFile\0")?,
                create_stream_over_ras: load_proc(
                    shcore,
                    b"CreateStreamOverRandomAccessStream\0",
                )?,
            })
        }
    }

    unsafe fn make_hstring(&self, s: &str) -> Result<HString, String> {
        let u16s: Vec<u16> = s.encode_utf16().collect();
        let mut hs: HString = std::ptr::null_mut();
        let hr = (self.win_create_string)(u16s.as_ptr(), u16s.len() as u32, &mut hs);
        if hr < 0 {
            return Err(format!("WindowsCreateString 失败: 0x{:08x}", hr as u32));
        }
        Ok(hs)
    }

    unsafe fn delete_hstring(&self, hs: HString) {
        if !hs.is_null() {
            let _ = (self.win_delete_string)(hs);
        }
    }
}

struct ComPtr(*mut c_void);

impl ComPtr {
    #[inline]
    fn as_ptr(&self) -> *mut c_void {
        self.0
    }

    #[inline]
    unsafe fn vtable(&self) -> *const *const c_void {
        *(self.0 as *const *const *const c_void)
    }

    unsafe fn query_interface(&self, iid: &Guid) -> Result<ComPtr, String> {
        type FnQi = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult;
        let qi: FnQi = std::mem::transmute(*self.vtable());
        let mut out: *mut c_void = std::ptr::null_mut();
        let hr = qi(self.0, iid, &mut out);
        if hr < 0 || out.is_null() {
            return Err(format!("QueryInterface 失败: 0x{:08x}", hr as u32));
        }
        Ok(ComPtr(out))
    }

    unsafe fn try_close(&self) {
        if let Ok(closable) = self.query_interface(&IID_ICLOSABLE) {
            type FnClose = unsafe extern "system" fn(*mut c_void) -> HResult;
            let close_fn: FnClose = std::mem::transmute(*closable.vtable().add(6));
            let _ = close_fn(closable.as_ptr());
        }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
                let release: FnRelease = std::mem::transmute(*self.vtable().add(2));
                release(self.0);
            }
        }
    }
}

unsafe fn wait_async_info(obj: &ComPtr) -> Result<(), String> {
    let info = obj.query_interface(&IID_IASYNC_INFO)?;
    type FnGetStatus = unsafe extern "system" fn(*mut c_void, *mut i32) -> HResult;
    type FnGetErrorCode = unsafe extern "system" fn(*mut c_void, *mut HResult) -> HResult;
    type FnClose = unsafe extern "system" fn(*mut c_void) -> HResult;

    let get_status: FnGetStatus = std::mem::transmute(*info.vtable().add(7));
    let get_error: FnGetErrorCode = std::mem::transmute(*info.vtable().add(8));
    let close_fn: FnClose = std::mem::transmute(*info.vtable().add(10));

    let start = Instant::now();
    loop {
        let mut status = 0i32;
        let hr = get_status(info.as_ptr(), &mut status);
        if hr < 0 {
            let _ = close_fn(info.as_ptr());
            return Err(format!("IAsyncInfo::get_Status 失败: 0x{:08x}", hr as u32));
        }
        match status {
            0 => {
                if start.elapsed() > Duration::from_secs(30) {
                    let _ = close_fn(info.as_ptr());
                    return Err("Windows.Data.Pdf 异步渲染超时".to_owned());
                }
                thread::sleep(Duration::from_millis(1));
            }
            1 => return Ok(()),
            2 => {
                let _ = close_fn(info.as_ptr());
                return Err("Windows.Data.Pdf 异步操作已取消".to_owned());
            }
            _ => {
                let mut err_hr: HResult = 0;
                let _ = get_error(info.as_ptr(), &mut err_hr);
                let _ = close_fn(info.as_ptr());
                return Err(format!(
                    "Windows.Data.Pdf 异步操作失败: 0x{:08x}",
                    err_hr as u32
                ));
            }
        }
    }
}

unsafe fn open_pdf_document(api: &WinRtApi, path: &Path) -> Result<ComPtr, String> {
    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut ras_raw: *mut c_void = std::ptr::null_mut();
    let hr = (api.create_ras_on_file)(
        wide_path.as_ptr(),
        FILE_ACCESS_MODE_READ,
        &IID_IRANDOM_ACCESS_STREAM,
        &mut ras_raw,
    );
    if hr < 0 || ras_raw.is_null() {
        return Err(format!(
            "CreateRandomAccessStreamOnFile 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let ras = ComPtr(ras_raw);

    let cls = api.make_hstring("Windows.Data.Pdf.PdfDocument")?;
    let mut factory_raw: *mut c_void = std::ptr::null_mut();
    let hr = (api.ro_get_activation_factory)(cls, &IID_IPDF_DOCUMENT_STATICS, &mut factory_raw);
    api.delete_hstring(cls);
    if hr < 0 || factory_raw.is_null() {
        return Err(format!(
            "获取 IPdfDocumentStatics 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let factory = ComPtr(factory_raw);

    // IPdfDocumentStatics slot 8: LoadFromStreamAsync(IRandomAccessStream*, IAsyncOperation<PdfDocument>**)
    type FnLoadFromStreamAsync =
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HResult;
    let load_from_stream: FnLoadFromStreamAsync = std::mem::transmute(*factory.vtable().add(8));
    let mut op_raw: *mut c_void = std::ptr::null_mut();
    let hr = load_from_stream(factory.as_ptr(), ras.as_ptr(), &mut op_raw);
    if hr < 0 || op_raw.is_null() {
        return Err(format!("LoadFromStreamAsync 失败: 0x{:08x}", hr as u32));
    }
    let op = ComPtr(op_raw);
    wait_async_info(&op)?;

    // IAsyncOperation<PdfDocument> slot 8: GetResults(IPdfDocument**)
    type FnGetResults = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult;
    let get_results: FnGetResults = std::mem::transmute(*op.vtable().add(8));
    let mut doc_raw: *mut c_void = std::ptr::null_mut();
    let hr = get_results(op.as_ptr(), &mut doc_raw);
    if hr < 0 || doc_raw.is_null() {
        return Err(format!("PdfDocument GetResults 失败: 0x{:08x}", hr as u32));
    }
    Ok(ComPtr(doc_raw))
}

unsafe fn render_page_on_doc(
    api: &WinRtApi,
    pdf_doc: &ComPtr,
    page_idx_0based: u32,
    roi: Option<Roi>,
    target_max_side: u32,
) -> Result<DynamicImage, String> {
    // IPdfDocument slot 6: GetPage(u32, IPdfPage**)
    type FnGetPage = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HResult;
    let get_page: FnGetPage = std::mem::transmute(*pdf_doc.vtable().add(6));
    let mut page_raw: *mut c_void = std::ptr::null_mut();
    let hr = get_page(pdf_doc.as_ptr(), page_idx_0based, &mut page_raw);
    if hr < 0 || page_raw.is_null() {
        return Err(format!(
            "PdfDocument::GetPage({page_idx_0based}) 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let page = ComPtr(page_raw);

    // IPdfPage slot 10: get_Size(Size*)
    type FnGetSize = unsafe extern "system" fn(*mut c_void, *mut WinSize) -> HResult;
    let get_size: FnGetSize = std::mem::transmute(*page.vtable().add(10));
    let mut sz = WinSize::default();
    let hr = get_size(page.as_ptr(), &mut sz);
    if hr < 0 || sz.width <= 1.0 || sz.height <= 1.0 {
        sz = WinSize {
            width: 612.0,
            height: 792.0,
        };
    }

    let eff_roi = roi.filter(|&r| r != FULL_PAGE_ROI);
    let (src_rect_opt, src_w, src_h) = if let Some((rx0, ry0, rx1, ry1)) = eff_roi {
        let x0 = rx0.clamp(0.0, 1.0) * sz.width;
        let y0 = ry0.clamp(0.0, 1.0) * sz.height;
        let x1 = rx1.clamp(0.0, 1.0) * sz.width;
        let y1 = ry1.clamp(0.0, 1.0) * sz.height;
        let rw = (x1 - x0).max(1.0).min(sz.width - x0).max(1.0);
        let rh = (y1 - y0).max(1.0).min(sz.height - y0).max(1.0);
        (
            Some(WinRect {
                x: x0,
                y: y0,
                width: rw,
                height: rh,
            }),
            rw,
            rh,
        )
    } else {
        (None, sz.width, sz.height)
    };

    // Scale relative to the full page dimension so SourceRect ROI strips match full-page DPI
    let page_max_dim = sz.width.max(sz.height).max(1.0);
    let scale = (target_max_side as f32 / page_max_dim).clamp(0.4, 4.0);
    let dest_w = (src_w * scale).round().clamp(16.0, 4096.0) as u32;
    let dest_h = (src_h * scale).round().clamp(16.0, 4096.0) as u32;

    // Create PdfPageRenderOptions
    let opts_cls = api.make_hstring("Windows.Data.Pdf.PdfPageRenderOptions")?;
    let mut opts_insp: *mut c_void = std::ptr::null_mut();
    let hr = (api.ro_activate_instance)(opts_cls, &mut opts_insp);
    api.delete_hstring(opts_cls);
    if hr < 0 || opts_insp.is_null() {
        page.try_close();
        return Err(format!(
            "创建 PdfPageRenderOptions 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let opts_obj = ComPtr(opts_insp);
    let opts = opts_obj.query_interface(&IID_IPDF_PAGE_RENDER_OPTIONS)?;

    // IPdfPageRenderOptions slots:
    //   slot 7: put_SourceRect(Rect)
    //   slot 9: put_DestinationWidth(u32)
    //   slot 11: put_DestinationHeight(u32)
    //   slot 17: put_BitmapEncoderId(Guid)
    type FnPutRect = unsafe extern "system" fn(*mut c_void, WinRect) -> HResult;
    type FnPutU32 = unsafe extern "system" fn(*mut c_void, u32) -> HResult;
    type FnPutGuid = unsafe extern "system" fn(*mut c_void, Guid) -> HResult;
    if let Some(rect) = src_rect_opt {
        let put_rect: FnPutRect = std::mem::transmute(*opts.vtable().add(7));
        let _ = put_rect(opts.as_ptr(), rect);
    }
    let put_w: FnPutU32 = std::mem::transmute(*opts.vtable().add(9));
    let put_h: FnPutU32 = std::mem::transmute(*opts.vtable().add(11));
    let put_enc: FnPutGuid = std::mem::transmute(*opts.vtable().add(17));
    let _ = put_w(opts.as_ptr(), dest_w);
    let _ = put_h(opts.as_ptr(), dest_h);
    let _ = put_enc(opts.as_ptr(), BMP_ENCODER_ID);

    // Create InMemoryRandomAccessStream
    let mem_cls = api.make_hstring("Windows.Storage.Streams.InMemoryRandomAccessStream")?;
    let mut mem_insp: *mut c_void = std::ptr::null_mut();
    let hr = (api.ro_activate_instance)(mem_cls, &mut mem_insp);
    api.delete_hstring(mem_cls);
    if hr < 0 || mem_insp.is_null() {
        page.try_close();
        return Err(format!(
            "创建 InMemoryRandomAccessStream 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let mem_obj = ComPtr(mem_insp);
    let mem_ras = mem_obj.query_interface(&IID_IRANDOM_ACCESS_STREAM)?;

    // IPdfPage slot 7: RenderWithOptionsToStreamAsync(IRandomAccessStream*, IPdfPageRenderOptions*, IAsyncAction**)
    type FnRenderWithOpts = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut *mut c_void,
    ) -> HResult;
    let render_fn: FnRenderWithOpts = std::mem::transmute(*page.vtable().add(7));
    let mut action_raw: *mut c_void = std::ptr::null_mut();
    let hr = render_fn(
        page.as_ptr(),
        mem_ras.as_ptr(),
        opts.as_ptr(),
        &mut action_raw,
    );
    if hr < 0 || action_raw.is_null() {
        page.try_close();
        return Err(format!(
            "RenderWithOptionsToStreamAsync 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let action = ComPtr(action_raw);
    let wait_res = wait_async_info(&action);
    if let Err(e) = wait_res {
        page.try_close();
        return Err(e);
    }

    // Read rendered bytes synchronously via IStream over IRandomAccessStream
    let mut istream_raw: *mut c_void = std::ptr::null_mut();
    let hr = (api.create_stream_over_ras)(mem_ras.as_ptr(), &IID_ISTREAM, &mut istream_raw);
    if hr < 0 || istream_raw.is_null() {
        page.try_close();
        return Err(format!(
            "CreateStreamOverRandomAccessStream 失败: 0x{:08x}",
            hr as u32
        ));
    }
    let istream = ComPtr(istream_raw);

    // IStream slot 5: Seek(0, STREAM_SEEK_SET=0, null), slot 3: Read
    type FnSeek = unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> HResult;
    type FnRead = unsafe extern "system" fn(*mut c_void, *mut u8, u32, *mut u32) -> HResult;
    let seek_fn: FnSeek = std::mem::transmute(*istream.vtable().add(5));
    let read_fn: FnRead = std::mem::transmute(*istream.vtable().add(3));
    let _ = seek_fn(istream.as_ptr(), 0, 0, std::ptr::null_mut());

    let mut bytes = Vec::with_capacity((dest_w as usize) * (dest_h as usize) * 4 + 128);
    let mut chunk = [0u8; 65536];
    loop {
        let mut got = 0u32;
        let hr = read_fn(
            istream.as_ptr(),
            chunk.as_mut_ptr(),
            chunk.len() as u32,
            &mut got,
        );
        if hr < 0 {
            page.try_close();
            return Err(format!("IStream::Read 失败: 0x{:08x}", hr as u32));
        }
        if got == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..got as usize]);
    }
    page.try_close();
    mem_ras.try_close();

    decode_rendered_bytes(&bytes)
}

fn decode_rendered_bytes(bytes: &[u8]) -> Result<DynamicImage, String> {
    if bytes.len() >= 54 && &bytes[0..2] == b"BM" {
        if let Some(img) = decode_uncompressed_bmp(bytes) {
            return Ok(img);
        }
    }
    image::load_from_memory(bytes).map_err(|e| format!("解码 Windows.Data.Pdf 渲染图像失败: {e}"))
}

fn decode_uncompressed_bmp(b: &[u8]) -> Option<DynamicImage> {
    if b.len() < 54 || &b[0..2] != b"BM" {
        return None;
    }
    let pixel_offset = u32::from_le_bytes([b[10], b[11], b[12], b[13]]) as usize;
    let dib_size = u32::from_le_bytes([b[14], b[15], b[16], b[17]]) as usize;
    if dib_size < 40 || pixel_offset >= b.len() {
        return None;
    }
    let w_i32 = i32::from_le_bytes([b[18], b[19], b[20], b[21]]);
    let h_i32 = i32::from_le_bytes([b[22], b[23], b[24], b[25]]);
    let bpp = u16::from_le_bytes([b[28], b[29]]);
    let compression = u32::from_le_bytes([b[30], b[31], b[32], b[33]]);
    if w_i32 <= 0 || h_i32 == 0 || !(bpp == 24 || bpp == 32) {
        return None;
    }
    if compression != 0 && !(compression == 3 && bpp == 32) {
        return None;
    }
    let w = w_i32 as usize;
    let h = h_i32.unsigned_abs() as usize;
    let pixels = w.checked_mul(h)?;
    if pixels == 0 || pixels > 100_000_000 {
        return None;
    }
    let top_down = h_i32 < 0;
    let bytes_per_px = (bpp / 8) as usize;
    let row_bytes = w.checked_mul(bytes_per_px)?;
    let row_stride = row_bytes.div_ceil(4).checked_mul(4)?;
    let total_src = row_stride.checked_mul(h)?;
    let end_offset = pixel_offset.checked_add(total_src)?;
    if end_offset > b.len() {
        return None;
    }

    let rgb_len = pixels.checked_mul(3)?;
    let mut rgb = vec![255u8; rgb_len];
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y };
        let src_row = &b[pixel_offset + src_y * row_stride..pixel_offset + (src_y + 1) * row_stride];
        let dst_row = &mut rgb[y * w * 3..(y + 1) * w * 3];
        if bytes_per_px == 4 {
            for x in 0..w {
                let s = x * 4;
                let d = x * 3;
                dst_row[d] = src_row[s + 2];
                dst_row[d + 1] = src_row[s + 1];
                dst_row[d + 2] = src_row[s];
            }
        } else {
            for x in 0..w {
                let s = x * 3;
                let d = x * 3;
                dst_row[d] = src_row[s + 2];
                dst_row[d + 1] = src_row[s + 1];
                dst_row[d + 2] = src_row[s];
            }
        }
    }
    RgbImage::from_raw(w as u32, h as u32, rgb).map(DynamicImage::ImageRgb8)
}

struct RenderReq {
    page_idx_0based: u32,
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

/// Thread-safe lazy Windows-native PDF page rasterizer pool using built-in `Windows.Data.Pdf`.
///
/// Runs a pool of independent MTA worker threads (each owning its own read-only `IPdfDocument`)
/// so concurrent OCR image prep renders multiple pages in true parallel at on-demand resolution
/// and optional `SourceRect` ROI, with zero external crates and zero binary bloat.
pub struct WinPdfRenderer {
    path: PathBuf,
    pool: Mutex<Option<WorkerPool>>,
}

impl WinPdfRenderer {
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
            .map(|n| (n.get() / 2).clamp(2, WIN_RENDER_POOL_WORKERS))
            .unwrap_or(WIN_RENDER_POOL_WORKERS);

        // Verify worker 0 opens the PDF cleanly before accepting work; spawn workers 1..N concurrently.
        let mut init_rxs = Vec::with_capacity(n_workers);
        let mut workers = Vec::with_capacity(n_workers);

        for _ in 0..n_workers {
            let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
            let pdf_path = self.path.clone();
            let q_shared = Arc::clone(&shared);
            let handle = thread::spawn(move || {
                let api = match WinRtApi::load() {
                    Ok(a) => a,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                unsafe {
                    let _ = (api.ro_initialize)(RO_INIT_MULTITHREADED);
                }
                let pdf_doc = match unsafe { open_pdf_document(&api, &pdf_path) } {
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
                            &api,
                            &pdf_doc,
                            req.page_idx_0based,
                            req.roi,
                            req.target_max_side,
                        )
                    };
                    let _ = req.reply.send(res);
                }
                drop(pdf_doc);
            });
            init_rxs.push(init_rx);
            workers.push(handle);
        }

        let mut ok_count = 0usize;
        let mut first_err: Option<String> = None;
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
                        first_err = Some("Windows.Data.Pdf 渲染线程初始化异常退出".to_owned());
                    }
                }
            }
        }
        if ok_count == 0 {
            let (lock, cv) = &*shared;
            if let Ok(mut q) = lock.lock() {
                q.shutdown = true;
                cv.notify_all();
            }
            for h in workers {
                let _ = h.join();
            }
            return Err(first_err.unwrap_or_else(|| "Windows.Data.Pdf 初始化失败".to_owned()));
        }

        *guard = Some(WorkerPool {
            shared: Arc::clone(&shared),
            workers,
        });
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
                return Err("Windows.Data.Pdf 渲染池已关闭".to_owned());
            }
            q.tasks.push_back(RenderReq {
                page_idx_0based: (page_num_1based - 1) as u32,
                roi,
                target_max_side,
                reply: reply_tx,
            });
            cv.notify_one();
        }
        reply_rx
            .recv()
            .map_err(|_| "Windows.Data.Pdf 未返回渲染结果".to_owned())?
    }

    pub fn render_page(&self, page_num_1based: usize, target_max_side: u32) -> Result<DynamicImage, String> {
        self.render_page_roi(page_num_1based, None, target_max_side)
    }
}
