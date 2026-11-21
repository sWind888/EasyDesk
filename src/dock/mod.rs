use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::platform::windows_tracker::RunningApp;

/// 逻辑像素（DIP）下的 Dock 底座几何尺寸与默认 iOS 风格毛玻璃参数。
/// 后续将映射到 config.toml，支持用户自定义调节。
#[derive(Debug, Clone, Copy)]
pub struct DockMetrics {
    pub height_dip: f32,
    pub bottom_margin_dip: f32,
    pub corner_radius_dip: f32,
    pub icon_size_dip: f32,
    pub slot_step_dip: f32,
    pub horizontal_padding_dip: f32,
    pub divider_width_dip: f32,
    pub max_hover_scale: f32,
}

impl Default for DockMetrics {
    fn default() -> Self {
        Self {
            height_dip: 72.0,
            bottom_margin_dip: 14.0,
            corner_radius_dip: 18.0,
            icon_size_dip: 40.0,
            slot_step_dip: 56.0,
            horizontal_padding_dip: 14.0,
            divider_width_dip: 14.0,
            max_hover_scale: 1.36,
        }
    }
}

impl DockMetrics {
    pub fn has_divider(pinned_count: usize, total_count: usize) -> bool {
        pinned_count > 0 && total_count > pinned_count
    }

    pub fn width_dip_for_layout(
        self,
        pinned_count: usize,
        total_count: usize,
        max_work_width_dip: f32,
    ) -> f32 {
        let count = total_count.max(1) as f32;
        let divider = if Self::has_divider(pinned_count, total_count) {
            self.divider_width_dip
        } else {
            0.0
        };
        let desired = self.horizontal_padding_dip * 2.0 + count * self.slot_step_dip + divider;
        desired.clamp(120.0, (max_work_width_dip - 24.0).max(120.0))
    }

    pub fn to_physical_size(self, dpi: u32, width_dip: f32) -> (i32, i32, i32) {
        let scale = dpi as f32 / 96.0;
        let width = (width_dip * scale).round() as i32;
        let height = (self.height_dip * scale).round() as i32;
        let margin = (self.bottom_margin_dip * scale).round() as i32;
        (width.max(120), height.max(40), margin.max(0))
    }

    pub fn start_x_dip(
        self,
        dock_width_dip: f32,
        pinned_count: usize,
        total_count: usize,
    ) -> f32 {
        let divider = if Self::has_divider(pinned_count, total_count) {
            self.divider_width_dip
        } else {
            0.0
        };
        let total_slots_w = total_count as f32 * self.slot_step_dip + divider;
        ((dock_width_dip - total_slots_w) * 0.5).max(self.horizontal_padding_dip)
    }

    pub fn slot_center_x_dip(
        self,
        idx: usize,
        dock_width_dip: f32,
        pinned_count: usize,
        total_count: usize,
    ) -> f32 {
        let start_x = self.start_x_dip(dock_width_dip, pinned_count, total_count);
        let extra = if Self::has_divider(pinned_count, total_count) && idx >= pinned_count {
            self.divider_width_dip
        } else {
            0.0
        };
        start_x + (idx as f32 + 0.5) * self.slot_step_dip + extra
    }

    pub fn divider_x_dip(
        self,
        dock_width_dip: f32,
        pinned_count: usize,
        total_count: usize,
    ) -> Option<f32> {
        if !Self::has_divider(pinned_count, total_count) {
            return None;
        }
        let start_x = self.start_x_dip(dock_width_dip, pinned_count, total_count);
        Some(start_x + pinned_count as f32 * self.slot_step_dip + self.divider_width_dip * 0.5)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpringValue {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl SpringValue {
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
        }
    }

    /// 推进弹簧物理步长；若仍在运动返回 true，收敛静止返回 false。
    pub fn step(&mut self, dt: f32) -> bool {
        let stiffness = 360.0;
        let damping = 28.0;
        let force = (self.target - self.value) * stiffness;
        self.velocity += (force - self.velocity * damping) * dt;
        self.value += self.velocity * dt;

        if (self.target - self.value).abs() < 0.002 && self.velocity.abs() < 0.01 {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

#[derive(Debug, Clone)]
pub struct DockItem {
    pub exe_key: String,
    pub exe_path: String,
    pub name: String,
    pub is_pinned: bool,
    pub is_running: bool,
    pub is_active: bool,
    pub hwnds: Vec<isize>,
    pub scale: SpringValue,
}

pub struct DockState {
    pub pinned_paths: Vec<String>,
    pub items: Vec<DockItem>,
    pub hover_x_dip: Option<f32>,
}

impl DockState {
    pub fn from_pinned_paths(pinned_paths: Vec<String>) -> Self {
        Self {
            pinned_paths,
            items: Vec::new(),
            hover_x_dip: None,
        }
    }

    /// 合并固定应用与当前正在运行的应用，保留现有弹簧状态避免图标闪烁跳变。
    pub fn sync_with_running(&mut self, running: Vec<RunningApp>) {
        let prev_scales: HashMap<String, SpringValue> = self
            .items
            .iter()
            .map(|item| (item.exe_key.clone(), item.scale))
            .collect();

        let mut running_map: HashMap<String, RunningApp> = HashMap::new();
        let mut running_order: Vec<String> = Vec::new();
        for r in running {
            running_order.push(r.exe_key.clone());
            running_map.insert(r.exe_key.clone(), r);
        }

        let mut items = Vec::new();
        let mut placed_keys = HashSet::new();

        for pinned in &self.pinned_paths {
            let key = pinned.to_lowercase();
            placed_keys.insert(key.clone());
            let run = running_map.remove(&key);
            let name = Path::new(pinned)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .to_string();

            items.push(DockItem {
                scale: prev_scales.get(&key).copied().unwrap_or(SpringValue::new(1.0)),
                exe_key: key,
                exe_path: pinned.clone(),
                name,
                is_pinned: true,
                is_running: run.is_some(),
                is_active: run.as_ref().is_some_and(|r| r.is_active),
                hwnds: run.map(|r| r.hwnds).unwrap_or_default(),
            });
        }

        for key in running_order {
            if let Some(run) = running_map.remove(&key)
                && placed_keys.insert(key.clone())
            {
                items.push(DockItem {
                    scale: prev_scales.get(&key).copied().unwrap_or(SpringValue::new(1.0)),
                    exe_key: key,
                    exe_path: run.exe_path,
                    name: run.display_name,
                    is_pinned: false,
                    is_running: true,
                    is_active: run.is_active,
                    hwnds: run.hwnds,
                });
            }
        }

        self.items = items;
    }

    pub fn pinned_count(&self) -> usize {
        self.items.iter().filter(|i| i.is_pinned).count()
    }

    pub fn update_hover(&mut self, mouse_x_dip: Option<f32>, metrics: DockMetrics, dock_width_dip: f32) {
        self.hover_x_dip = mouse_x_dip;
        let pinned_count = self.pinned_count();
        let total_count = self.items.len();
        let radius = metrics.slot_step_dip * 2.1;

        for (idx, item) in self.items.iter_mut().enumerate() {
            let center_x = metrics.slot_center_x_dip(idx, dock_width_dip, pinned_count, total_count);
            item.scale.target = match mouse_x_dip {
                Some(mx) => {
                    let dist = (mx - center_x).abs();
                    if dist < radius {
                        let t = 1.0 - (dist / radius);
                        // 余弦波平滑衰减，接近 macOS Dock 放大曲线
                        let wave = 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
                        1.0 + (metrics.max_hover_scale - 1.0) * wave
                    } else {
                        1.0
                    }
                }
                None => 1.0,
            };
        }
    }

    pub fn step_animations(&mut self, dt: f32) -> bool {
        let mut active = false;
        for item in &mut self.items {
            if item.scale.step(dt) {
                active = true;
            }
        }
        active
    }

    pub fn hit_test(&self, mouse_x_dip: f32, metrics: DockMetrics, dock_width_dip: f32) -> Option<usize> {
        let pinned_count = self.pinned_count();
        let total_count = self.items.len();
        let half_slot = metrics.slot_step_dip * 0.5;
        for idx in 0..total_count {
            let cx = metrics.slot_center_x_dip(idx, dock_width_dip, pinned_count, total_count);
            if (mouse_x_dip - cx).abs() <= half_slot {
                return Some(idx);
            }
        }
        None
    }

    pub fn toggle_pin(&mut self, idx: usize) {
        let Some(item) = self.items.get(idx) else {
            return;
        };
        let key = item.exe_key.clone();
        let path = item.exe_path.clone();
        if let Some(pos) = self.pinned_paths.iter().position(|p| p.eq_ignore_ascii_case(&key)) {
            self.pinned_paths.remove(pos);
        } else {
            self.pinned_paths.push(path);
        }
    }

    pub fn pin_path(&mut self, path: String) {
        if !self.pinned_paths.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
            self.pinned_paths.push(path);
        }
    }
}
