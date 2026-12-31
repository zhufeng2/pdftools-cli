use lopdf::encryption;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone)]
struct LazyDecryptCtx {
    key: Vec<u8>,
    is_aes: bool,
    encrypt_obj_id: Option<ObjectId>,
    encrypt_metadata: bool,
}

#[derive(Clone, Copy, Debug)]
enum LazyXrefEntry {
    Normal { offset: u64, _gen: u16 },
    Compressed { container: u32, _index: u32 },
}

#[derive(Clone, Debug)]
struct PagesNodeCache {
    kids: Vec<ObjectId>,
    total_count: usize,
    /// Cached subtree page counts for each kid (None until queried).
    kid_counts: Vec<Option<usize>>,
    /// True if kids.len() == total_count and we verified it's a flat leaf node.
    is_flat_leaves: bool,
}

/// Fast lazy random-access PDF reader backed by on-demand `Seek` + `Read`.
///
/// Only parses the trailer + xref table on open (~1–5 ms even on 150 MB / 200k-object PDFs),
/// and resolves indirect objects, compressed object streams (`/ObjStm`), and `/Pages` subtrees
/// strictly on demand.
pub struct LazyPdf {
    path: PathBuf,
    file: Mutex<File>,
    file_len: u64,
    header_offset: u64,
    xref: HashMap<u32, LazyXrefEntry>,
    pub trailer: Dictionary,
    decrypt_ctx: Option<LazyDecryptCtx>,
    obj_cache: Mutex<HashMap<ObjectId, Object>>,
    objstm_cache: Mutex<HashMap<u32, HashMap<u32, Object>>>,
    pages_cache: Mutex<HashMap<ObjectId, PagesNodeCache>>,
    page_id_to_num_cache: Mutex<HashMap<ObjectId, usize>>,
    root_pages_id: OnceLock<Option<ObjectId>>,
    total_pages_cached: OnceLock<usize>,
}

fn stream_plain_bytes(stream: &Stream) -> Result<Vec<u8>, String> {
    if stream.dict.has(b"Filter") {
        stream
            .decompressed_content()
            .map_err(|e| format!("解压流失败: {e}"))
    } else {
        Ok(stream.content.clone())
    }
}

/// Locate the byte slice ending right after the last `%%EOF` marker (plus optional CR/LF).
/// Tolerates trailing garbage bytes (such as CNKI XML footers) appended after `%%EOF`.
pub fn trim_to_last_eof(bytes: &[u8]) -> Option<&[u8]> {
    let pos = bytes.windows(5).rposition(|w| w == b"%%EOF")?;
    let mut end = pos + 5;
    if bytes.get(end) == Some(&b'\r') {
        end += 1;
    }
    if bytes.get(end) == Some(&b'\n') {
        end += 1;
    }
    Some(&bytes[..end])
}

impl LazyPdf {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path)
            .map_err(|e| format!("打开 PDF 失败 ({}): {e}", path.display()))?;
        let file_len = file
            .metadata()
            .map_err(|e| format!("读取文件大小失败: {e}"))?
            .len();
        if file_len < 16 {
            return Err("PDF 文件过小".to_owned());
        }

        // 1. Locate %PDF- header (allow small leading prefix)
        let head_len = file_len.min(1024) as usize;
        let mut head = vec![0u8; head_len];
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_exact(&mut head))
            .map_err(|e| format!("读取 PDF 文件头失败: {e}"))?;
        let header_offset = head
            .windows(5)
            .position(|w| w == b"%PDF-")
            .ok_or_else(|| "缺少 %PDF- 文件头".to_owned())? as u64;

        // 2. Locate last %%EOF and startxref scanning backward from file end
        let tail_len = file_len.min(65536) as usize;
        let tail_start = file_len - tail_len as u64;
        let mut tail = vec![0u8; tail_len];
        file.seek(SeekFrom::Start(tail_start))
            .and_then(|_| file.read_exact(&mut tail))
            .map_err(|e| format!("读取 PDF 文件尾失败: {e}"))?;

        let eof_rel = tail
            .windows(5)
            .rposition(|w| w == b"%%EOF")
            .ok_or_else(|| "未找到 %%EOF 标记".to_owned())?;
        let before_eof = &tail[..eof_rel];
        let sxref_pos = before_eof
            .windows(9)
            .rposition(|w| w == b"startxref")
            .ok_or_else(|| "未找到 startxref 标记".to_owned())?;
        let sxref_slice = &before_eof[sxref_pos + 9..];
        let mut cur = CursorParser::new(sxref_slice);
        cur.skip_ws_and_comments();
        let startxref_offset = cur
            .parse_u64()
            .ok_or_else(|| "无法解析 startxref 偏移量".to_owned())?;

        let mut pdf = Self {
            path: path.to_path_buf(),
            file: Mutex::new(file),
            file_len,
            header_offset,
            xref: HashMap::new(),
            trailer: Dictionary::new(),
            decrypt_ctx: None,
            obj_cache: Mutex::new(HashMap::new()),
            objstm_cache: Mutex::new(HashMap::new()),
            pages_cache: Mutex::new(HashMap::new()),
            page_id_to_num_cache: Mutex::new(HashMap::new()),
            root_pages_id: OnceLock::new(),
            total_pages_cached: OnceLock::new(),
        };

        pdf.load_xref_chain(startxref_offset)?;

        if pdf.trailer.get(b"Root").is_err() {
            return Err("PDF trailer 缺少 /Root".to_owned());
        }

        // If encrypted, try lazy empty-user-password Standard decryption (handles CNKI/DRM PDFs
        // without eager full-file load); bail to lopdf fallback only if non-standard or passworded.
        if let Ok(enc_obj) = pdf.trailer.get(b"Encrypt").cloned() {
            let enc_id = enc_obj.as_reference().ok();
            let enc_dict = match &enc_obj {
                Object::Dictionary(d) => Some(d.clone()),
                Object::Reference(id) => pdf.get_dictionary(*id),
                _ => None,
            }
            .ok_or_else(|| "无法读取 /Encrypt 字典".to_owned())?;

            let mut mini = Document::new();
            mini.trailer = pdf.trailer.clone();
            if let Some(eid) = enc_id {
                mini.objects.insert(eid, Object::Dictionary(enc_dict.clone()));
            }
            let key = encryption::get_encryption_key(&mini, "", true)
                .map_err(|e| format!("PDF 加密空密码校验失败: {e}"))?;
            let is_aes = enc_dict
                .get(b"CF")
                .ok()
                .and_then(|o| o.as_dict().ok())
                .and_then(|cf| cf.get(b"StdCF").ok())
                .and_then(|o| o.as_dict().ok())
                .and_then(|stdcf| stdcf.get(b"CFM").ok())
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| n == b"AESV2");
            let encrypt_metadata = enc_dict
                .get(b"EncryptMetadata")
                .ok()
                .and_then(|o| o.as_bool().ok())
                .unwrap_or(true);
            pdf.decrypt_ctx = Some(LazyDecryptCtx {
                key,
                is_aes,
                encrypt_obj_id: enc_id,
                encrypt_metadata,
            });
            if let Ok(mut c) = pdf.obj_cache.lock() {
                c.clear();
            }
        }

        Ok(pdf)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_at(&self, offset: u64, max_len: usize) -> Result<Vec<u8>, String> {
        if offset >= self.file_len {
            return Ok(Vec::new());
        }
        let to_read = ((self.file_len - offset) as usize).min(max_len);
        let mut buf = vec![0u8; to_read];
        let mut f = self.file.lock().map_err(|_| "文件锁异常".to_owned())?;
        f.seek(SeekFrom::Start(offset))
            .and_then(|_| f.read_exact(&mut buf))
            .map_err(|e| format!("读取偏移 {offset} 失败: {e}"))?;
        Ok(buf)
    }

    fn load_xref_chain(&mut self, first_offset: u64) -> Result<(), String> {
        let mut visited = HashSet::new();
        let mut queue = vec![first_offset];

        while let Some(rel_off) = queue.pop() {
            if !visited.insert(rel_off) {
                continue;
            }
            let abs_off = self.header_offset.saturating_add(rel_off);
            if abs_off >= self.file_len {
                return Err(format!("xref 偏移越界: {abs_off} >= {}", self.file_len));
            }
            let peek = self.read_at(abs_off, 64)?;
            let mut pcur = CursorParser::new(&peek);
            pcur.skip_ws_and_comments();

            if pcur.starts_with(b"xref") {
                let trailer_dict = self.parse_classic_xref_section(abs_off)?;
                if let Ok(xref_stm) = trailer_dict.get(b"XRefStm").and_then(Object::as_i64) {
                    if xref_stm >= 0 {
                        queue.push(xref_stm as u64);
                    }
                }
                if let Ok(prev) = trailer_dict.get(b"Prev").and_then(Object::as_i64) {
                    if prev >= 0 {
                        queue.push(prev as u64);
                    }
                }
                self.merge_trailer(&trailer_dict);
            } else {
                // PDF 1.5+ cross-reference stream object
                let stream = self.parse_indirect_stream_at(abs_off, 0)?;
                let dict = stream.dict.clone();
                self.decode_xref_stream_into(&stream)?;
                if let Ok(prev) = dict.get(b"Prev").and_then(Object::as_i64) {
                    if prev >= 0 {
                        queue.push(prev as u64);
                    }
                }
                self.merge_trailer(&dict);
            }
        }

        if self.xref.is_empty() {
            return Err("未解析到任何 xref 条目".to_owned());
        }
        Ok(())
    }

    fn merge_trailer(&mut self, older: &Dictionary) {
        for (k, v) in older.iter() {
            if matches!(
                k.as_slice(),
                b"Type" | b"W" | b"Index" | b"Filter" | b"DecodeParms" | b"Length" | b"Prev" | b"XRefStm"
            ) {
                continue;
            }
            if !self.trailer.has(k) {
                self.trailer.set(k.clone(), v.clone());
            }
        }
    }

    fn parse_classic_xref_section(&mut self, abs_off: u64) -> Result<Dictionary, String> {
        // Classic xref tables can be up to a few MB on 200k-object PDFs (200k * 20 bytes = 4 MB).
        // Read progressively until we see `trailer` + closing `>>`.
        let mut chunk_size = 65536usize;
        let max_chunk = ((self.file_len - abs_off) as usize).min(32 * 1024 * 1024);

        loop {
            let buf = self.read_at(abs_off, chunk_size)?;
            if let Some((entries, trailer_dict)) = try_parse_classic_xref(&buf) {
                for (id, entry) in entries {
                    self.xref.entry(id).or_insert(entry);
                }
                return Ok(trailer_dict);
            }
            if chunk_size >= max_chunk {
                return Err("解析 classic xref / trailer 失败".to_owned());
            }
            chunk_size = (chunk_size * 4).min(max_chunk);
        }
    }

    fn decode_xref_stream_into(&mut self, stream: &Stream) -> Result<(), String> {
        let is_xref = stream
            .dict
            .get(b"Type")
            .ok()
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| n == b"XRef");
        if !is_xref {
            return Err("xref 偏移处既不是 xref 表也不是 /Type /XRef 流".to_owned());
        }

        let raw = stream_plain_bytes(stream)
            .map_err(|e| format!("解压 XRef 流失败: {e}"))?;

        let size = stream
            .dict
            .get(b"Size")
            .and_then(Object::as_i64)
            .map_err(|_| "XRef 流缺少 /Size".to_owned())? as u64;

        let w_arr = stream
            .dict
            .get(b"W")
            .and_then(Object::as_array)
            .map_err(|_| "XRef 流缺少 /W".to_owned())?;
        if w_arr.len() < 3 {
            return Err("XRef /W 长度不足 3".to_owned());
        }
        let w0 = w_arr[0].as_i64().unwrap_or(0).max(0) as usize;
        let w1 = w_arr[1].as_i64().unwrap_or(0).max(0) as usize;
        let w2 = w_arr[2].as_i64().unwrap_or(0).max(0) as usize;
        let row_len = w0 + w1 + w2;
        if row_len == 0 {
            return Err("XRef /W 全为 0".to_owned());
        }

        let index_pairs: Vec<(u64, u64)> = if let Ok(idx_arr) =
            stream.dict.get(b"Index").and_then(Object::as_array)
        {
            idx_arr
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    (
                        c[0].as_i64().unwrap_or(0).max(0) as u64,
                        c[1].as_i64().unwrap_or(0).max(0) as u64,
                    )
                })
                .collect()
        } else {
            vec![(0, size)]
        };

        let read_be = |slice: &[u8]| -> u64 {
            let mut v = 0u64;
            for &b in slice {
                v = (v << 8) | (b as u64);
            }
            v
        };

        let mut pos = 0usize;
        for (start_id, count) in index_pairs {
            for i in 0..count {
                if pos + row_len > raw.len() {
                    break;
                }
                let f0 = if w0 == 0 {
                    1
                } else {
                    read_be(&raw[pos..pos + w0])
                };
                let f1 = read_be(&raw[pos + w0..pos + w0 + w1]);
                let f2 = read_be(&raw[pos + w0 + w1..pos + row_len]);
                pos += row_len;

                let obj_id = (start_id + i) as u32;
                match f0 {
                    1 => {
                        if f1 > 0 {
                            self.xref.entry(obj_id).or_insert(LazyXrefEntry::Normal {
                                offset: f1,
                                _gen: f2 as u16,
                            });
                        }
                    }
                    2 => {
                        self.xref
                            .entry(obj_id)
                            .or_insert(LazyXrefEntry::Compressed {
                                container: f1 as u32,
                                _index: f2 as u32,
                            });
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn parse_indirect_stream_at(&self, abs_off: u64, depth: usize) -> Result<Stream, String> {
        let obj = self.parse_indirect_object_at(abs_off, depth)?;
        match obj {
            Object::Stream(s) => Ok(s),
            _ => Err("期望间接流对象但解析出非流对象".to_owned()),
        }
    }

    fn parse_indirect_object_at(&self, abs_off: u64, depth: usize) -> Result<Object, String> {
        if depth > 12 {
            return Err("间接对象递归过深".to_owned());
        }
        let max_avail = (self.file_len.saturating_sub(abs_off) as usize).min(16 * 1024 * 1024);
        let mut chunk_size = 16384usize.min(max_avail);

        loop {
            let buf = self.read_at(abs_off, chunk_size)?;
            let mut cur = CursorParser::new(&buf);
            cur.skip_ws_and_comments();

            // Expect `<obj_num> <gen_num> obj`
            let _obj_num = cur.parse_u64();
            cur.skip_ws_and_comments();
            let _gen_num = cur.parse_u64();
            cur.skip_ws_and_comments();
            if !cur.consume_keyword(b"obj") {
                return Err(format!("偏移 {abs_off} 处缺少 obj 关键字"));
            }

            if let Some(val) = cur.parse_object(0) {
                cur.skip_ws_and_comments();
                if let Object::Dictionary(dict) = val {
                    if cur.consume_keyword(b"stream") {
                        // Consume single EOL after `stream` (CRLF, LF, or CR)
                        if cur.peek() == Some(b'\r') {
                            cur.pos += 1;
                            if cur.peek() == Some(b'\n') {
                                cur.pos += 1;
                            }
                        } else if cur.peek() == Some(b'\n') {
                            cur.pos += 1;
                        }
                        let stream_data_abs = abs_off + cur.pos as u64;
                        let length_opt = self.resolve_stream_length(&dict, depth + 1);
                        let content = if let Some(len) = length_opt {
                            if stream_data_abs.saturating_add(len as u64) <= self.file_len {
                                let probe = self.read_at(stream_data_abs, len.saturating_add(20))?;
                                let has_endstream = probe.len() >= len
                                    && probe[len..]
                                        .iter()
                                        .position(|&b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                                        .is_some_and(|ws| probe[len + ws..].starts_with(b"endstream"));
                                if has_endstream {
                                    probe[..len].to_vec()
                                } else {
                                    self.scan_stream_until_endstream(stream_data_abs)?
                                }
                            } else {
                                self.scan_stream_until_endstream(stream_data_abs)?
                            }
                        } else {
                            self.scan_stream_until_endstream(stream_data_abs)?
                        };
                        return Ok(Object::Stream(Stream::new(dict, content)));
                    }
                    return Ok(Object::Dictionary(dict));
                }
                return Ok(val);
            }

            if chunk_size >= max_avail {
                return Err(format!("解析偏移 {abs_off} 处对象失败"));
            }
            chunk_size = (chunk_size * 4).min(max_avail);
        }
    }

    fn resolve_stream_length(&self, dict: &Dictionary, depth: usize) -> Option<usize> {
        match dict.get(b"Length").ok()? {
            Object::Integer(i) if *i >= 0 => Some(*i as usize),
            Object::Reference(id) => {
                let obj = self.get_object_inner(*id, depth)?;
                match obj {
                    Object::Integer(i) if i >= 0 => Some(i as usize),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn scan_stream_until_endstream(&self, start_abs: u64) -> Result<Vec<u8>, String> {
        let max_scan = (self.file_len.saturating_sub(start_abs) as usize).min(32 * 1024 * 1024);
        let mut size = 65536usize.min(max_scan);
        loop {
            let buf = self.read_at(start_abs, size)?;
            if let Some(pos) = buf.windows(9).position(|w| w == b"endstream") {
                let mut end = pos;
                if end >= 2 && &buf[end - 2..end] == b"\r\n" {
                    end -= 2;
                } else if end >= 1 && (buf[end - 1] == b'\n' || buf[end - 1] == b'\r') {
                    end -= 1;
                }
                return Ok(buf[..end].to_vec());
            }
            if size >= max_scan {
                return Err("未找到 endstream".to_owned());
            }
            size = (size * 4).min(max_scan);
        }
    }

    fn get_object_inner(&self, id: ObjectId, depth: usize) -> Option<Object> {
        if depth > 12 {
            return None;
        }
        if let Ok(cache) = self.obj_cache.lock() {
            if let Some(obj) = cache.get(&id) {
                return Some(obj.clone());
            }
        }
        let &entry = self.xref.get(&id.0)?;
        let obj = match entry {
            LazyXrefEntry::Normal { offset, .. } => {
                let abs_off = self.header_offset.saturating_add(offset);
                let mut parsed = self.parse_indirect_object_at(abs_off, depth + 1).ok()?;
                if let Some(ctx) = &self.decrypt_ctx {
                    if ctx.encrypt_obj_id != Some(id) {
                        let is_meta = parsed.type_name().ok() == Some(b"Metadata");
                        if !(is_meta && !ctx.encrypt_metadata) {
                            decrypt_indirect_object(ctx, id, &mut parsed);
                        }
                    }
                }
                parsed
            }
            LazyXrefEntry::Compressed { container, .. } => {
                self.load_from_objstm(container, id.0, depth + 1)?
            }
        };

        // Follow top-level indirect reference chains if an object itself is a Reference
        let resolved = match obj {
            Object::Reference(next_id) if next_id != id => {
                self.get_object_inner(next_id, depth + 1)?
            }
            other => other,
        };

        // Cache objects except large raw streams (> 256 KB) to keep memory footprint minimal
        let should_cache = match &resolved {
            Object::Stream(s) => s.content.len() <= 262_144,
            _ => true,
        };
        if should_cache {
            if let Ok(mut cache) = self.obj_cache.lock() {
                if cache.len() > 8192 {
                    cache.clear();
                }
                cache.insert(id, resolved.clone());
            }
        }
        Some(resolved)
    }

    fn load_from_objstm(&self, container: u32, target_id: u32, depth: usize) -> Option<Object> {
        if let Ok(cache) = self.objstm_cache.lock() {
            if let Some(map) = cache.get(&container) {
                return map.get(&target_id).cloned();
            }
        }

        let container_obj = self.get_object_inner((container, 0), depth + 1)?;
        let Object::Stream(stream) = container_obj else {
            return None;
        };
        let raw = stream_plain_bytes(&stream).ok()?;
        let first = stream.dict.get(b"First").ok()?.as_i64().ok()? as usize;
        if first > raw.len() {
            return None;
        }
        let header_str = std::str::from_utf8(&raw[..first]).ok()?;
        let nums: Vec<u64> = header_str
            .split_whitespace()
            .filter_map(|t| t.parse::<u64>().ok())
            .collect();

        let mut map = HashMap::with_capacity(nums.len() / 2);
        for pair in nums.as_chunks::<2>().0 {
            let oid = pair[0] as u32;
            let rel_off = pair[1] as usize;
            let abs = first.saturating_add(rel_off);
            if abs >= raw.len() {
                continue;
            }
            let mut cur = CursorParser::new(&raw[abs..]);
            if let Some(obj) = cur.parse_object(0) {
                map.insert(oid, obj);
            }
        }

        let result = map.get(&target_id).cloned();
        if let Ok(mut cache) = self.objstm_cache.lock() {
            if cache.len() >= 64 {
                cache.clear();
            }
            cache.insert(container, map);
        }
        result
    }

    pub fn get_object(&self, id: ObjectId) -> Option<Object> {
        self.get_object_inner(id, 0)
    }

    pub fn deref_object(&self, obj: &Object) -> Option<Object> {
        match obj {
            Object::Reference(id) => self.get_object(*id),
            other => Some(other.clone()),
        }
    }

    pub fn get_dictionary(&self, id: ObjectId) -> Option<Dictionary> {
        match self.get_object(id)? {
            Object::Dictionary(d) => Some(d),
            Object::Stream(s) => Some(s.dict),
            _ => None,
        }
    }

    pub fn catalog(&self) -> Option<Dictionary> {
        let root_id = self.trailer.get(b"Root").ok()?.as_reference().ok()?;
        self.get_dictionary(root_id)
    }

    fn root_pages_id(&self) -> Option<ObjectId> {
        *self.root_pages_id.get_or_init(|| {
            let cat = self.catalog()?;
            cat.get(b"Pages").ok()?.as_reference().ok()
        })
    }

    fn load_pages_node(&self, pages_id: ObjectId) -> Option<PagesNodeCache> {
        if let Ok(cache) = self.pages_cache.lock() {
            if let Some(n) = cache.get(&pages_id) {
                return Some(n.clone());
            }
        }
        let dict = self.get_dictionary(pages_id)?;
        let count = dict
            .get(b"Count")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0)
            .max(0) as usize;
        let kids_obj = dict.get(b"Kids").ok()?;
        let kids_arr = match kids_obj {
            Object::Array(a) => a.clone(),
            Object::Reference(rid) => match self.get_object(*rid)? {
                Object::Array(a) => a,
                _ => return None,
            },
            _ => return None,
        };
        let kids: Vec<ObjectId> = kids_arr
            .iter()
            .filter_map(|o| o.as_reference().ok())
            .collect();

        // Check if flat leaf node (fast path: kids.len() == count and first kid is a /Page)
        let is_flat_leaves = !kids.is_empty()
            && kids.len() == count
            && self
                .get_dictionary(kids[0])
                .and_then(|d| d.get(b"Type").ok().and_then(|t| t.as_name().ok()).map(|n| n == b"Page"))
                .unwrap_or(false);

        let node = PagesNodeCache {
            kid_counts: vec![if is_flat_leaves { Some(1) } else { None }; kids.len()],
            kids,
            total_count: count,
            is_flat_leaves,
        };
        if let Ok(mut cache) = self.pages_cache.lock() {
            cache.insert(pages_id, node.clone());
        }
        Some(node)
    }

    fn kid_subtree_count(&self, parent_id: ObjectId, kid_idx: usize, kid_id: ObjectId) -> usize {
        if let Ok(cache) = self.pages_cache.lock() {
            if let Some(p) = cache.get(&parent_id) {
                if let Some(Some(c)) = p.kid_counts.get(kid_idx) {
                    return *c;
                }
            }
        }
        let c = match self.get_dictionary(kid_id) {
            Some(d) => {
                let is_pages = d
                    .get(b"Type")
                    .ok()
                    .and_then(|t| t.as_name().ok())
                    .is_some_and(|n| n == b"Pages")
                    || d.has(b"Kids");
                if is_pages {
                    d.get(b"Count")
                        .ok()
                        .and_then(|o| o.as_i64().ok())
                        .unwrap_or(0)
                        .max(0) as usize
                } else {
                    1
                }
            }
            None => 0,
        };
        if let Ok(mut cache) = self.pages_cache.lock() {
            if let Some(p) = cache.get_mut(&parent_id) {
                if let Some(slot) = p.kid_counts.get_mut(kid_idx) {
                    *slot = Some(c);
                }
            }
        }
        c
    }

    pub fn total_pages(&self) -> usize {
        *self.total_pages_cached.get_or_init(|| {
            let Some(pid) = self.root_pages_id() else {
                return 0;
            };
            self.load_pages_node(pid)
                .map(|n| n.total_count)
                .unwrap_or(0)
        })
    }

    /// Resolve 1-based page number to its page `ObjectId` in O(log N) random-access reads.
    pub fn get_page_id(&self, page_num_1based: usize) -> Option<ObjectId> {
        let total = self.total_pages();
        if page_num_1based < 1 || page_num_1based > total {
            return None;
        }
        let mut cur_node_id = self.root_pages_id()?;
        let mut rem = page_num_1based - 1; // 0-based offset inside cur_node

        for _ in 0..32 {
            let node = self.load_pages_node(cur_node_id)?;
            if node.is_flat_leaves {
                let cand = *node.kids.get(rem)?;
                // Verify it's not an unexpected single-page /Pages wrapper
                if let Some(d) = self.get_dictionary(cand) {
                    if d.has(b"Kids") {
                        cur_node_id = cand;
                        rem = 0;
                        continue;
                    }
                }
                if let Ok(mut map) = self.page_id_to_num_cache.lock() {
                    map.insert(cand, page_num_1based);
                }
                return Some(cand);
            }

            let mut found = None;
            for (idx, &kid_id) in node.kids.iter().enumerate() {
                let c = self.kid_subtree_count(cur_node_id, idx, kid_id);
                if rem < c {
                    found = Some((kid_id, c));
                    break;
                }
                rem -= c;
            }
            let (kid_id, kid_count) = found?;
            if kid_count == 1 {
                if let Some(d) = self.get_dictionary(kid_id) {
                    if d.has(b"Kids") {
                        cur_node_id = kid_id;
                        continue;
                    }
                }
                if let Ok(mut map) = self.page_id_to_num_cache.lock() {
                    map.insert(kid_id, page_num_1based);
                }
                return Some(kid_id);
            }
            cur_node_id = kid_id;
        }
        None
    }

    /// Resolve a page `ObjectId` back to its 1-based page number by walking `/Parent` up to `/Pages`.
    pub fn page_num_for_id(&self, page_id: ObjectId) -> Option<usize> {
        if let Ok(map) = self.page_id_to_num_cache.lock() {
            if let Some(&n) = map.get(&page_id) {
                return Some(n);
            }
        }
        let mut offset = 0usize;
        let mut child_id = page_id;
        for _ in 0..32 {
            let child_dict = self.get_dictionary(child_id)?;
            let Some(parent_id) = child_dict
                .get(b"Parent")
                .ok()
                .and_then(|o| o.as_reference().ok())
            else {
                // Reached root /Pages
                break;
            };
            let parent_node = self.load_pages_node(parent_id)?;
            let pos = parent_node.kids.iter().position(|&k| k == child_id)?;
            if parent_node.is_flat_leaves {
                offset += pos;
            } else {
                for (idx, &kid_id) in parent_node.kids.iter().enumerate().take(pos) {
                    offset += self.kid_subtree_count(parent_id, idx, kid_id);
                }
            }
            child_id = parent_id;
        }
        let num = offset + 1;
        if num >= 1 && num <= self.total_pages().max(num) {
            if let Ok(mut map) = self.page_id_to_num_cache.lock() {
                map.insert(page_id, num);
            }
            Some(num)
        } else {
            None
        }
    }

    pub fn page_dict_val(&self, page_id: ObjectId, key: &[u8]) -> Option<Object> {
        let mut cur_id = Some(page_id);
        for _ in 0..10 {
            let id = cur_id?;
            let dict = self.get_dictionary(id)?;
            if let Ok(obj) = dict.get(key) {
                return Some(obj.clone());
            }
            cur_id = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
        }
        None
    }

    pub fn get_page_content(&self, page_id: ObjectId) -> Option<Vec<u8>> {
        let dict = self.get_dictionary(page_id)?;
        let contents_obj = dict.get(b"Contents").ok()?;
        let mut out = Vec::new();
        let append_stream = |s: &Stream, dst: &mut Vec<u8>| {
            let bytes = stream_plain_bytes(s).unwrap_or_else(|_| s.content.clone());
            if !dst.is_empty() {
                dst.push(b'\n');
            }
            dst.extend_from_slice(&bytes);
        };

        match contents_obj {
            Object::Reference(id) => match self.get_object(*id)? {
                Object::Stream(s) => append_stream(&s, &mut out),
                Object::Array(arr) => {
                    for item in arr {
                        if let Some(Object::Stream(s)) = self.deref_object(&item) {
                            append_stream(&s, &mut out);
                        }
                    }
                }
                _ => return None,
            },
            Object::Array(arr) => {
                for item in arr {
                    if let Some(Object::Stream(s)) = self.deref_object(item) {
                        append_stream(&s, &mut out);
                    }
                }
            }
            Object::Stream(s) => append_stream(s, &mut out),
            _ => return None,
        }
        Some(out)
    }

    pub fn get_page_resources(&self, page_id: ObjectId) -> Option<Dictionary> {
        let res = self.page_dict_val(page_id, b"Resources")?;
        match res {
            Object::Dictionary(d) => Some(d),
            Object::Reference(id) => self.get_dictionary(id),
            _ => None,
        }
    }

    pub fn get_page_fonts(&self, page_id: ObjectId) -> Vec<(Vec<u8>, Dictionary)> {
        let Some(res) = self.get_page_resources(page_id) else {
            return Vec::new();
        };
        let Ok(font_obj) = res.get(b"Font") else {
            return Vec::new();
        };
        let font_dict = match font_obj {
            Object::Dictionary(d) => d.clone(),
            Object::Reference(id) => match self.get_dictionary(*id) {
                Some(d) => d,
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        let mut out = Vec::with_capacity(font_dict.len());
        for (name, val) in font_dict.iter() {
            let d_opt = match val {
                Object::Dictionary(d) => Some(d.clone()),
                Object::Reference(id) => self.get_dictionary(*id),
                _ => None,
            };
            if let Some(d) = d_opt {
                out.push((name.clone(), d));
            }
        }
        out
    }
}

fn decrypt_bytes_safe(ctx: &LazyDecryptCtx, obj_id: ObjectId, obj: &Object) -> Option<Vec<u8>> {
    let raw_len = match obj {
        Object::String(b, _) => b.len(),
        Object::Stream(s) => s.content.len(),
        _ => return None,
    };
    if raw_len == 0 {
        return Some(Vec::new());
    }
    if ctx.is_aes && (raw_len < 32 || !raw_len.is_multiple_of(16)) {
        return None;
    }
    encryption::decrypt_object(&ctx.key, obj_id, obj, ctx.is_aes).ok()
}

/// Decrypt only top-level indirect Streams and Strings (matching `lopdf::Document::decrypt`),
/// avoiding recursing into unencrypted dictionary/array byte strings where AES PKCS7 would panic.
fn decrypt_indirect_object(ctx: &LazyDecryptCtx, obj_id: ObjectId, obj: &mut Object) {
    match obj {
        Object::String(_, _) => {
            if let Some(pt) = decrypt_bytes_safe(ctx, obj_id, obj) {
                if let Object::String(ref mut content, _) = obj {
                    *content = pt;
                }
            }
        }
        Object::Stream(ref mut stream) => {
            let is_crypt_identity = stream
                .dict
                .get(b"Filter")
                .ok()
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| n == b"Crypt");
            if !is_crypt_identity {
                if let Some(pt) = decrypt_bytes_safe(
                    ctx,
                    obj_id,
                    &Object::String(stream.content.clone(), StringFormat::Literal),
                ) {
                    stream.content = pt;
                }
            }
        }
        _ => {}
    }
}

/// Try to parse a classic `xref` table (one or more subsections) followed by `trailer << ... >>`.
fn try_parse_classic_xref(buf: &[u8]) -> Option<(Vec<(u32, LazyXrefEntry)>, Dictionary)> {
    let mut cur = CursorParser::new(buf);
    cur.skip_ws_and_comments();
    if !cur.consume_keyword(b"xref") {
        return None;
    }
    let mut entries = Vec::new();
    loop {
        cur.skip_ws_and_comments();
        if cur.pos >= buf.len() {
            return None; // need larger chunk
        }
        if cur.consume_keyword(b"trailer") {
            cur.skip_ws_and_comments();
            let obj = cur.parse_object(0)?;
            let Object::Dictionary(dict) = obj else {
                return None;
            };
            return Some((entries, dict));
        }
        let first_id = cur.parse_u64()? as u32;
        cur.skip_ws_and_comments();
        let count = cur.parse_u64()? as u32;
        entries.reserve(count as usize);
        for i in 0..count {
            cur.skip_ws_and_comments();
            let offset = cur.parse_u64()?;
            cur.skip_ws_and_comments();
            let gen = cur.parse_u64()? as u16;
            cur.skip_ws_and_comments();
            let flag = cur.next_byte()?;
            if flag == b'n' && offset > 0 {
                entries.push((
                    first_id.wrapping_add(i),
                    LazyXrefEntry::Normal { offset, _gen: gen },
                ));
            }
        }
    }
}

#[inline]
fn is_pdf_ws(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

#[inline]
fn is_pdf_delim(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

struct CursorParser<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> CursorParser<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[inline]
    fn peek(&self) -> Option<u8> {
        self.buf.get(self.pos).copied()
    }

    #[inline]
    fn next_byte(&mut self) -> Option<u8> {
        let b = *self.buf.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn starts_with(&self, pat: &[u8]) -> bool {
        self.buf.get(self.pos..).is_some_and(|s| s.starts_with(pat))
    }

    fn skip_ws_and_comments(&mut self) {
        while self.pos < self.buf.len() {
            let b = self.buf[self.pos];
            if is_pdf_ws(b) {
                self.pos += 1;
            } else if b == b'%' {
                self.pos += 1;
                while self.pos < self.buf.len()
                    && self.buf[self.pos] != b'\n'
                    && self.buf[self.pos] != b'\r'
                {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn consume_keyword(&mut self, kw: &[u8]) -> bool {
        if !self.starts_with(kw) {
            return false;
        }
        let after = self.pos + kw.len();
        if let Some(&b) = self.buf.get(after) {
            if !is_pdf_ws(b) && !is_pdf_delim(b) {
                return false;
            }
        }
        self.pos = after;
        true
    }

    fn parse_u64(&mut self) -> Option<u64> {
        let start = self.pos;
        let mut val = 0u64;
        while let Some(&b) = self.buf.get(self.pos) {
            if b.is_ascii_digit() {
                val = val.checked_mul(10)?.checked_add((b - b'0') as u64)?;
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos > start {
            Some(val)
        } else {
            None
        }
    }

    fn parse_object(&mut self, depth: usize) -> Option<Object> {
        if depth > 64 {
            return None;
        }
        self.skip_ws_and_comments();
        let b = self.peek()?;
        match b {
            b'/' => Some(Object::Name(self.parse_name()?)),
            b'(' => Some(Object::String(
                self.parse_literal_string()?,
                StringFormat::Literal,
            )),
            b'<' => {
                if self.starts_with(b"<<") {
                    Some(Object::Dictionary(self.parse_dictionary(depth + 1)?))
                } else {
                    Some(Object::String(
                        self.parse_hex_string()?,
                        StringFormat::Hexadecimal,
                    ))
                }
            }
            b'[' => Some(Object::Array(self.parse_array(depth + 1)?)),
            b't' if self.consume_keyword(b"true") => Some(Object::Boolean(true)),
            b'f' if self.consume_keyword(b"false") => Some(Object::Boolean(false)),
            b'n' if self.consume_keyword(b"null") => Some(Object::Null),
            b'+' | b'-' | b'.' | b'0'..=b'9' => self.parse_number_or_ref(),
            _ => None,
        }
    }

    fn parse_name(&mut self) -> Option<Vec<u8>> {
        if self.next_byte()? != b'/' {
            return None;
        }
        let mut out = Vec::new();
        while let Some(&b) = self.buf.get(self.pos) {
            if is_pdf_ws(b) || is_pdf_delim(b) {
                break;
            }
            if b == b'#' && self.pos + 2 < self.buf.len() {
                if let (Some(hi), Some(lo)) =
                    (hex_val(self.buf[self.pos + 1]), hex_val(self.buf[self.pos + 2]))
                {
                    out.push((hi << 4) | lo);
                    self.pos += 3;
                    continue;
                }
            }
            out.push(b);
            self.pos += 1;
        }
        Some(out)
    }

    fn parse_literal_string(&mut self) -> Option<Vec<u8>> {
        if self.next_byte()? != b'(' {
            return None;
        }
        let mut out = Vec::new();
        let mut paren_depth = 1u32;
        while let Some(b) = self.next_byte() {
            match b {
                b'\\' => {
                    let esc = self.next_byte()?;
                    match esc {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'(' | b')' | b'\\' => out.push(esc),
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut val = (esc - b'0') as u32;
                            for _ in 0..2 {
                                if let Some(d @ b'0'..=b'7') = self.peek() {
                                    val = val * 8 + (d - b'0') as u32;
                                    self.pos += 1;
                                } else {
                                    break;
                                }
                            }
                            out.push((val & 0xFF) as u8);
                        }
                        other => out.push(other),
                    }
                }
                b'(' => {
                    paren_depth += 1;
                    out.push(b'(');
                }
                b')' => {
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        return Some(out);
                    }
                    out.push(b')');
                }
                other => out.push(other),
            }
        }
        None
    }

    fn parse_hex_string(&mut self) -> Option<Vec<u8>> {
        if self.next_byte()? != b'<' {
            return None;
        }
        let mut out = Vec::new();
        let mut hi: Option<u8> = None;
        while let Some(b) = self.next_byte() {
            if b == b'>' {
                if let Some(h) = hi {
                    out.push(h << 4);
                }
                return Some(out);
            }
            if is_pdf_ws(b) {
                continue;
            }
            if let Some(v) = hex_val(b) {
                if let Some(h) = hi.take() {
                    out.push((h << 4) | v);
                } else {
                    hi = Some(v);
                }
            }
        }
        None
    }

    fn parse_array(&mut self, depth: usize) -> Option<Vec<Object>> {
        if self.next_byte()? != b'[' {
            return None;
        }
        let mut arr = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek()? == b']' {
                self.pos += 1;
                return Some(arr);
            }
            arr.push(self.parse_object(depth)?);
        }
    }

    fn parse_dictionary(&mut self, depth: usize) -> Option<Dictionary> {
        if !self.starts_with(b"<<") {
            return None;
        }
        self.pos += 2;
        let mut dict = Dictionary::new();
        loop {
            self.skip_ws_and_comments();
            if self.starts_with(b">>") {
                self.pos += 2;
                return Some(dict);
            }
            if self.pos >= self.buf.len() {
                return None;
            }
            let key = self.parse_name()?;
            let val = self.parse_object(depth)?;
            dict.set(key, val);
        }
    }

    fn parse_number_or_ref(&mut self) -> Option<Object> {
        let start = self.pos;
        let mut is_real = false;
        let mut is_signed = false;
        if let Some(b'+' | b'-') = self.peek() {
            is_signed = true;
            self.pos += 1;
        }
        while let Some(&b) = self.buf.get(self.pos) {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else if b == b'.' && !is_real {
                is_real = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        let token = std::str::from_utf8(&self.buf[start..self.pos]).ok()?;
        if is_real {
            let f = token.parse::<f32>().ok()?;
            return Some(Object::Real(f));
        }
        let int_val = token.parse::<i64>().ok()?;

        // Look ahead for `<gen> R` indirect reference
        if !is_signed && int_val >= 0 {
            let saved = self.pos;
            self.skip_ws_and_comments();
            if let Some(gen_val) = self.parse_u64() {
                self.skip_ws_and_comments();
                if self.consume_keyword(b"R") {
                    return Some(Object::Reference((int_val as u32, gen_val as u16)));
                }
            }
            self.pos = saved;
        }

        Some(Object::Integer(int_val))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_eof_strips_trailing_cnki_xml() {
        let raw = b"%PDF-1.6\n...%%EOF\n<FileProperty><Type>DISSERTATION</Type></FileProperty>";
        let trimmed = trim_to_last_eof(raw).unwrap();
        assert_eq!(trimmed, b"%PDF-1.6\n...%%EOF\n");
    }

    #[test]
    fn parser_handles_refs_strings_names_and_dicts() {
        let data = b"<< /Type /Page /Parent 2 0 R /Title (Hello \\(PDF\\) \\101) /Hex <4142> /Arr [1 2.5 -3 true null] /Name#20Key /Ok >>";
        let mut cur = CursorParser::new(data);
        let obj = cur.parse_object(0).unwrap();
        let Object::Dictionary(d) = obj else {
            panic!("expected dict");
        };
        assert_eq!(d.get(b"Type").unwrap().as_name().unwrap(), b"Page");
        assert_eq!(d.get(b"Parent").unwrap().as_reference().unwrap(), (2, 0));
        assert_eq!(d.get(b"Title").unwrap().as_str().unwrap(), b"Hello (PDF) A");
        assert_eq!(d.get(b"Hex").unwrap().as_str().unwrap(), b"AB");
        assert_eq!(d.get(b"Name Key").unwrap().as_name().unwrap(), b"Ok");
        let arr = d.get(b"Arr").unwrap().as_array().unwrap();
        assert_eq!(arr.len(), 5);
    }
}
