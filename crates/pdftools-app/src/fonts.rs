use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

#[cfg(target_os = "windows")]
const REGULAR_CJK_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyh.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
];

#[cfg(target_os = "windows")]
const BOLD_CJK_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\msyhbd.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
];

#[cfg(target_os = "windows")]
const MONO_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\consola.ttf",
    r"C:\Windows\Fonts\CascadiaMono.ttf",
    r"C:\Windows\Fonts\lucon.ttf",
];

#[cfg(target_os = "windows")]
const SYMBOL_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\seguisym.ttf",
    r"C:\Windows\Fonts\seguiemj.ttf",
];

#[cfg(target_os = "macos")]
const REGULAR_CJK_FONTS: &[&str] = &[
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/STHeiti Light.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
];

#[cfg(target_os = "macos")]
const BOLD_CJK_FONTS: &[&str] = &[
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
];

#[cfg(target_os = "macos")]
const MONO_FONTS: &[&str] = &[
    "/System/Library/Fonts/SFNSMono.ttf",
    "/System/Library/Fonts/Menlo.ttc",
    "/System/Library/Fonts/Monaco.ttf",
];

#[cfg(target_os = "macos")]
const SYMBOL_FONTS: &[&str] = &[
    "/System/Library/Fonts/Apple Symbols.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
];

#[cfg(all(unix, not(target_os = "macos")))]
const REGULAR_CJK_FONTS: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
];

#[cfg(all(unix, not(target_os = "macos")))]
const BOLD_CJK_FONTS: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
];

#[cfg(all(unix, not(target_os = "macos")))]
const MONO_FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
];

#[cfg(all(unix, not(target_os = "macos")))]
const SYMBOL_FONTS: &[&str] = &["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"];

#[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
const REGULAR_CJK_FONTS: &[&str] = &[];

#[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
const BOLD_CJK_FONTS: &[&str] = &[];

#[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
const MONO_FONTS: &[&str] = &[];

#[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
const SYMBOL_FONTS: &[&str] = &[];

pub fn bold_family() -> FontFamily {
    FontFamily::Name("Bold".into())
}

fn load_first(paths: &[&str]) -> Option<Vec<u8>> {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

pub fn install_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let has_cjk = if let Some(bytes) = load_first(REGULAR_CJK_FONTS) {
        fonts.font_data.insert(
            "system_cjk".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system_cjk".to_owned());
        true
    } else {
        false
    };

    let has_symbol = if let Some(bytes) = load_first(SYMBOL_FONTS) {
        fonts.font_data.insert(
            "system_symbol".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        let prop = fonts.families.entry(FontFamily::Proportional).or_default();
        let sym_idx = usize::from(has_cjk).min(prop.len());
        prop.insert(sym_idx, "system_symbol".to_owned());
        true
    } else {
        false
    };

    let mut bold_chain: Vec<String> = Vec::new();
    if let Some(bytes) = load_first(BOLD_CJK_FONTS) {
        fonts.font_data.insert(
            "system_cjk_bold".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        bold_chain.push("system_cjk_bold".to_owned());
    }
    if has_cjk {
        bold_chain.push("system_cjk".to_owned());
    }
    if has_symbol {
        bold_chain.push("system_symbol".to_owned());
    }
    if let Some(prop) = fonts.families.get(&FontFamily::Proportional).cloned() {
        for f in prop {
            if !bold_chain.contains(&f) {
                bold_chain.push(f);
            }
        }
    }
    fonts.families.insert(bold_family(), bold_chain);

    let mono_family = fonts.families.entry(FontFamily::Monospace).or_default();
    let mut insert_at = 0usize;
    if let Some(bytes) = load_first(MONO_FONTS) {
        fonts.font_data.insert(
            "system_mono".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        mono_family.insert(insert_at, "system_mono".to_owned());
        insert_at += 1;
    }
    if has_cjk {
        mono_family.insert(insert_at.min(mono_family.len()), "system_cjk".to_owned());
        insert_at += 1;
    }
    if has_symbol {
        mono_family.insert(insert_at.min(mono_family.len()), "system_symbol".to_owned());
    }

    ctx.set_fonts(fonts);
}
