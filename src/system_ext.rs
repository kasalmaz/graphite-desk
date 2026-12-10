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
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{ShellExecuteW, DROPFILES};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CF_UNICODETEXT_U32: u32 = 13;
const CF_HDROP_U32: u32 = 15;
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

fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let res = (|| -> Option<String> {
            let handle = GetClipboardData(CF_UNICODETEXT_U32).ok()?;
            let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 8192 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(HGLOBAL(handle.0));
            Some(text)
        })();
        let _ = CloseClipboard();
        res
    }
}

pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;

    unsafe {
        OpenClipboard(HWND::default()).map_err(|e| format!("Не удалось открыть буфер обмена: {e}"))?;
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

pub fn write_clipboard_files(paths: &[PathBuf]) -> Result<(), String> {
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
        OpenClipboard(HWND::default()).map_err(|e| format!("Не удалось открыть буфер обмена: {e}"))?;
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
        let _ = CloseClipboard();
        set_res.map(|_| ()).map_err(|e| format!("Не удалось скопировать файл в буфер: {e}"))
    }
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
            write_clipboard_files(&[PathBuf::from(&item.stored_path)])?;
            Ok("Файл скопирован (Ctrl+V)".into())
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
}
