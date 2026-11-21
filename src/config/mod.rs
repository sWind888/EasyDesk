use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::dock::DockMetrics;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub height_dip: f32,
    pub bottom_margin_dip: f32,
    pub corner_radius_dip: f32,
    pub icon_size_dip: f32,
    pub slot_step_dip: f32,
    pub horizontal_padding_dip: f32,
    pub max_hover_scale: f32,
    /// 毛玻璃乳白叠加透明度（0..=255，默认 42）
    pub tint_alpha: u8,
    pub tint_r: u8,
    pub tint_g: u8,
    pub tint_b: u8,
    pub pinned_paths: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let metrics = DockMetrics::default();
        Self {
            height_dip: metrics.height_dip,
            bottom_margin_dip: metrics.bottom_margin_dip,
            corner_radius_dip: metrics.corner_radius_dip,
            icon_size_dip: metrics.icon_size_dip,
            slot_step_dip: metrics.slot_step_dip,
            horizontal_padding_dip: metrics.horizontal_padding_dip,
            max_hover_scale: metrics.max_hover_scale,
            tint_alpha: 42,
            tint_r: 245,
            tint_g: 245,
            tint_b: 250,
            pinned_paths: default_pinned_paths(),
        }
    }
}

impl AppConfig {
    pub fn to_metrics(&self) -> DockMetrics {
        DockMetrics {
            height_dip: self.height_dip.clamp(44.0, 128.0),
            bottom_margin_dip: self.bottom_margin_dip.clamp(0.0, 64.0),
            corner_radius_dip: self.corner_radius_dip.clamp(0.0, 48.0),
            icon_size_dip: self.icon_size_dip.clamp(24.0, 72.0),
            slot_step_dip: self.slot_step_dip.clamp(36.0, 96.0),
            horizontal_padding_dip: self.horizontal_padding_dip.clamp(4.0, 48.0),
            divider_width_dip: DockMetrics::default().divider_width_dip,
            max_hover_scale: self.max_hover_scale.clamp(1.0, 1.8),
        }
    }

    pub fn config_dir() -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            PathBuf::from(appdata).join("EasyDesk")
        } else {
            PathBuf::from(".")
        }
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path)
            && let Ok(parsed) = toml::from_str::<Self>(&content)
        {
            return parsed;
        }
        let cfg = Self::default();
        cfg.save();
        cfg
    }

    pub fn save(&self) {
        let dir = Self::config_dir();
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        if let Ok(toml_str) = toml::to_string_pretty(self) {
            let _ = fs::write(Self::config_path(), toml_str);
        }
    }
}

fn default_pinned_paths() -> Vec<String> {
    let candidates = [
        r"C:\Windows\explorer.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Windows\System32\notepad.exe",
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        r"C:\Windows\System32\calc.exe",
    ];
    let mut result = Vec::new();
    for path in candidates {
        if Path::new(path).exists() && !result.iter().any(|p: &String| p.eq_ignore_ascii_case(path))
        {
            result.push(path.to_string());
        }
    }
    result
}
