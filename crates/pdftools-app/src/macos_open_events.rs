use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[cfg(target_os = "macos")]
use eframe::egui;

static PENDING_OPEN_FILES: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
#[cfg(target_os = "macos")]
static REPAINT_CTX: OnceLock<Mutex<Option<egui::Context>>> = OnceLock::new();

fn queue() -> &'static Mutex<Vec<PathBuf>> {
    PENDING_OPEN_FILES.get_or_init(|| Mutex::new(Vec::new()))
}

#[cfg(target_os = "macos")]
extern "C" {
    fn pdftools_macos_install_open_handler(cb: extern "C" fn(*const std::ffi::c_char));
}

#[cfg(target_os = "macos")]
extern "C" fn on_macos_open_file(path_ptr: *const std::ffi::c_char) {
    if path_ptr.is_null() {
        return;
    }
    let path_str = unsafe { std::ffi::CStr::from_ptr(path_ptr) }
        .to_string_lossy()
        .into_owned();
    if path_str.is_empty() {
        return;
    }
    if let Ok(mut guard) = queue().lock() {
        guard.push(PathBuf::from(path_str));
    }
    if let Some(ctx_lock) = REPAINT_CTX.get() {
        if let Ok(guard) = ctx_lock.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.request_repaint();
            }
        }
    }
}

pub fn install_open_handler() {
    #[cfg(target_os = "macos")]
    unsafe {
        pdftools_macos_install_open_handler(on_macos_open_file);
    }
}

#[cfg(target_os = "macos")]
pub fn register_repaint_context(ctx: &egui::Context) {
    let lock = REPAINT_CTX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(ctx.clone());
    }
}

#[cfg(not(target_os = "macos"))]
pub fn register_repaint_context(_ctx: &eframe::egui::Context) {}

pub fn push_initial_paths(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    if let Ok(mut guard) = queue().lock() {
        guard.extend(paths);
    }
}

pub fn drain_pending_paths() -> Vec<PathBuf> {
    let Ok(mut guard) = queue().lock() else {
        return Vec::new();
    };
    if guard.is_empty() {
        return Vec::new();
    }
    std::mem::take(&mut *guard)
}
