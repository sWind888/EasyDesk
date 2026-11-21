# EasyDesk v0.1 开发计划书（底部类 macOS Dock 栏）

> 技术栈：Rust (`windows` crate) + Win32 + DWM 原生毛玻璃 + Direct2D + DirectComposition  
> 目标：单进程、低内存（20~50 MB 级）、高跟手度，暂不包含右上角系统信息栏（WiFi/控制中心）、启动台与外设电量。

---

## 阶段规划

### Step 1：工程初始化与依赖配置
- [x] 在 `D:\Code\EasyDesk` 初始化 Cargo 工程（`easydesk`）
- [x] 规划模块目录：`src/app`、`src/platform`、`src/render`、`src/dock`
- [x] 配置 `Cargo.toml`，引入 `windows` crate（Win32、DWM、D3D11、D2D1、DirectComposition、Shell 等）
- [x] 配置 `app.manifest`（Per-Monitor V2 DPI 感知）并通过 `build.rs` 嵌入链接
- **验收标准**：`cargo build` 编译通过

### Step 2：透明宿主窗口与原生毛玻璃底座
- [x] 创建无边框、不占任务栏、置顶的 Win32 宿主窗口（`WS_POPUP` + `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`）
- [x] 接入系统原生毛玻璃（`SetWindowCompositionAttribute` 启用 `ACCENT_ENABLE_ACRYLICBLURBEHIND`，Win11 启用 `DWMWA_WINDOW_CORNER_PREFERENCE` 圆角）
- [x] 计算主显示器工作区（`SystemParametersInfoW` / `MonitorFromPoint`），将底座居中悬浮在屏幕底部
- [x] 提供基础退出方式（右键菜单「退出」或调试快捷键 `Esc`），方便测试验证
- **验收标准**：运行后屏幕底部出现一块干净、随壁纸实时模糊的毛玻璃底座条

### Step 3：D3D11 + Direct2D + DirectComposition 渲染管线
- [x] 初始化 `D3D11` 设备与支持 `DXGI_ALPHA_MODE_PREMULTIPLIED` 的 `SwapChain`
- [x] 通过 `Windows.UI.Composition`（`HostBackdropBrush` + `CompositionRoundedRectangleGeometry`）挂载实时毛玻璃与硬件圆角裁剪，并绑定 `Direct2D` 渲染上下文
- [x] 绘制 Dock 圆角玻璃高光描边，处理 DPI 缩放与 `WM_PAINT` / VSync 重绘
- **验收标准**：窗口支持 60/120fps 硬件渲染，无黑边、锯齿或闪烁

### Step 4：应用图标提取与运行态感知
- [x] 通过 Shell API（`SHGetFileInfoW` / `SHIL_JUMBO` 256px `IImageList`）提取高清应用图标并缓存为 D2D Bitmap
- [x] 枚举桌面顶层窗口 + `SetWinEventHook` 实时监听应用启动、关闭与前台切换
- [x] 实现「固定应用 + 当前运行应用」合并展示与底部运行指示小圆点
- **验收标准**：能准确显示固定图标与运行中的应用，状态随窗口变化实时更新

### Step 5：弹簧动效与核心交互
- [x] 基于弹簧物理插值（Spring Physics）实现鼠标滑过时图标波浪放大与平滑回弹（静止自动停表，零空转）
- [x] 左键点击：启动应用 / 激活窗口 / 再次点击最小化
- [x] 右键菜单（打开/切换、固定/取消固定、关闭窗口、退出）、支持拖拽 `.exe` 到 Dock 固定
- [x] 悬停应用名称 Tooltip 浮层（DirectWrite + 透明圆角胶囊）
- **验收标准**：Hover 放大丝滑跟手，点击切窗响应迅速

### Step 6：托盘、配置持久化与体验收尾
- [x] 增加系统托盘图标（显示/隐藏、重载配置、打开配置文件夹、退出）
- [x] 使用 `config.toml` 持久化固定应用列表、图标大小、底部边距、圆角及毛玻璃色调透明度（支持热重载）
  - *待调优参数备忘*：毛玻璃模糊度/色调透明度（`tint_alpha`）、圆角大小（`corner_radius_dip`）、底座高度（`height_dip`）、底部边距（`bottom_margin_dip`）已开放至 `config.toml`
  - *图标 UI 重绘备忘*：[x] 已将所有应用图标统一重绘为手机 App 风格圆角正方形（Squircle 比例 22.5% 圆角 + 双层投影 + 珠光白渐变底板 + 高光描边）
- [ ] （后续 v0.2）自动隐藏与全屏避让逻辑
- **验收标准**：可独立日常试用，常驻内存与延迟达到预期基线
