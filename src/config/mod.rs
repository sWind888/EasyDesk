use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::dock::DockMetrics;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GlassTheme {
    Transparent,
    Light,
    Dark,
    Auto,
}

impl GlassTheme {
    pub fn resolve(self) -> Self {
        match self {
            Self::Auto => {
                if is_system_dark_mode() {
                    Self::Dark
                } else {
                    Self::Light
                }
            }
            other => other,
        }
    }

    pub fn is_dark(self) -> bool {
        self.resolve() == Self::Dark
    }
}

/// 读取 Windows 注册表 `AppsUseLightTheme` 判断当前系统是否为深色主题。
pub fn is_system_dark_mode() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut val: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok() && val == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconTileStyle {
    PearlWhite,
    DarkSlate,
    AutoAccent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskbarMode {
    Normal,
    AutoHide,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoHideMode {
    Never,
    Smart,
    Always,
}

impl AutoHideMode {
    pub fn next(self) -> Self {
        match self {
            Self::Never => Self::Smart,
            Self::Smart => Self::Always,
            Self::Always => Self::Never,
        }
    }
}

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
    pub anim_stiffness: f32,
    pub anim_damping: f32,
    pub hover_spread: f32,
    pub launch_bounce: bool,
    pub glass_theme: GlassTheme,
    pub icon_tile_style: IconTileStyle,
    pub taskbar_mode: TaskbarMode,
    pub auto_hide: AutoHideMode,
    pub hide_when_fullscreen: bool,
    pub show_running_unpinned: bool,
    pub show_status_bar: bool,
    pub enable_window_preview: bool,
    pub enable_folder_stack: bool,
    /// 毛玻璃叠加透明度（0..=255，默认 42）
    pub tint_alpha: u8,
    pub tint_r: u8,
    pub tint_g: u8,
    pub tint_b: u8,
    pub pinned_paths: Vec<String>,
    #[serde(default)]
    pub drawer_paths: Vec<String>,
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
            anim_stiffness: 350.0,
            anim_damping: 35.0,
            hover_spread: 2.0,
            launch_bounce: true,
            glass_theme: GlassTheme::Light,
            icon_tile_style: IconTileStyle::AutoAccent,
            taskbar_mode: TaskbarMode::Normal,
            auto_hide: AutoHideMode::Smart,
            hide_when_fullscreen: true,
            show_running_unpinned: false,
            show_status_bar: false,
            enable_window_preview: true,
            enable_folder_stack: true,
            tint_alpha: 62,
            tint_r: 248,
            tint_g: 249,
            tint_b: 252,
            pinned_paths: default_pinned_paths(),
            drawer_paths: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn apply_glass_theme(&mut self, theme: GlassTheme) {
        self.glass_theme = theme;
        match theme.resolve() {
            GlassTheme::Transparent => {}
            GlassTheme::Light | GlassTheme::Auto => {
                self.tint_r = 245;
                self.tint_g = 245;
                self.tint_b = 250;
                if self.tint_alpha > 120 {
                    self.tint_alpha = 42;
                }
            }
            GlassTheme::Dark => {
                self.tint_r = 26;
                self.tint_g = 26;
                self.tint_b = 32;
                if self.tint_alpha < 60 {
                    self.tint_alpha = 95;
                }
            }
        }
    }

    pub fn glass_content_theme(&self) -> GlassTheme {
        if self.glass_theme != GlassTheme::Transparent {
            return self.glass_theme;
        }
        // Clear the Dock surface while keeping the existing icon and popup palette.
        if u16::from(self.tint_r) + u16::from(self.tint_g) + u16::from(self.tint_b) >= 384 {
            GlassTheme::Light
        } else {
            GlassTheme::Dark
        }
    }

    /// 当主题为「跟随系统」时，按当前 Windows 系统深浅色同步底色参数。
    pub fn sync_auto_theme_tint(&mut self) {
        if self.glass_theme == GlassTheme::Auto {
            self.apply_glass_theme(GlassTheme::Auto);
        }
    }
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
    let mut result = Vec::new();
    let explorer = r"C:\Windows\explorer.exe";
    if Path::new(explorer).exists() {
        result.push(explorer.to_string());
    }

    let browser_candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    for path in browser_candidates {
        if Path::new(path).exists() {
            result.push(path.to_string());
            break;
        }
    }
    result
}
