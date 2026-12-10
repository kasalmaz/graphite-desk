use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafeMargins {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

impl Default for SafeMargins {
    fn default() -> Self {
        Self {
            top: 22,
            right: 22,
            bottom: 64,
            left: 22,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockCategory {
    pub id: String,
    pub name: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
}

fn default_icon() -> String {
    "folder".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockConfig {
    #[serde(default = "default_dock_side")]
    pub side: String,
    #[serde(default = "default_dock_trigger")]
    pub trigger: String,
    #[serde(default = "default_dock_view_mode")]
    pub view_mode: String,
    #[serde(default = "default_categories")]
    pub categories: Vec<DockCategory>,
    #[serde(default)]
    pub item_overrides: HashMap<String, String>,
    #[serde(default)]
    pub pinned_items: Vec<String>,
    #[serde(default)]
    pub hidden_items: Vec<String>,
}

fn default_dock_side() -> String {
    "right".to_string()
}

fn default_dock_trigger() -> String {
    "click".to_string()
}

fn default_dock_view_mode() -> String {
    "grid".to_string()
}

pub fn default_categories() -> Vec<DockCategory> {
    vec![
        DockCategory {
            id: "games".to_string(),
            name: "Игры".to_string(),
            icon: "gamepad".to_string(),
            keywords: vec![
                "steam", "epic", "riot", "valorant", "counter-strike", "cs2", "dota",
                "minecraft", "roblox", "battle.net", "ea app", "ubisoft", "gog", "rockstar",
                "discord", "geforce", "game", "launcher",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            extensions: vec!["url".to_string()],
        },
        DockCategory {
            id: "apps".to_string(),
            name: "Программы".to_string(),
            icon: "grid".to_string(),
            keywords: vec![
                "chrome", "firefox", "edge", "opera", "yandex", "brave", "arc",
                "telegram", "obs", "blender", "photoshop", "figma", "spotify",
                "code", "vscode", "cursor", "git", "python", "terminal",
                "winrar", "7-zip", "qbittorrent", "vlc",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            extensions: vec!["lnk", "exe", "bat", "cmd", "jar", "msi"]
                .into_iter()
                .map(String::from)
                .collect(),
        },
        DockCategory {
            id: "files".to_string(),
            name: "Папки и файлы".to_string(),
            icon: "folder".to_string(),
            keywords: Vec::new(),
            extensions: vec![
                "dir", "pdf", "docx", "doc", "xlsx", "pptx", "txt", "md",
                "zip", "rar", "7z", "png", "jpg", "jpeg", "mp4", "py", "html",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        },
    ]
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            side: default_dock_side(),
            trigger: default_dock_trigger(),
            view_mode: default_dock_view_mode(),
            categories: default_categories(),
            item_overrides: HashMap::new(),
            pinned_items: Vec::new(),
            hidden_items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WidgetPlacement {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub col: i32,
    #[serde(default)]
    pub row: i32,
    #[serde(default = "default_size_m")]
    pub size: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_span: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_span: Option<i32>,
    #[serde(default = "default_settings_obj")]
    pub settings: Value,
}

impl Default for WidgetPlacement {
    fn default() -> Self {
        Self {
            enabled: true,
            col: 0,
            row: 0,
            size: default_size_m(),
            col_span: None,
            row_span: None,
            settings: default_settings_obj(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_size_m() -> String {
    "m".to_string()
}
fn default_settings_obj() -> Value {
    json!({})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_mode")]
    pub desktop_mode: String,
    #[serde(default = "default_card_opacity")]
    pub card_opacity: u8,
    #[serde(default = "default_accent_preset")]
    pub accent_preset: String,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: String,
    #[serde(default = "default_edge_padding")]
    pub edge_padding: i32,
    #[serde(default = "default_grid_cols")]
    pub grid_cols: i32,
    #[serde(default = "default_grid_rows")]
    pub grid_rows: i32,
    #[serde(default = "default_true")]
    pub hide_windows_icons: bool,
    #[serde(default = "default_true")]
    pub pause_on_fullscreen: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub safe_margins: SafeMargins,
    #[serde(default)]
    pub dock: DockConfig,
    #[serde(default)]
    pub widgets: HashMap<String, WidgetPlacement>,
}

fn default_mode() -> String {
    "cutout".to_string()
}
fn default_card_opacity() -> u8 {
    92
}
fn default_accent_preset() -> String {
    "monochrome".to_string()
}
fn default_ui_scale() -> String {
    "normal".to_string()
}
fn default_edge_padding() -> i32 {
    22
}
fn default_grid_cols() -> i32 {
    12
}
fn default_grid_rows() -> i32 {
    8
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            desktop_mode: default_mode(),
            card_opacity: default_card_opacity(),
            accent_preset: default_accent_preset(),
            ui_scale: default_ui_scale(),
            edge_padding: default_edge_padding(),
            grid_cols: default_grid_cols(),
            grid_rows: default_grid_rows(),
            hide_windows_icons: true,
            pause_on_fullscreen: true,
            autostart: false,
            safe_margins: SafeMargins::default(),
            dock: DockConfig::default(),
            widgets: HashMap::new(),
        }
    }
}

impl AppConfig {
    pub fn config_path(root_dir: &Path) -> PathBuf {
        root_dir.join("storage").join("config.json")
    }

    pub fn sanitize(&mut self) {
        if self.dock.categories.is_empty() {
            self.dock.categories = default_categories();
        }
        if !matches!(self.desktop_mode.as_str(), "cutout" | "matte_full" | "acrylic_full") {
            self.desktop_mode = default_mode();
        }
        self.card_opacity = self.card_opacity.clamp(55, 100);
        if !matches!(self.accent_preset.as_str(), "monochrome" | "steel" | "warm" | "amber") {
            self.accent_preset = default_accent_preset();
        }
        if !matches!(self.ui_scale.as_str(), "compact" | "normal" | "large") {
            self.ui_scale = default_ui_scale();
        }
        self.edge_padding = self.edge_padding.clamp(8, 64);
        self.grid_cols = self.grid_cols.clamp(8, 24);
        self.grid_rows = self.grid_rows.clamp(6, 16);

        if !matches!(self.dock.side.as_str(), "right" | "left") {
            self.dock.side = default_dock_side();
        }
        if !matches!(self.dock.trigger.as_str(), "click" | "hover") {
            self.dock.trigger = default_dock_trigger();
        }
        if !matches!(self.dock.view_mode.as_str(), "grid" | "list") {
            self.dock.view_mode = default_dock_view_mode();
        }

        for placement in self.widgets.values_mut() {
            placement.col = placement.col.clamp(0, self.grid_cols - 1);
            placement.row = placement.row.clamp(0, self.grid_rows - 1);
            placement.col_span = placement.col_span.map(|w| w.clamp(1, self.grid_cols));
            placement.row_span = placement.row_span.map(|h| h.clamp(1, self.grid_rows));
            if !matches!(placement.size.as_str(), "s" | "m" | "l" | "custom") {
                placement.size = default_size_m();
            }
            if !placement.settings.is_object() {
                placement.settings = json!({});
            }
        }
    }

    pub fn load(root_dir: &Path) -> Self {
        let path = Self::config_path(root_dir);
        let Ok(raw) = fs::read_to_string(&path) else {
            let mut def = Self::default();
            def.sanitize();
            let _ = def.save(root_dir);
            return def;
        };
        let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
        cfg.sanitize();
        cfg
    }

    pub fn save(&self, root_dir: &Path) -> Result<(), String> {
        let mut copy = self.clone();
        copy.sanitize();
        let path = Self::config_path(root_dir);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&copy).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_defaults() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.grid_cols, 12);
        assert_eq!(cfg.grid_rows, 8);

        cfg.card_opacity = 40;
        cfg.grid_cols = 40;
        cfg.grid_rows = 2;
        cfg.widgets.insert(
            "clock".to_string(),
            WidgetPlacement {
                enabled: true,
                col: 50,
                row: 50,
                size: "custom".to_string(),
                col_span: Some(0),
                row_span: Some(99),
                settings: json!({}),
            },
        );
        cfg.sanitize();

        assert_eq!(cfg.desktop_mode, "cutout");
        assert_eq!(cfg.card_opacity, 55);
        assert_eq!(cfg.accent_preset, "monochrome");
        assert_eq!(cfg.ui_scale, "normal");
        assert_eq!(cfg.edge_padding, 22);
        assert_eq!(cfg.grid_cols, 24);
        assert_eq!(cfg.grid_rows, 6);
        assert!(cfg.hide_windows_icons);
        assert!(cfg.pause_on_fullscreen);
        assert_eq!(cfg.dock.categories.len(), 3);
        assert_eq!(cfg.dock.view_mode, "grid");

        let w = cfg.widgets.get("clock").unwrap();
        assert_eq!(w.size, "custom");
        assert_eq!(w.col, 23);
        assert_eq!(w.row, 5);
        assert_eq!(w.col_span, Some(1));
        assert_eq!(w.row_span, Some(6));

        let serialized = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(back.dock.categories[0].id, "games");
        assert_eq!(back.edge_padding, 22);
        assert_eq!(back.grid_cols, 24);
        assert_eq!(back.grid_rows, 6);
        let back_w = back.widgets.get("clock").unwrap();
        assert_eq!(back_w.col_span, Some(1));
        assert_eq!(back_w.row_span, Some(6));
    }
}
