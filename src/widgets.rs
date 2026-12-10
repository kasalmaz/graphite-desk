use crate::config::AppConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::hash::{Hash, Hasher};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WidgetSettingOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WidgetSettingField {
    pub key: String,
    pub label: String,
    #[serde(default = "default_field_kind")]
    pub kind: String,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub options: Vec<WidgetSettingOption>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
    #[serde(default)]
    pub unit: String,
}

fn default_field_kind() -> String {
    "text".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WidgetManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_slot")]
    pub slot: String,
    #[serde(default = "default_order")]
    pub order: i32,
    #[serde(default = "default_span")]
    pub span: i32,
    #[serde(default = "default_height")]
    pub height: i32,
    #[serde(default = "default_true")]
    pub default_enabled: bool,
    #[serde(default)]
    pub default_col: i32,
    #[serde(default)]
    pub default_row: i32,
    #[serde(default = "default_size_m")]
    pub default_size: String,
    #[serde(default = "default_min_cols")]
    pub min_cols: i32,
    #[serde(default = "default_min_rows")]
    pub min_rows: i32,
    #[serde(default = "default_sizes_map")]
    pub sizes: HashMap<String, [i32; 2]>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default)]
    pub settings_schema: Vec<WidgetSettingField>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopItem {
    pub name: String,
    pub file_name: String,
    pub path: String,
    pub category: String,
    pub ext: String,
    pub is_pinned: bool,
    pub is_hidden: bool,
}

fn default_slot() -> String {
    "grid".to_string()
}
fn default_order() -> i32 {
    100
}
fn default_span() -> i32 {
    1
}
fn default_height() -> i32 {
    150
}
fn default_true() -> bool {
    true
}
fn default_size_m() -> String {
    "m".to_string()
}
fn default_min_cols() -> i32 {
    2
}
fn default_min_rows() -> i32 {
    1
}
fn default_sizes_map() -> HashMap<String, [i32; 2]> {
    let mut m = HashMap::new();
    m.insert("s".to_string(), [3, 2]);
    m.insert("m".to_string(), [4, 2]);
    m.insert("l".to_string(), [5, 4]);
    m
}
fn default_entry() -> String {
    "index.html".to_string()
}

pub struct WidgetEngine {
    pub root_dir: PathBuf,
}

impl WidgetEngine {
    pub fn discover() -> Self {
        let root_dir = find_root_dir();
        let storage_dir = root_dir.join("storage");
        let _ = fs::create_dir_all(&storage_dir);
        Self { root_dir }
    }

    pub fn scan_widgets(&self) -> Vec<WidgetManifest> {
        let widgets_dir = self.root_dir.join("widgets");
        let Ok(entries) = fs::read_dir(&widgets_dir) else {
            return Vec::new();
        };

        let mut list = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with('_') || name.starts_with('.') {
                    continue;
                }
            }
            let manifest_path = path.join("manifest.json");
            let Ok(raw) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Ok(mut manifest) = serde_json::from_str::<WidgetManifest>(&raw) else {
                continue;
            };
            if manifest.id.trim().is_empty() {
                if let Some(dir_name) = path.file_name().and_then(|n| n.to_str()) {
                    manifest.id = dir_name.to_string();
                }
            }
            if manifest.sizes.is_empty() {
                manifest.sizes = default_sizes_map();
            }
            list.push(manifest);
        }

        list.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.name.cmp(&b.name)));
        list
    }

    pub fn widgets_fingerprint(&self) -> u64 {
        let widgets_dir = self.root_dir.join("widgets");
        let mut hasher = DefaultHasher::new();
        let Ok(entries) = fs::read_dir(&widgets_dir) else {
            return 0;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();

        for dir in paths {
            if !dir.is_dir() {
                continue;
            }
            dir.to_string_lossy().hash(&mut hasher);
            for fname in ["manifest.json", "index.html"] {
                let f = dir.join(fname);
                if let Ok(meta) = fs::metadata(&f) {
                    meta.len().hash(&mut hasher);
                    if let Ok(mod_t) = meta.modified() {
                        if let Ok(dur) = mod_t.duration_since(UNIX_EPOCH) {
                            dur.as_secs().hash(&mut hasher);
                            dur.subsec_nanos().hash(&mut hasher);
                        }
                    }
                }
            }
        }
        hasher.finish()
    }

    pub fn desktop_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for dir in desktop_dirs() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
                .collect();
            names.sort();
            for n in names {
                n.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    pub fn read_asset(&self, base_folder: &str, rel_path: &str) -> Option<(Vec<u8>, &'static str)> {
        let clean_rel = rel_path.trim_start_matches('/');
        let rel = Path::new(clean_rel);
        for comp in rel.components() {
            if matches!(comp, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
                return None;
            }
        }

        let target = self.root_dir.join(base_folder).join(rel);
        let bytes = fs::read(&target).ok()?;
        let mime = guess_mime(&target);
        Some((bytes, mime))
    }

    pub fn read_current_wallpaper(&self) -> Option<(Vec<u8>, &'static str)> {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let transcoded = PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Themes")
                .join("TranscodedWallpaper");
            if let Ok(bytes) = fs::read(&transcoded) {
                if !bytes.is_empty() {
                    return Some((bytes.clone(), detect_image_mime(&bytes)));
                }
            }
        }

        if let Some(reg_path) = read_wallpaper_registry_path() {
            if let Ok(bytes) = fs::read(&reg_path) {
                if !bytes.is_empty() {
                    return Some((bytes.clone(), detect_image_mime(&bytes)));
                }
            }
        }

        let fallback = Path::new(r"C:\WINDOWS\web\wallpaper\Windows\img19.jpg");
        if let Ok(bytes) = fs::read(fallback) {
            if !bytes.is_empty() {
                return Some((bytes.clone(), detect_image_mime(&bytes)));
            }
        }

        None
    }

    pub fn list_desktop_items(&self, config: &AppConfig) -> Vec<DesktopItem> {
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let pinned_set: HashSet<String> = config
            .dock
            .pinned_items
            .iter()
            .map(|s| s.to_lowercase())
            .collect();
        let hidden_set: HashSet<String> = config
            .dock
            .hidden_items
            .iter()
            .map(|s| s.to_lowercase())
            .collect();

        for dir in desktop_dirs() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if file_name.eq_ignore_ascii_case("desktop.ini") || file_name.starts_with('.') {
                    continue;
                }
                let path_str = path.to_string_lossy().to_string();
                if !seen.insert(path_str.to_lowercase()) {
                    continue;
                }

                let is_dir = path.is_dir();
                let ext = if is_dir {
                    "dir".to_string()
                } else {
                    path.extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_lowercase()
                };

                let display_name = if !is_dir && (ext == "lnk" || ext == "url") {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(file_name)
                        .to_string()
                } else {
                    file_name.to_string()
                };

                let category = classify_desktop_item(file_name, &display_name, &ext, is_dir, config);
                let key_low = file_name.to_lowercase();
                let path_low = path_str.to_lowercase();
                let is_pinned = pinned_set.contains(&key_low) || pinned_set.contains(&path_low);
                let is_hidden = hidden_set.contains(&key_low) || hidden_set.contains(&path_low);

                items.push(DesktopItem {
                    name: display_name,
                    file_name: file_name.to_string(),
                    path: path_str,
                    category,
                    ext,
                    is_pinned,
                    is_hidden,
                });
            }
        }

        items.sort_by(|a, b| {
            b.is_pinned
                .cmp(&a.is_pinned)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        items
    }

    pub fn storage_get(&self, widget_id: &str) -> Value {
        let Some(path) = self.storage_path(widget_id) else {
            return json!({});
        };
        match fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| json!({})),
            Err(_) => json!({}),
        }
    }

    pub fn storage_set(&self, widget_id: &str, data: Value) -> Result<(), String> {
        let Some(path) = self.storage_path(widget_id) else {
            return Err("Некорректный идентификатор виджета".into());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let pretty = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
        fs::write(path, pretty).map_err(|e| e.to_string())
    }

    pub fn has_permission(&self, widget_id: &str, perm: &str) -> bool {
        if widget_id == "shell" {
            return true;
        }
        self.scan_widgets()
            .into_iter()
            .find(|w| w.id == widget_id)
            .map(|w| w.permissions.iter().any(|p| p == perm))
            .unwrap_or(false)
    }

    pub fn open_target(&self, widget_id: &str, target: &str) -> Result<(), String> {
        if !self.has_permission(widget_id, "shell") {
            return Err("У виджета нет права \"shell\" в manifest.json".into());
        }
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Err("Пустая команда запуска".into());
        }

        let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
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
        let code = res.0 as isize;
        if code > 32 {
            Ok(())
        } else {
            Err(format!("Не удалось открыть {trimmed} (код ShellExecuteW: {code})"))
        }
    }

    pub fn run_command(&self, widget_id: &str, program: &str, args: Vec<String>) -> Value {
        if !self.has_permission(widget_id, "shell") {
            return json!({
                "ok": false,
                "code": -1,
                "stdout": "",
                "stderr": "У виджета нет права \"shell\" в manifest.json"
            });
        }
        let prog = program.trim();
        if prog.is_empty() {
            return json!({
                "ok": false,
                "code": -1,
                "stdout": "",
                "stderr": "Не указана команда"
            });
        }

        match Command::new(prog)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                json!({
                    "ok": out.status.success(),
                    "code": out.status.code().unwrap_or(-1),
                    "stdout": stdout,
                    "stderr": stderr
                })
            }
            Err(e) => json!({
                "ok": false,
                "code": -1,
                "stdout": "",
                "stderr": format!("Ошибка запуска {prog}: {e}")
            }),
        }
    }

    fn storage_path(&self, widget_id: &str) -> Option<PathBuf> {
        let safe: String = widget_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe.is_empty() {
            return None;
        }
        Some(self.root_dir.join("storage").join(format!("{safe}.json")))
    }
}

fn desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Desktop"));
    }
    dirs.push(PathBuf::from(r"C:\Users\Public\Desktop"));
    dirs
}

fn classify_desktop_item(
    file_name: &str,
    display_name: &str,
    ext: &str,
    is_dir: bool,
    config: &AppConfig,
) -> String {
    let cats = &config.dock.categories;
    if let Some(over_cat) = config
        .dock
        .item_overrides
        .get(file_name)
        .or_else(|| config.dock.item_overrides.get(display_name))
    {
        if cats.iter().any(|c| &c.id == over_cat) {
            return over_cat.clone();
        }
    }

    let lower_name = display_name.to_lowercase();
    let lower_file = file_name.to_lowercase();

    for cat in cats {
        if cat
            .keywords
            .iter()
            .filter(|k| !k.trim().is_empty())
            .any(|k| {
                let kw = k.trim().to_lowercase();
                lower_name.contains(&kw) || lower_file.contains(&kw)
            })
        {
            return cat.id.clone();
        }
    }

    let ext_key = if is_dir { "dir" } else { ext };
    for cat in cats {
        if cat
            .extensions
            .iter()
            .any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(ext_key))
        {
            return cat.id.clone();
        }
    }

    cats.last()
        .map(|c| c.id.clone())
        .unwrap_or_else(|| "files".to_string())
}

fn read_wallpaper_registry_path() -> Option<PathBuf> {
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Desktop"),
            w!("WallPaper"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if status.is_err() || size < 2 {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1);
    let path_str = String::from_utf16_lossy(&buf[..len]);
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

fn detect_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

fn find_root_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..5 {
            if let Some(dir) = cur {
                if dir.join("shell").is_dir() && dir.join("widgets").is_dir() {
                    return dir;
                }
                cur = dir.parent().map(|p| p.to_path_buf());
            } else {
                break;
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("shell").is_dir() && cwd.join("widgets").is_dir() {
            return cwd;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn guess_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_system_wallpaper() {
        let engine = WidgetEngine::discover();
        let wp = engine.read_current_wallpaper();
        assert!(wp.is_some(), "Ожидалось чтение системных обоев");
        let (bytes, mime) = wp.unwrap();
        assert!(!bytes.is_empty(), "Обои не должны быть пустыми");
        assert!(mime.starts_with("image/"));
    }

    #[test]
    fn lists_real_desktop_items() {
        let engine = WidgetEngine::discover();
        let cfg = AppConfig::default();
        let items = engine.list_desktop_items(&cfg);
        assert!(!items.is_empty(), "Ожидался непустой список элементов рабочего стола");
    }

    #[test]
    fn scans_all_new_bundled_widgets() {
        let engine = WidgetEngine::discover();
        let list = engine.scan_widgets();
        let ids: Vec<&str> = list.iter().map(|w| w.id.as_str()).collect();
        for expected in ["clock", "drop-shelf", "notes", "spotify-vinyl", "system-pulse", "countdown", "app-dock"] {
            assert!(ids.contains(&expected), "Не найден виджет {expected}");
        }
    }
}
