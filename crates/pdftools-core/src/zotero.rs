//! Zero-dependency, read-only local Zotero library discovery, PDF listing, and `zotero:` URI resolver.
//!
//! Directly scans `<zotero_dir>/storage/<KEY>/*.pdf` read-only with zero SQLite lock contention,
//! so it is 100% safe even while Zotero Desktop is running.

use crate::models::{ZoteroListReport, ZoteroPdfItem};
use crate::pdf_io::{read_outline_from_pdfdoc, PdfDoc};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(h) = home_dir() {
            return h.join(rest);
        }
    } else if trimmed == "~" {
        if let Some(h) = home_dir() {
            return h;
        }
    }
    PathBuf::from(trimmed)
}

/// Resolve the local Zotero data directory (`explicit` -> `ZOTERO_DIR` env -> `~/Zotero`).
pub fn find_zotero_dir(explicit: Option<&Path>) -> Result<PathBuf, String> {
    let candidate = if let Some(p) = explicit {
        expand_tilde(&p.to_string_lossy())
    } else if let Ok(env_dir) = std::env::var("ZOTERO_DIR") {
        let s = env_dir.trim();
        if !s.is_empty() {
            expand_tilde(s)
        } else {
            home_dir()
                .ok_or_else(|| "无法确定用户主目录以定位 ~/Zotero".to_owned())?
                .join("Zotero")
        }
    } else {
        home_dir()
            .ok_or_else(|| "无法确定用户主目录以定位 ~/Zotero".to_owned())?
            .join("Zotero")
    };

    let storage = candidate.join("storage");
    if storage.is_dir() {
        return Ok(candidate);
    }
    if candidate.is_dir() && candidate.join("zotero.sqlite").is_file() {
        return Ok(candidate);
    }
    Err(format!(
        "未找到 Zotero 书库目录（缺少 storage 目录）: {}",
        candidate.display()
    ))
}

struct RawZoteroEntry {
    key: String,
    title: String,
    pdf_path: PathBuf,
    modified_secs: u64,
}

fn scan_storage_pdfs(zotero_dir: &Path) -> Result<Vec<RawZoteroEntry>, String> {
    let storage = zotero_dir.join("storage");
    if !storage.is_dir() {
        return Ok(Vec::new());
    }
    let dir_iter = fs::read_dir(&storage)
        .map_err(|e| format!("读取 Zotero storage 目录失败 ({}): {e}", storage.display()))?;

    let mut entries = Vec::new();
    for key_entry in dir_iter.flatten() {
        let key_path = key_entry.path();
        if !key_path.is_dir() {
            continue;
        }
        let Some(key_name) = key_path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if key_name.starts_with('.') {
            continue;
        }
        let Ok(files) = fs::read_dir(&key_path) else {
            continue;
        };
        for file_entry in files.flatten() {
            let fpath = file_entry.path();
            if !fpath.is_file() {
                continue;
            }
            let is_pdf = fpath
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
            if !is_pdf {
                continue;
            }
            let modified_secs = file_entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let title = fpath
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled")
                .trim()
                .to_owned();
            entries.push(RawZoteroEntry {
                key: key_name.to_owned(),
                title,
                pdf_path: fpath,
                modified_secs,
            });
        }
    }
    // Most recently modified first
    entries.sort_by(|a, b| {
        b.modified_secs
            .cmp(&a.modified_secs)
            .then_with(|| a.title.cmp(&b.title))
    });
    Ok(entries)
}

/// List or search local Zotero PDF attachments read-only without DB locks.
pub fn list_zotero_pdfs(
    query: Option<&str>,
    zotero_dir: Option<&Path>,
    min_pages: Option<usize>,
    missing_toc_only: bool,
    inspect_pdfs: bool,
    limit: usize,
) -> Result<ZoteroListReport, String> {
    let zdir = find_zotero_dir(zotero_dir)?;
    let raw_entries = scan_storage_pdfs(&zdir)?;
    let q_low = query.map(|s| s.trim().to_lowercase()).unwrap_or_default();
    let need_pdf_open = inspect_pdfs || missing_toc_only || min_pages.is_some();

    let mut items = Vec::new();
    for entry in raw_entries {
        if !q_low.is_empty() {
            let fname = entry
                .pdf_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let hay = format!("{} {} {}", entry.key, entry.title, fname).to_lowercase();
            if !hay.contains(&q_low) {
                continue;
            }
        }

        let mut item = ZoteroPdfItem {
            key: entry.key,
            title: entry.title,
            pdf_path: entry.pdf_path.display().to_string(),
            total_pages: None,
            bookmark_count: None,
            levels: None,
            needs_toc: None,
        };

        if need_pdf_open {
            let Ok(doc) = PdfDoc::open(&entry.pdf_path) else {
                continue;
            };
            let (toc, total_pages) = read_outline_from_pdfdoc(&doc, None);
            if let Some(min_p) = min_pages {
                if total_pages < min_p {
                    continue;
                }
            }
            let levels: Vec<usize> = toc
                .iter()
                .map(|n| n.level)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let has_usable_toc = toc.len() >= 3 && (levels.len() >= 2 || total_pages < 40);
            if missing_toc_only && has_usable_toc {
                continue;
            }
            item.total_pages = Some(total_pages);
            item.bookmark_count = Some(toc.len());
            item.levels = Some(levels);
            item.needs_toc = Some(!has_usable_toc);
        }

        items.push(item);
        if limit > 0 && items.len() >= limit {
            break;
        }
    }

    let count = items.len();
    Ok(ZoteroListReport {
        zotero_dir: zdir.display().to_string(),
        query: query
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        count,
        items,
    })
}

/// Resolve a Zotero attachment key (e.g. `WSS39PFH`) or title/filename keyword to a single PDF path.
pub fn resolve_zotero_pdf(query: &str, zotero_dir: Option<&Path>) -> Result<PathBuf, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Zotero 查询不能为空，请在 'zotero:' 后提供 Key 或书名关键词".to_owned());
    }
    let report = list_zotero_pdfs(Some(q), zotero_dir, None, false, false, 0)?;
    if report.items.is_empty() {
        return Err(format!("未在 Zotero 书库中找到匹配 '{q}' 的 PDF"));
    }

    let q_up = q.to_uppercase();
    let exact: Vec<&ZoteroPdfItem> = report
        .items
        .iter()
        .filter(|m| m.key.to_uppercase() == q_up)
        .collect();
    if exact.len() == 1 {
        return Ok(PathBuf::from(&exact[0].pdf_path));
    }

    if report.items.len() == 1 {
        return Ok(PathBuf::from(&report.items[0].pdf_path));
    }

    let preview: String = report
        .items
        .iter()
        .take(8)
        .map(|m| {
            let fname = Path::new(&m.pdf_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&m.pdf_path);
            format!("  - zotero:{}  {} ({fname})", m.key, m.title)
        })
        .collect::<Vec<_>>()
        .join("\n");
    Err(format!(
        "匹配到 {} 个 Zotero PDF，请指定更精确的 Key:\n{preview}",
        report.items.len()
    ))
}

/// Unified PDF input resolver supporting `zotero:<KEY|keyword>`, `~`, single-PDF directory,
/// soft-wrapped paths, and normal PDF paths.
pub fn resolve_pdf_input(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("PDF 路径不能为空".to_owned());
    }
    if let Some(rest) = trimmed
        .strip_prefix("zotero:")
        .or_else(|| trimmed.strip_prefix("ZOTERO:"))
    {
        return resolve_zotero_pdf(rest, None);
    }
    if trimmed
        .as_bytes()
        .get(..7)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"zotero:"))
    {
        return resolve_zotero_pdf(&trimmed[7..], None);
    }

    let mut p = expand_tilde(trimmed);
    if !p.exists() && (trimmed.contains('\n') || trimmed.contains('\r')) {
        let lines: Vec<&str> = trimmed
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        for joined in [lines.join(""), lines.join(" ")] {
            let cand = expand_tilde(&joined);
            if cand.exists() {
                p = cand;
                break;
            }
        }
    }

    if p.is_dir() {
        let mut pdfs: Vec<PathBuf> = fs::read_dir(&p)
            .map_err(|e| format!("读取目录失败 ({}): {e}", p.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|f| {
                f.is_file()
                    && f.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            })
            .collect();
        pdfs.sort();
        if pdfs.len() == 1 {
            return Ok(pdfs.remove(0));
        }
        return Err(format!(
            "目录 {} 中应包含恰好 1 个 PDF，实际发现 {} 个",
            p.display(),
            pdfs.len()
        ));
    }

    if !p.is_file() {
        return Err(format!("未找到 PDF 文件: {}", p.display()));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Dictionary, Document, Object};

    fn write_minimal_pdf(path: &Path) {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let page_id = doc.add_object(Dictionary::from_iter(vec![
            ("Type", Object::Name(b"Page".to_vec())),
            ("Parent", Object::Reference(pages_id)),
            (
                "MediaBox",
                Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]),
            ),
        ]));
        doc.objects.insert(
            pages_id,
            Object::Dictionary(Dictionary::from_iter(vec![
                ("Type", Object::Name(b"Pages".to_vec())),
                ("Kids", Object::Array(vec![Object::Reference(page_id)])),
                ("Count", Object::Integer(1)),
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
    fn mock_zotero_storage_scan_and_resolve() {
        let root = std::env::temp_dir().join(format!("pdftools_mock_zot_{}", std::process::id()));
        let key_dir = root.join("storage").join("ABCD1234");
        let key_dir2 = root.join("storage").join("EFGH5678");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&key_dir).unwrap();
        fs::create_dir_all(&key_dir2).unwrap();

        let pdf1 = key_dir.join("Deep Learning Basics.pdf");
        let pdf2 = key_dir2.join("Linear Algebra.pdf");
        write_minimal_pdf(&pdf1);
        write_minimal_pdf(&pdf2);

        let found_dir = find_zotero_dir(Some(&root)).unwrap();
        assert_eq!(found_dir, root);

        let all = list_zotero_pdfs(None, Some(&root), None, false, true, 10).unwrap();
        assert_eq!(all.count, 2);
        assert_eq!(all.items[0].total_pages, Some(1));
        assert_eq!(all.items[0].needs_toc, Some(true));

        let by_key = resolve_zotero_pdf("abcd1234", Some(&root)).unwrap();
        assert_eq!(by_key, pdf1);

        let by_kw = resolve_zotero_pdf("Linear", Some(&root)).unwrap();
        assert_eq!(by_kw, pdf2);

        // Single-PDF directory resolution
        let single = resolve_pdf_input(&key_dir.to_string_lossy()).unwrap();
        assert_eq!(single, pdf1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_pdf_input_handles_multibyte_cjk_path_at_byte_7() {
        // Byte index 7 falls inside '习' in "D:\\学习资料\\..." — must never panic.
        let err = resolve_pdf_input("D:\\学习资料\\不存在的测试文件_inkmark.pdf").unwrap_err();
        assert!(
            err.contains("未找到 PDF"),
            "expected not-found error without panic, got: {err}"
        );
    }
}
