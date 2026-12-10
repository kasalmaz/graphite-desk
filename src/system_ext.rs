use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::copy_nonoverlapping;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_BITFIELDS, BI_RGB};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{ShellExecuteW, DROPFILES};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CF_DIB_U32: u32 = 8;
const CF_UNICODETEXT_U32: u32 = 13;
const CF_HDROP_U32: u32 = 15;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize)]
pub struct ClipboardEntry {
    pub text: String,
    pub preview: String,
    pub is_url: bool,
    pub ts: u64,
}

pub struct ClipboardTracker {
    last_seq: u32,
    history: VecDeque<ClipboardEntry>,
}

impl ClipboardTracker {
    pub fn new() -> Self {
        let mut tracker = Self {
            last_seq: 0,
            history: VecDeque::new(),
        };
        tracker.poll();
        tracker
    }

    pub fn poll(&mut self) -> Vec<ClipboardEntry> {
        let seq = unsafe { GetClipboardSequenceNumber() };
        if seq != self.last_seq {
            self.last_seq = seq;
            if let Some(raw) = read_clipboard_text() {
                let normalized = raw.trim().to_string();
                if !normalized.is_empty() && normalized.chars().count() <= 1500 {
                    self.history.retain(|e| e.text != normalized);
                    let preview: String = normalized.replace('\r', "").replace('\n', " ").chars().take(120).collect();
                    let is_url = normalized.starts_with("http://") || normalized.starts_with("https://");
                    self.history.push_front(ClipboardEntry {
                        text: normalized,
                        preview,
                        is_url,
                        ts: unix_now(),
                    });
                    while self.history.len() > 12 {
                        self.history.pop_back();
                    }
                }
            }
        }
        self.history.iter().cloned().collect()
    }
}

fn open_clipboard_with_retry() -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        match unsafe { OpenClipboard(HWND::default()) } {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!("Не удалось открыть буфер обмена: {last_err}"))
}

fn read_clipboard_text_unlocked() -> Option<String> {
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT_U32).ok()?;
        let hglobal = HGLOBAL(handle.0);
        let max_bytes = GlobalSize(hglobal);
        let ptr = GlobalLock(hglobal) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let max_chars = (max_bytes / 2).min(65536);
        let mut len = 0usize;
        while len < max_chars && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        let _ = GlobalUnlock(hglobal);
        Some(text)
    }
}

fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let res = read_clipboard_text_unlocked();
        let _ = CloseClipboard();
        res
    }
}

pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;

    unsafe {
        open_clipboard_with_retry()?;
        let _ = EmptyClipboard();

        let hmem = match GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseClipboard();
                return Err(format!("Ошибка памяти буфера: {e}"));
            }
        };

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err("Не удалось заблокировать память буфера".into());
        }
        copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, byte_len);
        let _ = GlobalUnlock(hmem);

        let set_res = SetClipboardData(CF_UNICODETEXT_U32, HANDLE(hmem.0));
        let _ = CloseClipboard();
        set_res.map(|_| ()).map_err(|e| format!("Не удалось записать в буфер: {e}"))
    }
}

pub fn write_clipboard_files(paths: &[PathBuf], is_cut: bool) -> Result<(), String> {
    let valid: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).cloned().collect();
    if valid.is_empty() {
        return Err("Файл не найден на диске".into());
    }

    let mut wide_paths: Vec<u16> = Vec::new();
    for p in &valid {
        let s = p.to_string_lossy();
        wide_paths.extend(s.encode_utf16());
        wide_paths.push(0);
    }
    wide_paths.push(0);

    let header_size = size_of::<DROPFILES>();
    let total_bytes = header_size + wide_paths.len() * 2;

    unsafe {
        open_clipboard_with_retry()?;
        let _ = EmptyClipboard();

        let hmem = match GlobalAlloc(GMEM_MOVEABLE, total_bytes) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseClipboard();
                return Err(format!("Ошибка памяти буфера: {e}"));
            }
        };

        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err("Не удалось заблокировать память буфера".into());
        }

        let df = DROPFILES {
            pFiles: header_size as u32,
            pt: Default::default(),
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        copy_nonoverlapping(&df as *const _ as *const u8, ptr, header_size);
        copy_nonoverlapping(
            wide_paths.as_ptr() as *const u8,
            ptr.add(header_size),
            wide_paths.len() * 2,
        );
        let _ = GlobalUnlock(hmem);

        let set_res = SetClipboardData(CF_HDROP_U32, HANDLE(hmem.0));
        if let Err(e) = set_res {
            let _ = CloseClipboard();
            return Err(format!("Не удалось скопировать файл в буфер: {e}"));
        }

        // Устанавливаем Preferred DropEffect (1 = Copy, 2 = Move/Cut) для Проводника Windows
        let fmt_eff = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if fmt_eff != 0 {
            if let Ok(heff) = GlobalAlloc(GMEM_MOVEABLE, 4) {
                let eff_ptr = GlobalLock(heff) as *mut u8;
                if !eff_ptr.is_null() {
                    let eff_val = if is_cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
                    copy_nonoverlapping(eff_val.to_le_bytes().as_ptr(), eff_ptr, 4);
                    let _ = GlobalUnlock(heff);
                    let _ = SetClipboardData(fmt_eff, HANDLE(heff.0));
                }
            }
        }

        let _ = CloseClipboard();
        Ok(())
    }
}

enum ClipboardPayload {
    Files { paths: Vec<PathBuf>, is_move: bool },
    PngBytes(Vec<u8>),
    Text(String),
    Empty,
}

fn read_clipboard_payload() -> Result<ClipboardPayload, String> {
    open_clipboard_with_retry()?;
    let payload = unsafe {
        if IsClipboardFormatAvailable(CF_HDROP_U32).is_ok() {
            let paths = read_clipboard_hdrop_unlocked();
            if !paths.is_empty() {
                let is_move = read_clipboard_drop_effect_is_move_unlocked();
                ClipboardPayload::Files { paths, is_move }
            } else {
                ClipboardPayload::Empty
            }
        } else if let Some(png) = read_clipboard_image_unlocked() {
            ClipboardPayload::PngBytes(png)
        } else if let Some(txt) = read_clipboard_text_unlocked() {
            if !txt.trim().is_empty() {
                ClipboardPayload::Text(txt)
            } else {
                ClipboardPayload::Empty
            }
        } else {
            ClipboardPayload::Empty
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    Ok(payload)
}

unsafe fn read_clipboard_drop_effect_is_move_unlocked() -> bool {
    let fmt_eff = RegisterClipboardFormatW(w!("Preferred DropEffect"));
    if fmt_eff == 0 || IsClipboardFormatAvailable(fmt_eff).is_err() {
        return false;
    }
    let Ok(handle) = GetClipboardData(fmt_eff) else {
        return false;
    };
    let hglobal = HGLOBAL(handle.0);
    if GlobalSize(hglobal) < 4 {
        return false;
    }
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return false;
    }
    let mut buf = [0u8; 4];
    copy_nonoverlapping(ptr, buf.as_mut_ptr(), 4);
    let _ = GlobalUnlock(hglobal);
    let val = u32::from_le_bytes(buf);
    (val & DROPEFFECT_MOVE) != 0
}

unsafe fn read_clipboard_hdrop_unlocked() -> Vec<PathBuf> {
    let Ok(handle) = GetClipboardData(CF_HDROP_U32) else {
        return Vec::new();
    };
    let hglobal = HGLOBAL(handle.0);
    let total_size = GlobalSize(hglobal);
    if total_size < size_of::<DROPFILES>() {
        return Vec::new();
    }
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return Vec::new();
    }

    let df = std::ptr::read_unaligned(ptr as *const DROPFILES);
    let offset = df.pFiles as usize;
    let mut out = Vec::new();

    if offset < total_size {
        let data = std::slice::from_raw_parts(ptr.add(offset), total_size - offset);
        if df.fWide.as_bool() {
            let mut i = 0usize;
            let mut cur: Vec<u16> = Vec::new();
            while i + 1 < data.len() {
                let code = u16::from_le_bytes([data[i], data[i + 1]]);
                i += 2;
                if code == 0 {
                    if cur.is_empty() {
                        break;
                    }
                    let s = String::from_utf16_lossy(&cur);
                    out.push(PathBuf::from(s));
                    cur.clear();
                } else {
                    cur.push(code);
                }
            }
        } else {
            let mut cur: Vec<u8> = Vec::new();
            for &b in data {
                if b == 0 {
                    if cur.is_empty() {
                        break;
                    }
                    let s = String::from_utf8_lossy(&cur).to_string();
                    out.push(PathBuf::from(s));
                    cur.clear();
                } else {
                    cur.push(b);
                }
            }
        }
    }

    let _ = GlobalUnlock(hglobal);
    out
}

unsafe fn read_clipboard_image_unlocked() -> Option<Vec<u8>> {
    let fmt_png = RegisterClipboardFormatW(w!("PNG"));
    if fmt_png != 0 && IsClipboardFormatAvailable(fmt_png).is_ok() {
        if let Ok(handle) = GetClipboardData(fmt_png) {
            let hglobal = HGLOBAL(handle.0);
            let total_size = GlobalSize(hglobal);
            if total_size > 8 && total_size <= 64 * 1024 * 1024 {
                let ptr = GlobalLock(hglobal) as *const u8;
                if !ptr.is_null() {
                    let slice = std::slice::from_raw_parts(ptr, total_size);
                    let bytes = slice.to_vec();
                    let _ = GlobalUnlock(hglobal);
                    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                        return Some(bytes);
                    }
                }
            }
        }
    }

    if IsClipboardFormatAvailable(CF_DIB_U32).is_ok() {
        if let Ok(handle) = GetClipboardData(CF_DIB_U32) {
            let hglobal = HGLOBAL(handle.0);
            let total_size = GlobalSize(hglobal);
            if total_size >= size_of::<BITMAPINFOHEADER>() && total_size <= 64 * 1024 * 1024 {
                let ptr = GlobalLock(hglobal) as *const u8;
                if !ptr.is_null() {
                    let slice = std::slice::from_raw_parts(ptr, total_size);
                    let res = dib_to_png(slice);
                    let _ = GlobalUnlock(hglobal);
                    if res.is_some() {
                        return res;
                    }
                }
            }
        }
    }

    None
}

fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    let bih = unsafe { std::ptr::read_unaligned(dib.as_ptr() as *const BITMAPINFOHEADER) };
    let header_size = bih.biSize as usize;
    if header_size < size_of::<BITMAPINFOHEADER>() || header_size > dib.len() {
        return None;
    }

    let w_i32 = bih.biWidth;
    let h_i32 = bih.biHeight;
    if w_i32 <= 0 || w_i32 > 8192 || h_i32 == 0 || h_i32.abs() > 8192 {
        return None;
    }

    let width = w_i32 as u32;
    let height = h_i32.unsigned_abs();
    let top_down = h_i32 < 0;
    let bpp = bih.biBitCount;
    let compression = bih.biCompression;

    if bpp != 24 && bpp != 32 {
        return None;
    }
    if compression != BI_RGB.0 && compression != BI_BITFIELDS.0 {
        return None;
    }

    let mut pixel_offset = header_size;
    if header_size == 40 && compression == BI_BITFIELDS.0 {
        pixel_offset = pixel_offset.saturating_add(12);
    } else if bih.biClrUsed > 0 {
        pixel_offset = pixel_offset.saturating_add((bih.biClrUsed as usize) * 4);
    }

    let row_stride = (((width as usize * bpp as usize) + 31) / 32) * 4;
    let needed = pixel_offset.checked_add(row_stride.checked_mul(height as usize)?)?;
    if needed > dib.len() {
        return None;
    }

    let pixels = &dib[pixel_offset..needed];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);

    let mut any_alpha = false;
    if bpp == 32 {
        'scan: for y in 0..(height as usize) {
            let row = &pixels[y * row_stride..y * row_stride + (width as usize) * 4];
            for px in row.chunks_exact(4) {
                if px[3] != 0 {
                    any_alpha = true;
                    break 'scan;
                }
            }
        }
    }

    for y in 0..(height as usize) {
        let src_y = if top_down { y } else { (height as usize) - 1 - y };
        let row = &pixels[src_y * row_stride..];
        if bpp == 32 {
            for px in row[..(width as usize) * 4].chunks_exact(4) {
                rgba.push(px[2]);
                rgba.push(px[1]);
                rgba.push(px[0]);
                rgba.push(if any_alpha { px[3] } else { 255 });
            }
        } else {
            for px in row[..(width as usize) * 3].chunks_exact(3) {
                rgba.push(px[2]);
                rgba.push(px[1]);
                rgba.push(px[0]);
                rgba.push(255);
            }
        }
    }

    Some(crate::icons::encode_rgba_png(width, height, &rgba))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShelfItem {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub size_bytes: u64,
    pub stored_path: String,
    pub text_preview: String,
    pub added_ts: u64,
}

pub struct ShelfManager {
    shelf_dir: PathBuf,
    index_path: PathBuf,
    lock: Mutex<()>,
}

impl ShelfManager {
    pub fn new(root_dir: &Path) -> Self {
        let shelf_dir = root_dir.join("storage").join("shelf");
        let _ = fs::create_dir_all(&shelf_dir);
        let index_path = shelf_dir.join("index.json");
        Self {
            shelf_dir,
            index_path,
            lock: Mutex::new(()),
        }
    }

    fn load_unlocked(&self) -> Vec<ShelfItem> {
        let mut items: Vec<ShelfItem> = fs::read_to_string(&self.index_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let mut changed = false;

        let before = items.len();
        items.retain(|it| it.kind != "file" || Path::new(&it.stored_path).exists());
        if items.len() != before {
            changed = true;
        }

        for it in &mut items {
            if it.kind == "file" {
                if let Ok(meta) = fs::metadata(&it.stored_path) {
                    let size = if meta.is_file() { meta.len() } else { 0 };
                    if it.size_bytes != size {
                        it.size_bytes = size;
                        changed = true;
                    }
                }
            }
        }

        if let Ok(entries) = fs::read_dir(&self.shelf_dir) {
            let mut known_paths: Vec<String> = items
                .iter()
                .filter(|it| it.kind == "file" && !it.stored_path.is_empty())
                .map(|it| normalize_win_path(Path::new(&it.stored_path)))
                .collect();

            let mut discovered: Vec<(u64, ShelfItem)> = Vec::new();
            for (idx, entry) in entries.flatten().enumerate() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name == "index.json" || name.starts_with('.') {
                    continue;
                }
                let norm = normalize_win_path(&path);
                if known_paths.iter().any(|k| k == &norm) {
                    continue;
                }
                known_paths.push(norm);

                let meta = fs::metadata(&path).ok();
                let size_bytes = meta
                    .as_ref()
                    .map(|m| if m.is_file() { m.len() } else { 0 })
                    .unwrap_or(0);
                let ts = meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or_else(unix_now);

                discovered.push((
                    ts,
                    ShelfItem {
                        id: format!("sh_{}_{}", unix_nanos(), idx),
                        kind: "file".to_string(),
                        name,
                        size_bytes,
                        stored_path: path.to_string_lossy().to_string(),
                        text_preview: String::new(),
                        added_ts: ts,
                    },
                ));
            }

            if !discovered.is_empty() {
                discovered.sort_by(|a, b| b.0.cmp(&a.0));
                for (_, item) in discovered.into_iter().rev() {
                    items.insert(0, item);
                }
                changed = true;
            }
        }

        if changed {
            self.save_unlocked(&items);
        }
        items
    }

    pub fn shelf_fingerprint(&self) -> u64 {
        let mut hash: u64 = 14695981039346656037;
        let Ok(entries) = fs::read_dir(&self.shelf_dir) else {
            return hash;
        };
        let mut recs: Vec<(String, u64, u128)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "index.json" || name.starts_with('.') {
                continue;
            }
            let meta = entry.metadata().ok();
            let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let mtime = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            recs.push((name, len, mtime));
        }
        recs.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, len, mtime) in recs {
            for &b in name.as_bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(1099511628211);
            }
            hash ^= len;
            hash = hash.wrapping_mul(1099511628211);
            hash ^= mtime as u64;
            hash = hash.wrapping_mul(1099511628211);
        }
        hash
    }

    fn save_unlocked(&self, items: &[ShelfItem]) {
        let _ = fs::create_dir_all(&self.shelf_dir);
        if let Ok(json) = serde_json::to_string_pretty(items) {
            let _ = fs::write(&self.index_path, json);
        }
    }

    pub fn list(&self) -> Vec<ShelfItem> {
        let _g = self.lock.lock().unwrap();
        self.load_unlocked()
    }

    pub fn add_file_base64(&self, file_name: &str, data_url_or_b64: &str) -> Result<ShelfItem, String> {
        let b64_part = match data_url_or_b64.split_once(",") {
            Some((_, rest)) => rest,
            None => data_url_or_b64,
        };
        let bytes = STANDARD
            .decode(b64_part.trim())
            .map_err(|e| format!("Не удалось прочитать файл: {e}"))?;

        let clean_name = sanitize_filename(file_name);
        let _g = self.lock.lock().unwrap();
        let _ = fs::create_dir_all(&self.shelf_dir);
        let mut items = self.load_unlocked();

        let target_path = unique_path(&self.shelf_dir, &clean_name);
        fs::write(&target_path, &bytes).map_err(|e| format!("Ошибка записи файла: {e}"))?;

        let actual_name = target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&clean_name)
            .to_string();

        let item = ShelfItem {
            id: format!("sh_{}", unix_nanos()),
            kind: "file".to_string(),
            name: actual_name,
            size_bytes: bytes.len() as u64,
            stored_path: target_path.to_string_lossy().to_string(),
            text_preview: String::new(),
            added_ts: unix_now(),
        };

        items.insert(0, item.clone());
        self.save_unlocked(&items);
        Ok(item)
    }

    pub fn add_text(&self, text: &str) -> Result<ShelfItem, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("Пустой текст".into());
        }
        let is_link = trimmed.starts_with("http://") || trimmed.starts_with("https://");
        let first_line = trimmed.lines().next().unwrap_or(trimmed).trim();
        let name: String = first_line.chars().take(48).collect();
        let preview: String = trimmed.chars().take(160).collect();

        let item = ShelfItem {
            id: format!("sh_{}", unix_nanos()),
            kind: if is_link { "link" } else { "text" }.to_string(),
            name: if name.is_empty() { "Заметка".into() } else { name },
            size_bytes: trimmed.len() as u64,
            stored_path: if is_link { trimmed.to_string() } else { String::new() },
            text_preview: trimmed.to_string(),
            added_ts: unix_now(),
        };

        let _g = self.lock.lock().unwrap();
        let mut items = self.load_unlocked();
        items.insert(0, ShelfItem { text_preview: preview, ..item.clone() });
        // Для текста храним полный текст в stored_path, если это не link, или в text_preview
        items[0].text_preview = trimmed.to_string();
        self.save_unlocked(&items);
        Ok(item)
    }

    pub fn copy_to_clipboard(&self, id: &str) -> Result<String, String> {
        let _g = self.lock.lock().unwrap();
        let items = self.load_unlocked();
        let item = items
            .into_iter()
            .find(|it| it.id == id)
            .ok_or_else(|| "Элемент не найден".to_string())?;

        if item.kind == "file" {
            write_clipboard_files(&[PathBuf::from(&item.stored_path)], false)?;
            Ok("Скопировано (Ctrl+V)".into())
        } else {
            let txt = if !item.text_preview.is_empty() {
                item.text_preview
            } else {
                item.stored_path
            };
            write_clipboard_text(&txt)?;
            Ok("Скопировано в буфер".into())
        }
    }

    pub fn cut_to_clipboard(&self, id: &str) -> Result<(String, bool), String> {
        let _g = self.lock.lock().unwrap();
        let mut items = self.load_unlocked();
        let pos = items
            .iter()
            .position(|it| it.id == id)
            .ok_or_else(|| "Элемент не найден".to_string())?;

        if items[pos].kind == "file" {
            write_clipboard_files(&[PathBuf::from(&items[pos].stored_path)], true)?;
            Ok(("Вырезано (Ctrl+V в папку)".into(), false))
        } else {
            let txt = if !items[pos].text_preview.is_empty() {
                items[pos].text_preview.clone()
            } else {
                items[pos].stored_path.clone()
            };
            write_clipboard_text(&txt)?;
            items.remove(pos);
            self.save_unlocked(&items);
            Ok(("Вырезано в буфер".into(), true))
        }
    }

    pub fn rename_item(&self, id: &str, new_name: &str) -> Result<ShelfItem, String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err("Имя не может быть пустым".into());
        }

        let _g = self.lock.lock().unwrap();
        let mut items = self.load_unlocked();
        let pos = items
            .iter()
            .position(|it| it.id == id)
            .ok_or_else(|| "Элемент не найден".to_string())?;

        if items[pos].kind == "file" {
            let old_path = PathBuf::from(&items[pos].stored_path);
            if !old_path.exists() {
                return Err("Файл не найден на диске".into());
            }

            let mut final_name = sanitize_filename(trimmed);
            if old_path.is_file() && !trimmed.contains('.') {
                if let Some(ext) = old_path.extension().and_then(|e| e.to_str()) {
                    if !ext.is_empty() {
                        final_name = sanitize_filename(&format!("{trimmed}.{ext}"));
                    }
                }
            }

            if final_name == items[pos].name {
                return Ok(items[pos].clone());
            }

            let target_path = if final_name.to_lowercase() == items[pos].name.to_lowercase() {
                self.shelf_dir.join(&final_name)
            } else {
                unique_path(&self.shelf_dir, &final_name)
            };

            fs::rename(&old_path, &target_path)
                .map_err(|e| format!("Не удалось переименовать файл: {e}"))?;

            let actual_name = target_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&final_name)
                .to_string();

            items[pos].name = actual_name;
            items[pos].stored_path = target_path.to_string_lossy().to_string();
            let updated = items[pos].clone();
            self.save_unlocked(&items);
            Ok(updated)
        } else {
            items[pos].name = trimmed.chars().take(80).collect();
            let updated = items[pos].clone();
            self.save_unlocked(&items);
            Ok(updated)
        }
    }

    pub fn paste_from_clipboard(&self) -> Result<(Vec<ShelfItem>, String), String> {
        let payload = read_clipboard_payload()?;
        match payload {
            ClipboardPayload::Empty => Err("В буфере нет файла, картинки или текста".into()),
            ClipboardPayload::Text(txt) => {
                let item = self.add_text(&txt)?;
                Ok((vec![item], "Вставлено из буфера".into()))
            }
            ClipboardPayload::PngBytes(bytes) => {
                let _g = self.lock.lock().unwrap();
                let _ = fs::create_dir_all(&self.shelf_dir);
                let mut items = self.load_unlocked();
                let base_name = format!("screenshot_{}.png", unix_now());
                let target_path = unique_path(&self.shelf_dir, &base_name);
                fs::write(&target_path, &bytes)
                    .map_err(|e| format!("Ошибка сохранения скриншота: {e}"))?;

                let actual_name = target_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&base_name)
                    .to_string();

                let item = ShelfItem {
                    id: format!("sh_{}", unix_nanos()),
                    kind: "file".to_string(),
                    name: actual_name,
                    size_bytes: bytes.len() as u64,
                    stored_path: target_path.to_string_lossy().to_string(),
                    text_preview: String::new(),
                    added_ts: unix_now(),
                };

                items.insert(0, item.clone());
                self.save_unlocked(&items);
                Ok((vec![item], "Скриншот добавлен".into()))
            }
            ClipboardPayload::Files { paths, is_move } => {
                let _g = self.lock.lock().unwrap();
                let _ = fs::create_dir_all(&self.shelf_dir);
                let mut items = self.load_unlocked();
                let mut added = Vec::new();

                for (idx, src) in paths.into_iter().enumerate() {
                    if !src.exists() {
                        continue;
                    }
                    if is_move && is_inside_dir(&src, &self.shelf_dir) {
                        continue;
                    }
                    let raw_name = src
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("file.bin");
                    let clean_name = sanitize_filename(raw_name);
                    let dst = unique_path(&self.shelf_dir, &clean_name);

                    let size_bytes = if src.is_file() {
                        if is_move {
                            if fs::rename(&src, &dst).is_err() {
                                fs::copy(&src, &dst)
                                    .map_err(|e| format!("Ошибка копирования {clean_name}: {e}"))?;
                                let _ = remove_path_with_retries(&src);
                            }
                        } else {
                            fs::copy(&src, &dst)
                                .map_err(|e| format!("Ошибка копирования {clean_name}: {e}"))?;
                        }
                        fs::metadata(&dst).map(|m| m.len()).unwrap_or(0)
                    } else if src.is_dir() {
                        let mut file_count = 0usize;
                        let mut total_bytes = 0u64;
                        copy_dir_recursive(&src, &dst, &mut file_count, &mut total_bytes)?;
                        if is_move {
                            let _ = remove_path_with_retries(&src);
                        }
                        0
                    } else {
                        continue;
                    };

                    let actual_name = dst
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&clean_name)
                        .to_string();

                    let item = ShelfItem {
                        id: format!("sh_{}_{}", unix_nanos(), idx),
                        kind: "file".to_string(),
                        name: actual_name,
                        size_bytes,
                        stored_path: dst.to_string_lossy().to_string(),
                        text_preview: String::new(),
                        added_ts: unix_now(),
                    };
                    items.insert(0, item.clone());
                    added.push(item);
                }

                if added.is_empty() {
                    return Err("Не удалось вставить файлы из буфера".into());
                }
                self.save_unlocked(&items);
                let msg = if added.len() == 1 {
                    format!("Вставлено: {}", added[0].name)
                } else {
                    format!("Вставлено: {} шт.", added.len())
                };
                Ok((added, msg))
            }
        }
    }

    pub fn open_item(&self, id: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let items = self.load_unlocked();
        let item = items
            .into_iter()
            .find(|it| it.id == id)
            .ok_or_else(|| "Элемент не найден".to_string())?;

        if item.stored_path.is_empty() {
            let txt = item.text_preview;
            drop(_g);
            return write_clipboard_text(&txt);
        }

        let wide: Vec<u16> = item.stored_path.encode_utf16().chain(std::iter::once(0)).collect();
        let res = unsafe {
            ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if res.0 as isize > 32 {
            Ok(())
        } else {
            Err("Не удалось открыть элемент".into())
        }
    }

    pub fn reveal_item(&self, id: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let items = self.load_unlocked();
        let item = items
            .into_iter()
            .find(|it| it.id == id)
            .ok_or_else(|| "Элемент не найден".to_string())?;
        if item.kind != "file" {
            return Err("Показать в папке можно только файл".into());
        }
        reveal_in_explorer(Path::new(&item.stored_path));
        Ok(())
    }

    pub fn remove_item(&self, id: &str) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let mut items = self.load_unlocked();
        if let Some(pos) = items.iter().position(|it| it.id == id) {
            if items[pos].kind == "file" && !items[pos].stored_path.is_empty() {
                let p = Path::new(&items[pos].stored_path);
                if is_inside_dir(p, &self.shelf_dir) {
                    remove_path_with_retries(p)?;
                }
            }
            items.remove(pos);
            self.save_unlocked(&items);
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        let _g = self.lock.lock().unwrap();
        let mut items = self.load_unlocked();
        let mut failed_any = false;

        if let Ok(entries) = fs::read_dir(&self.shelf_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name == "index.json" {
                    continue;
                }
                if remove_path_with_retries(&entry.path()).is_err() {
                    failed_any = true;
                }
            }
        }

        if failed_any {
            items.retain(|it| it.kind == "file" && Path::new(&it.stored_path).exists());
            self.save_unlocked(&items);
            return Err("Часть файлов занята другой программой".into());
        }

        self.save_unlocked(&[]);
        Ok(())
    }
}

pub fn reveal_in_explorer(path: &Path) {
    if path.exists() {
        let arg = format!("/select,{}", path.display());
        let _ = Command::new("explorer.exe")
            .arg(arg)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    } else if let Some(parent) = path.parent() {
        let _ = Command::new("explorer.exe")
            .arg(parent)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

pub fn open_folder_in_explorer(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    let _ = Command::new("explorer.exe")
        .arg(dir)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn is_autostart_enabled() -> bool {
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            w!("GraphiteDesk"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    status.is_ok() && size > 2
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let open_err = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if open_err.is_err() {
            return Err(format!("Ошибка открытия ветки автозапуска: {:?}", open_err));
        }

        let res = if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let val = format!("\"{}\" --autostart", exe.display());
            let wide: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, w!("GraphiteDesk"), 0, REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, w!("GraphiteDesk"))
        };

        let _ = RegCloseKey(hkey);

        if enable && res.is_err() {
            return Err(format!("Не удалось включить автозапуск: {:?}", res));
        }
        Ok(())
    }
}

fn copy_dir_recursive(
    src: &Path,
    dst: &Path,
    file_count: &mut usize,
    total_bytes: &mut u64,
) -> Result<(), String> {
    const MAX_FILES: usize = 300;
    const MAX_BYTES: u64 = 200 * 1024 * 1024;

    fs::create_dir_all(dst).map_err(|e| format!("Не удалось создать папку: {e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("Ошибка чтения папки: {e}"))?;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to, file_count, total_bytes)?;
        } else if from.is_file() {
            *file_count += 1;
            if *file_count > MAX_FILES {
                return Err("Слишком много файлов в папке (> 300)".into());
            }
            let len = fs::metadata(&from).map(|m| m.len()).unwrap_or(0);
            *total_bytes = total_bytes.saturating_add(len);
            if *total_bytes > MAX_BYTES {
                return Err("Папка больше 200 МБ".into());
            }
            fs::copy(&from, &to).map_err(|e| format!("Ошибка копирования файла: {e}"))?;
        }
    }
    Ok(())
}

fn normalize_win_path(p: &Path) -> String {
    let resolved = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = resolved.to_string_lossy().replace('/', "\\");
    s.strip_prefix(r"\\?\")
        .unwrap_or(&s)
        .trim_end_matches('\\')
        .to_lowercase()
}

fn is_inside_dir(path: &Path, dir: &Path) -> bool {
    let norm_dir = normalize_win_path(dir);
    let norm_path = normalize_win_path(path);
    if norm_path.starts_with(&format!("{norm_dir}\\")) {
        return true;
    }
    if let Some(parent) = path.parent() {
        return normalize_win_path(parent) == norm_dir;
    }
    false
}

fn remove_path_with_retries(p: &Path) -> Result<(), String> {
    if !p.exists() {
        return Ok(());
    }
    let mut last_err = String::new();
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        if !p.exists() {
            return Ok(());
        }
        let res = if p.is_dir() {
            fs::remove_dir_all(p)
        } else {
            if let Ok(meta) = fs::metadata(p) {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(p, perms);
                }
            }
            fs::remove_file(p)
        };
        match res {
            Ok(()) => return Ok(()),
            Err(e) => {
                if !p.exists() {
                    return Ok(());
                }
                last_err = e.to_string();
            }
        }
    }
    Err(format!("Файл занят другой программой: {last_err}"))
}

fn sanitize_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.bin");
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect();
    if cleaned.trim().is_empty() || cleaned == "index.json" {
        "file.bin".to_string()
    } else {
        cleaned
    }
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    for i in 1..1000 {
        let next_name = if ext.is_empty() {
            format!("{stem}_{i}")
        } else {
            format!("{stem}_{i}.{ext}")
        };
        let next = dir.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{}_{}", unix_now(), name))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_add_list_and_remove() {
        let tmp = std::env::temp_dir().join(format!("gd_shelf_test_{}", unix_nanos()));
        let mgr = ShelfManager::new(&tmp);

        let b64 = STANDARD.encode(b"hello shelf");
        let item = mgr.add_file_base64("note.txt", &b64).unwrap();
        assert_eq!(item.kind, "file");
        assert!(Path::new(&item.stored_path).exists());

        let link = mgr.add_text("https://example.com").unwrap();
        assert_eq!(link.kind, "link");

        let list = mgr.list();
        assert_eq!(list.len(), 2);

        mgr.remove_item(&item.id).unwrap();
        assert!(!Path::new(&item.stored_path).exists());
        assert_eq!(mgr.list().len(), 1);

        mgr.clear().unwrap();
        assert!(mgr.list().is_empty());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shelf_syncs_external_changes_and_clears_orphans() {
        let tmp = std::env::temp_dir().join(format!("gd_shelf_sync_{}", unix_nanos()));
        let mgr = ShelfManager::new(&tmp);

        let shelf_dir = tmp.join("storage").join("shelf");
        let orphan_file = shelf_dir.join("external_orphan.txt");
        fs::write(&orphan_file, b"orphan data").unwrap();

        let items = mgr.list();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "external_orphan.txt");

        let orphan2 = shelf_dir.join("orphan2.bin");
        fs::write(&orphan2, b"123").unwrap();
        mgr.clear().unwrap();
        assert!(!orphan_file.exists());
        assert!(!orphan2.exists());
        assert!(mgr.list().is_empty());

        let item = mgr.add_file_base64("moved.txt", &STANDARD.encode(b"abc")).unwrap();
        fs::remove_file(&item.stored_path).unwrap();
        assert!(mgr.list().is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shelf_rename_file_and_text() {
        let tmp = std::env::temp_dir().join(format!("gd_shelf_rename_{}", unix_nanos()));
        let mgr = ShelfManager::new(&tmp);

        let item = mgr.add_file_base64("draft.txt", &STANDARD.encode(b"rename test")).unwrap();
        let renamed_same_ext = mgr.rename_item(&item.id, "final_report").unwrap();
        assert_eq!(renamed_same_ext.name, "final_report.txt");
        assert!(!Path::new(&item.stored_path).exists());
        assert!(Path::new(&renamed_same_ext.stored_path).exists());

        let renamed_new_ext = mgr.rename_item(&item.id, "readme.md").unwrap();
        assert_eq!(renamed_new_ext.name, "readme.md");
        assert!(!Path::new(&renamed_same_ext.stored_path).exists());
        assert!(Path::new(&renamed_new_ext.stored_path).exists());

        let link = mgr.add_text("https://github.com/kasalmaz/graphite-desk").unwrap();
        let renamed_link = mgr.rename_item(&link.id, "Репозиторий").unwrap();
        assert_eq!(renamed_link.name, "Репозиторий");
        assert_eq!(renamed_link.stored_path, "https://github.com/kasalmaz/graphite-desk");

        let _ = fs::remove_dir_all(&tmp);
    }
}
