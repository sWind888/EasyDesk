use std::collections::{HashMap, HashSet};

use crate::platform::app_info::get_friendly_app_name;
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

    pub fn to_physical_size(self, dpi: u32, width_dip: f32) -> (i32, i32, i32) {
        let scale = dpi as f32 / 96.0;
        let width = (width_dip * scale).round() as i32;
        let height = (self.height_dip * scale).round() as i32;
        let margin = (self.bottom_margin_dip * scale).round() as i32;
        (width.max(120), height.max(40), margin.max(0))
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

    /// 按自定义刚度与阻尼推进弹簧步长。
    pub fn step_with(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        self.step_params(dt, stiffness, damping)
    }

    /// 带弹性回弹（Under-damped）的弹簧步长，用于图标让位与位置切换。
    pub fn step_bouncy(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        let bouncy_damping = (damping * 0.78).max(11.0);
        self.step_params(dt, stiffness * 1.18, bouncy_damping)
    }

    fn step_params(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        // 使用最大 8ms 固定子步长积分，避免高刚度下掉帧导致过冲或抖动
        let mut remaining = dt.max(0.0005);
        while remaining > 0.0 {
            let sub_dt = remaining.min(0.008);
            let force = (self.target - self.value) * stiffness;
            self.velocity += (force - self.velocity * damping) * sub_dt;
            self.value += self.velocity * sub_dt;
            remaining -= sub_dt;
        }

        if (self.target - self.value).abs() < 0.002 && self.velocity.abs() < 0.01 {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

pub const DRAWER_ITEM_KEY: &str = "__easydesk_drawer__";
pub const COMPUTER_ITEM_KEY: &str = "__easydesk_computer__";
pub const COMPUTER_SHELL_PATH: &str = "shell:MyComputerFolder";
pub const TRASH_ITEM_KEY: &str = "__easydesk_trash__";
pub const TRASH_SHELL_PATH: &str = "shell:RecycleBinFolder";

#[derive(Debug, Clone)]
pub struct DockItem {
    pub exe_key: String,
    pub exe_path: String,
    pub name: String,
    pub is_pinned: bool,
    pub is_drawer: bool,
    pub is_computer: bool,
    pub is_trash: bool,
    pub is_running: bool,
    pub is_active: bool,
    pub windows: Vec<(isize, String)>,
    pub scale: SpringValue,
    pub press_scale: SpringValue,
    pub pos_x: Option<SpringValue>,
    pub bounce_time: Option<f32>,
}

impl DockItem {
    pub fn effective_scale(&self) -> f32 {
        (self.scale.value * self.press_scale.value).max(0.6)
    }

    /// 点击启动未运行应用时的上下弹跳偏移（DIP，向上为负）。
    pub fn bounce_offset_dip(&self) -> f32 {
        let Some(t) = self.bounce_time else {
            return 0.0;
        };
        let duration = 0.68_f32;
        if t >= duration {
            return 0.0;
        }
        let phase = (t / duration) * std::f32::consts::PI * 2.0;
        let decay = (1.0 - t / duration).powf(0.8);
        -(phase.sin().abs()) * 11.0 * decay
    }
}

pub struct DockLayout {
    pub centers_dip: Vec<f32>,
    pub divider_x_dip: Option<f32>,
    pub desired_width_dip: f32,
}

pub struct DockState {
    pub pinned_paths: Vec<String>,
    pub items: Vec<DockItem>,
    pub hover_x_dip: Option<f32>,
}

/// 从 `shell:AppsFolder\<Pkg>_<PubId>!<AppId>` 或 `::{...}\<Pkg>_<PubId>!<AppId>` 提取微软商店包名与发布者 ID。
fn extract_msix_pkg_parts(pinned_lower: &str) -> Option<(&str, &str)> {
    if !pinned_lower.starts_with("shell:appsfolder\\") && !pinned_lower.starts_with("::") {
        return None;
    }
    let tail = pinned_lower.rsplit('\\').next()?;
    let pfn = tail.split('!').next()?;
    let (pkg_name, pub_id) = pfn.rsplit_once('_')?;
    if pkg_name.is_empty() || pub_id.is_empty() {
        return None;
    }
    Some((pkg_name, pub_id))
}

impl DockState {
    pub fn from_pinned_paths(pinned_paths: Vec<String>) -> Self {
        Self {
            pinned_paths,
            items: Vec::new(),
            hover_x_dip: None,
        }
    }

    /// 合并固定应用与当前正在运行的应用，保留现有弹簧与弹跳状态。
    pub fn sync_with_running(&mut self, running: Vec<RunningApp>, show_unpinned: bool) {
        let prev_unpinned_order: Vec<String> = self
            .items
            .iter()
            .filter(|item| !item.is_pinned)
            .map(|item| item.exe_key.clone())
            .collect();
        let prev_anim: HashMap<String, (SpringValue, SpringValue, Option<SpringValue>, Option<f32>)> = self
            .items
            .iter()
            .map(|item| {
                (
                    item.exe_key.clone(),
                    (item.scale, item.press_scale, item.pos_x, item.bounce_time),
                )
            })
            .collect();

        let mut running_map: HashMap<String, RunningApp> = HashMap::new();
        let mut running_order: Vec<String> = Vec::new();
        for r in running {
            running_order.push(r.exe_key.clone());
            running_map.insert(r.exe_key.clone(), r);
        }

        let mut items = Vec::new();
        let mut placed_keys = HashSet::new();

        // 在固定区首位放置「应用展开栏」槽位，用于收纳不常用应用
        let (d_scale, d_press, d_pos_x, d_bounce) = prev_anim
            .get(DRAWER_ITEM_KEY)
            .copied()
            .unwrap_or((SpringValue::new(1.0), SpringValue::new(1.0), None, None));
        items.push(DockItem {
            scale: d_scale,
            press_scale: d_press,
            pos_x: d_pos_x,
            bounce_time: d_bounce,
            exe_key: DRAWER_ITEM_KEY.to_string(),
            exe_path: String::new(),
            name: "应用展开栏".to_string(),
            is_pinned: true,
            is_drawer: true,
            is_computer: false,
            is_trash: false,
            is_running: false,
            is_active: false,
            windows: Vec::new(),
        });

        for pinned in &self.pinned_paths {
            let key = pinned.to_lowercase();
            placed_keys.insert(key.clone());
            let run = running_map.remove(&key).or_else(|| {
                let (pkg_name, pub_id) = extract_msix_pkg_parts(&key)?;
                let pkg_pat = format!("\\{pkg_name}_");
                let pub_pat = format!("_{pub_id}\\");
                let matched_key = running_map
                    .keys()
                    .find(|k| {
                        k.contains("\\windowsapps\\")
                            && k.contains(&pkg_pat)
                            && k.contains(&pub_pat)
                    })
                    .cloned()?;
                placed_keys.insert(matched_key.clone());
                running_map.remove(&matched_key)
            });
            let name = get_friendly_app_name(pinned);
            let (scale, press_scale, pos_x, bounce_time) = prev_anim
                .get(&key)
                .copied()
                .unwrap_or((SpringValue::new(1.0), SpringValue::new(1.0), None, None));

            items.push(DockItem {
                scale,
                press_scale,
                pos_x,
                bounce_time,
                exe_key: key,
                exe_path: pinned.clone(),
                name,
                is_pinned: true,
                is_drawer: false,
                is_computer: false,
                is_trash: false,
                is_running: run.is_some(),
                is_active: run.as_ref().is_some_and(|r| r.is_active),
                windows: run.map(|r| r.windows).unwrap_or_default(),
            });
        }

        if show_unpinned {
            // 保持已有未固定应用的显示顺序，仅将新出现的应用追加到末尾，避免切换窗口焦点时图标跳位。
            for key in prev_unpinned_order.into_iter().chain(running_order) {
                if let Some(run) = running_map.remove(&key)
                    && placed_keys.insert(key.clone())
                {
                    let (scale, press_scale, pos_x, bounce_time) = prev_anim
                        .get(&key)
                        .copied()
                        .unwrap_or((SpringValue::new(1.0), SpringValue::new(1.0), None, None));

                    items.push(DockItem {
                        scale,
                        press_scale,
                        pos_x,
                        bounce_time,
                        exe_key: key,
                        exe_path: run.exe_path,
                        name: run.display_name,
                        is_pinned: false,
                        is_drawer: false,
                        is_computer: false,
                        is_trash: false,
                        is_running: true,
                        is_active: run.is_active,
                        windows: run.windows,
                    });
                }
            }
        }

        // 在 Dock 最右侧分隔线后固定添加「此电脑」与「回收站」图标
        let (c_scale, c_press, c_pos_x, c_bounce) = prev_anim
            .get(COMPUTER_ITEM_KEY)
            .copied()
            .unwrap_or((SpringValue::new(1.0), SpringValue::new(1.0), None, None));
        items.push(DockItem {
            scale: c_scale,
            press_scale: c_press,
            pos_x: c_pos_x,
            bounce_time: c_bounce,
            exe_key: COMPUTER_ITEM_KEY.to_string(),
            exe_path: COMPUTER_SHELL_PATH.to_string(),
            name: "此电脑".to_string(),
            is_pinned: false,
            is_drawer: false,
            is_computer: true,
            is_trash: false,
            is_running: false,
            is_active: false,
            windows: Vec::new(),
        });

        let (t_scale, t_press, t_pos_x, t_bounce) = prev_anim
            .get(TRASH_ITEM_KEY)
            .copied()
            .unwrap_or((SpringValue::new(1.0), SpringValue::new(1.0), None, None));
        items.push(DockItem {
            scale: t_scale,
            press_scale: t_press,
            pos_x: t_pos_x,
            bounce_time: t_bounce,
            exe_key: TRASH_ITEM_KEY.to_string(),
            exe_path: TRASH_SHELL_PATH.to_string(),
            name: "回收站".to_string(),
            is_pinned: false,
            is_drawer: false,
            is_computer: false,
            is_trash: true,
            is_running: false,
            is_active: false,
            windows: Vec::new(),
        });

        self.items = items;
    }

    pub fn pinned_count(&self) -> usize {
        self.items.iter().filter(|i| i.is_pinned).count()
    }

    /// 计算带鱼眼推开感的动态槽位中心坐标、分隔线位置和期望总宽度。
    pub fn compute_layout(
        &self,
        metrics: DockMetrics,
        dock_width_dip: f32,
        max_work_width_dip: f32,
    ) -> DockLayout {
        let pinned_count = self.pinned_count();
        let total_count = self.items.len();
        let has_div = DockMetrics::has_divider(pinned_count, total_count);
        let div_w = if has_div { metrics.divider_width_dip } else { 0.0 };

        let mut slot_widths = Vec::with_capacity(total_count);
        let mut total_slots_w = 0.0_f32;
        for item in &self.items {
            // 放大时轻微推开相邻图标（0.70 系数）
            let w = metrics.slot_step_dip * (1.0 + (item.scale.value - 1.0) * 0.70);
            slot_widths.push(w);
            total_slots_w += w;
        }

        let desired_width_dip = (metrics.horizontal_padding_dip * 2.0 + total_slots_w + div_w)
            .clamp(120.0, (max_work_width_dip - 24.0).max(120.0));

        let content_w = total_slots_w + div_w;
        let mut cursor = ((dock_width_dip - content_w) * 0.5).max(metrics.horizontal_padding_dip);
        let mut centers_dip = Vec::with_capacity(total_count);
        let mut divider_x_dip = None;

        for (idx, w) in slot_widths.into_iter().enumerate() {
            if has_div && idx == pinned_count {
                divider_x_dip = Some(cursor + div_w * 0.5);
                cursor += div_w;
            }
            centers_dip.push(cursor + w * 0.5);
            cursor += w;
        }

        DockLayout {
            centers_dip,
            divider_x_dip,
            desired_width_dip,
        }
    }

    pub fn update_hover(
        &mut self,
        mouse_x_dip: Option<f32>,
        metrics: DockMetrics,
        dock_width_dip: f32,
        max_work_width_dip: f32,
        hover_spread: f32,
    ) {
        self.hover_x_dip = mouse_x_dip;
        let layout = self.compute_layout(metrics, dock_width_dip, max_work_width_dip);
        let radius = metrics.slot_step_dip * hover_spread.clamp(1.2, 3.5);

        for (idx, item) in self.items.iter_mut().enumerate() {
            let center_x = layout.centers_dip[idx];
            item.scale.target = match mouse_x_dip {
                Some(mx) => {
                    let dist = (mx - center_x).abs();
                    if dist < radius {
                        let t = 1.0 - (dist / radius);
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

    pub fn set_pressed(&mut self, pressed_idx: Option<usize>) {
        for (idx, item) in self.items.iter_mut().enumerate() {
            item.press_scale.target = if pressed_idx == Some(idx) { 0.88 } else { 1.0 };
        }
    }

    pub fn trigger_bounce(&mut self, idx: usize) {
        if let Some(item) = self.items.get_mut(idx) {
            item.bounce_time = Some(0.0);
        }
    }

    pub fn sync_layout_targets(
        &mut self,
        layout: &DockLayout,
        dragging_idx: Option<usize>,
        drag_x_dip: f32,
        drag_scale: f32,
    ) {
        for (idx, item) in self.items.iter_mut().enumerate() {
            let target_x = layout.centers_dip.get(idx).copied().unwrap_or(0.0);
            if dragging_idx == Some(idx) {
                item.pos_x = Some(SpringValue {
                    value: drag_x_dip,
                    velocity: 0.0,
                    target: drag_x_dip,
                });
                item.scale.target = drag_scale;
            } else {
                match item.pos_x.as_mut() {
                    Some(px) => px.target = target_x,
                    None => item.pos_x = Some(SpringValue::new(target_x)),
                }
            }
        }
    }

    pub fn step_animations(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        let mut active = false;
        for item in &mut self.items {
            if item.scale.step_with(dt, stiffness, damping) {
                active = true;
            }
            if item.press_scale.step_with(dt, stiffness, damping) {
                active = true;
            }
            if let Some(px) = item.pos_x.as_mut()
                && px.step_bouncy(dt, stiffness, damping)
            {
                active = true;
            }
            if let Some(t) = item.bounce_time {
                let next = t + dt;
                if next >= 0.68 {
                    item.bounce_time = None;
                } else {
                    item.bounce_time = Some(next);
                    active = true;
                }
            }
        }
        active
    }

    pub fn hit_test(
        &self,
        mouse_x_dip: f32,
        metrics: DockMetrics,
        dock_width_dip: f32,
        max_work_width_dip: f32,
    ) -> Option<usize> {
        let layout = self.compute_layout(metrics, dock_width_dip, max_work_width_dip);
        let mut best: Option<(usize, f32)> = None;
        for (idx, &cx) in layout.centers_dip.iter().enumerate() {
            let item_scale = self.items[idx].scale.value;
            let half = metrics.slot_step_dip * (1.0 + (item_scale - 1.0) * 0.70) * 0.5;
            let dist = (mouse_x_dip - cx).abs();
            if dist <= half && best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((idx, dist));
            }
        }
        best.map(|(i, _)| i)
    }

    pub fn toggle_pin(&mut self, idx: usize) {
        let Some(item) = self.items.get(idx) else {
            return;
        };
        if item.is_drawer || item.is_trash || item.is_computer {
            return;
        }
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

    /// 在固定区内部拖拽调整图标顺序（索引 0 为固定首位的应用展开栏），并给被推开的图标注入弹性脉冲。
    pub fn reorder_pinned(&mut self, from_idx: usize, to_idx: usize) -> bool {
        let max_reorder = self.pinned_paths.len();
        if from_idx == to_idx
            || from_idx == 0
            || to_idx == 0
            || from_idx > max_reorder
            || to_idx > max_reorder
        {
            return false;
        }
        let dir = if to_idx > from_idx { -1.0_f32 } else { 1.0_f32 };
        let moved_path = self.pinned_paths.remove(from_idx - 1);
        self.pinned_paths.insert(to_idx - 1, moved_path);
        let moved_item = self.items.remove(from_idx);
        self.items.insert(to_idx, moved_item);

        // 给被让位的相邻图标一个轻微的弹性推开速度与微弹缩放
        let lo = from_idx.min(to_idx);
        let hi = from_idx.max(to_idx);
        for (i, item) in self.items.iter_mut().enumerate() {
            if i >= lo && i <= hi && i != to_idx {
                if let Some(px) = item.pos_x.as_mut() {
                    px.velocity += dir * 220.0;
                }
                item.scale.velocity += 2.2;
            }
        }
        true
    }
}
