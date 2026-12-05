# EasyDesk

EasyDesk 是用 Rust 编写的 Windows 桌面 Dock。把常用应用和文件夹放在屏幕底部，点击图标即可启动应用或切换窗口。

## 下载与运行

在 [最新发布](https://github.com/sWind888/EasyDesk/releases/latest) 的 **Assets** 中下载 `easydesk.exe`（Windows x64），双击即可运行。

## 使用

- 右键点击应用图标，可以将应用固定到 Dock 或取消固定。拖动已固定的图标可调整顺序。
- 可把应用快捷方式或文件夹拖到 Dock。鼠标悬停在文件夹图标上可展开其中的内容。
- 右键点击托盘里的 EasyDesk 图标，选择 **打开设置**，可调整 Dock 外观、窗口预览和开机启动等选项。
- 需要结束运行时，从托盘菜单选择 **退出 EasyDesk**。如果 Windows 任务栏仍未显示，可在 PowerShell 中运行 `.\easydesk.exe --restore-taskbar` 恢复。

配置保存在 `%APPDATA%\EasyDesk\config.toml`。

## 从源码构建

在 Windows 上安装 Rust 的 MSVC 工具链，以及带有 C++ 桌面开发组件和 Windows SDK 的 Visual Studio Build Tools。在仓库根目录执行以下命令。

```powershell
cargo build --release --locked
```

构建产物位于 `target\release\easydesk.exe`。

## 反馈与贡献

欢迎提交 [Issue](https://github.com/sWind888/EasyDesk/issues) 或 [Pull Request](https://github.com/sWind888/EasyDesk/pulls)。报告问题时，请附上 Windows 版本、EasyDesk 版本和复现步骤。
