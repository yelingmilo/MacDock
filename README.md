<div align="center">

# MiloDock

**为 Windows 11 打造的极轻量、高度可定制原生 macOS 风格程序坞与顶部菜单栏**

基于 Rust 与原生 Win32 / Direct3D 11 · 无需 Windhawk · 不修改 Explorer · 常驻内存压至 20 MB 以内

![Version](https://img.shields.io/badge/release-v0.8.5-0A84FF)
![Windows 11](https://img.shields.io/badge/Windows-11-0078D4?logo=windows11&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-stable-CE422B?logo=rust&logoColor=white)
![Win32](https://img.shields.io/badge/UI-Win32%20%2B%20Direct3D%2011-6E4FB8)
![License: MIT](https://img.shields.io/badge/license-MIT-34C759)

</div>

> 本项目为基于开源项目深度二次开发的独立维护版本，主打 **< 20 MB 极致内存占用**、**程序坞深度视觉定制（无底板浮空/阴影/倒影）**、**本土高频应用体验优化（微信/QQ 托盘保活、农历日历、通知中心、截图标注）** 以及 **Zotero 等 Win32 应用图标防隐形修复**。

## 本版核心特色与新增功能

### 1. 极致低内存（< 20 MB）与高刷丝滑体验
- **源头降采样毛玻璃**：桌面采样直接盒式降采样至 `≤ 960 px` 宽，彻底消除启动及更换壁纸时 30–40 MB 的瞬时内存尖峰，同时将毛玻璃缩放速度提升 4–16 倍。
- **按需构建与即时回收**：移除启动期全屏启动台预热，关闭重型弹窗、全屏隐藏或空闲时立即释放离屏缓冲并主动回收工作集，日常常驻内存稳定控制在 **20 MB 以内**。
- **零卡顿渲染管线**：未读角标 SQLite 查询移至后台线程异步执行，倒影与圆角裁切采用零分配复用缓冲，配合 DWM 垂直同步，在 120 Hz / 144 Hz 高刷屏上依然跟手顺滑。

### 2. 程序坞深度美化与无底板浮空模式
- **程序坞玻璃底板开关（无底板模式）**：在 **MiloDock 设置 → 外观** 与右键 **美化程序坞…** 中均可一键隐藏底部圆角长方形玻璃底板、外框阴影与高光边框，仅保留纯净悬浮图标；关闭后立即停止实时玻璃采帧并释放缓冲，内存更低。
- **图标柔和阴影 & 玻璃倒影**：提供独立开关与实时滑块，可自由调节程序坞**图标阴影深度**与**通透玻璃倒影亮度**。
- **高度自由的毛玻璃着色**：支持自动 / 深色 / 浅色 / 预设色与 Windows 任意取色器着色及强度调节；图标超出屏幕宽度时支持滚轮与拖拽横向滚动。
- **快捷固定与电源菜单**：支持将 `.lnk` / `.exe` / `.url` / `.bat` / `.cmd` 直接拖入程序坞固定，右键菜单内置「添加快捷方式…」；内置电源图标，一键睡眠、重启、关机或锁屏。

### 3. 彻底修复 Zotero 等应用图标隐形问题
- **智能校验 `AppsFolder` 注册状态**：对设置自定义 AUMID 的 Win32 软件（如 Zotero），仅在系统 `AppsFolder` 真正注册时使用 `shell:AppsFolder\` 路径，否则自动回退至真实 `.exe` 路径。
- **修复 32 位 `RGBX` 全零 Alpha 透明图标**：正确恢复全零 Alpha 通道的非透明图标，补齐 `%1` 自带图标资源解析、`SHDefExtractIconW` / `SHGetFileInfoW` 与 `.lnk` 目标多级提取回退。
- **不缓存失败图标 + 自动自愈 + 首字母兜底**：已固定但图标丢失的项在应用启动时自动修复；即便极端情况下无图标，也会绘制干净的圆角首字母兜底图标，彻底杜绝隐形空白占位。

### 4. 启动台与应用窗口个性化调色
- 在 **MiloDock 设置 → 外观 → 启动台** 及应用窗口 / 全屏启动台右上角调色板中，支持预设色板、Windows 自定义任意取色器、**背景不透明度（0%–85%）**、模糊度及极光光晕实时调节。

### 5. 顶部菜单栏全能增强与本土应用优化
- **实时网速监控**：顶部菜单栏实时显示上传 / 下载速率（`↑/↓`）。
- **内置通知中心**：支持查看系统通知、单条清除、全部清空，点击微信 / QQ 等桌面应用通知卡片可直接拉起并聚焦对应窗口。
- **电池与农历日历**：电池图标内置百分比显示，点击可查看剩余时间、健康度与 CPU（RAPL）/ NVIDIA 显卡（NVML）实时功耗；日历面板集成中国传统**农历与节日**显示。
- **微信 / QQ 等托盘消息弹窗保活**：针对托盘悬停未读消息卡片闪退问题，将宽限期延长至 4.5 秒、路过相邻图标不误发关闭信号，并延迟销毁托盘宿主直至鼠标进入应用主窗口。

### 6. 灵动岛与 PixPin 风格截图标注工具
- **灵动岛（Dynamic Island）**：支持胶囊 / 刘海两种外观样式、实时系统遥测及自适应低功耗轮询（隐藏时自动暂停）。
- **内置截图与标注工具**：支持中键 / 快捷键唤起区域截图与标注，工具栏内置中文悬停提示。

## 原生基础能力一览

- **GPU 神奇效果（Genie Effect）**：基于 Direct3D 11 与 DirectComposition 渲染，最小化与还原窗口平滑吸入/展开，退出时自动恢复系统原状。
- **控制中心与后台托盘**：一站式调节 Wi-Fi、蓝牙、深色模式、电源模式、内外屏亮度（支持 DDC/CI）、音频输出设备与媒体播放；`^` 面板统一托管系统托盘图标。
- **Spotlight 聚焦搜索（`Alt+Space` / 可选 `Win` 键）**：支持应用首字母与模糊匹配、即时数学计算、系统设置跳转、最近文件检索与网页搜索。
- **macOS 风格 Alt+Tab**：按应用分组（可选按窗口），支持鼠标 / 滚轮 / 方向键切换，`Q` 退出、`H` 最小化。
- **桌面小组件与隐藏桌面图标**：毛玻璃时钟、日期、电池、系统监控、天气、无线外设电量等小组件自由排版；支持一键隐藏/恢复桌面图标。
- **AI 用量监控**：自动读取本地 Claude Code / Codex 日志，在菜单栏显示消耗速率与额度。

## 安装与使用

### 直接下载（推荐）
1. 前往 [Releases 最新版本](https://github.com/yelingmilo/MiloDock/releases/latest) 下载单文件 `macdock.exe`（绿色免安装，仅支持 Windows 11；为兼容老版本原地升级与配置继承，程序文件仍沿用 `macdock.exe`，配置目录仍沿用 `%APPDATA%\MacDock`）。
2. 双击运行即可自动隐藏 Windows 原生任务栏并启动 MiloDock。
3. **内置更新**：点击菜单栏左上角图标 → **检查更新…**，检测到新版本后可自动下载、校验 `macdock.exe.sha256` 并原地替换重启。

### 常用控制
- **开机自启**：菜单栏左上角图标 → **登录时打开 MacDock / MiloDock**（移动 `macdock.exe` 目录后会自动同步启动路径）
- **完全退出**：菜单栏左上角图标 → **退出 MiloDock**（自动恢复 Windows 任务栏与桌面图标）
- **异常恢复**：若进程被强杀导致任务栏未恢复，运行 `macdock.exe --restore` 即可一键还原
- **彻底卸载**：退出并关闭开机自启后，删除 `macdock.exe` 与 `%APPDATA%\MacDock` 即可，不留驱动或后台服务

## 从源码编译

需要 Windows 11 与 Rust 环境（使用 GNU 工具链，无需安装 Visual Studio Build Tools）：

```powershell
# 1. 安装 Rust (https://rustup.rs) 后切换至 GNU 工具链
rustup default stable-x86_64-pc-windows-gnu

# 2. 克隆仓库并编译发布版
git clone https://github.com/yelingmilo/MiloDock.git
cd MiloDock
cargo build --release --locked

# 3. 运行产物
.\target\release\macdock.exe
```

编译产物为单个约 1.8 MB 的独立可执行文件 `target\release\macdock.exe`。

## 核心配置项速查

所有选项均可直接在 **MiloDock 设置** 中可视化调节并实时生效，配置文件位于 `%APPDATA%\MacDock\config.json`：

| 配置项 | 默认值 | 说明 |
| --- | --- | --- |
| `DockGlassPlate` | `true` | 程序坞底部圆角玻璃底板开关（关闭后仅保留悬浮图标并释放玻璃缓冲） |
| `DockIconShadow` / `DockShadowDepth` | `true` / `0.45` | 程序坞图标柔和阴影开关与阴影深度（`0.0–1.0`） |
| `DockIconReflection` / `DockReflectionOpacity` | `true` / `0.62` | 程序坞图标玻璃倒影开关与倒影亮度（`0.0–1.0`） |
| `DockTint` / `DockTintColor` / `DockTintStrength` | `"none"` / `"blue"` / `0.35` | 程序坞毛玻璃着色模式、颜色（预设或 `#RRGGBB`）与强度 |
| `IconSize` / `Magnify` | `52` / `1.75` | 程序坞基础图标大小（px）与悬停放大倍率 |
| `LaunchpadStyle` | `"apps"` | 启动台样式：`"apps"`（应用窗口）或 `"classic"`（全屏启动台） |
| `LaunchpadTintColor` / `LaunchpadDim` / `LaunchpadBlur` | `""` / `0.40` / `1.0` | 启动台背景颜色（`#RRGGBB`）、不透明度（`0.0–0.85`）与模糊度 |
| `LaunchpadAurora` | `true` | 全屏启动台极光光晕开关 |
| `MenuBar` / `TrayIcons` / `NotifCenter` / `NetSpeed` | `true` | 顶部菜单栏、系统托盘、通知中心与实时网速开关 |
| `DynamicIsland` / `IslandStyle` | `true` / `"pill"` | 灵动岛开关及外观样式（`"pill"` / `"notch"`） |
| `AutoHide` / `AutoHideWhenMaximized` | `false` / `false` | 程序坞自动隐藏 / 窗口最大化时自动隐藏 |
| `HideTaskbar` / `HideDesktopIcons` | `true` / `false` | 运行时隐藏 Windows 任务栏 / 隐藏桌面图标 |
| `Language` | `"auto"` | 界面语言（`"auto"` / `"en"` / `"id"` / `"zh-CN"`） |

## Fork 来源与致谢

- **上游项目（Fork 来源）**：本项目 Fork 自 **Jayson Christopher Lim** 的开源项目 [GodrezJr2/MacDock](https://github.com/GodrezJr2/MacDock)（MIT License），在此基础上进行了大量架构优化、功能扩展与本土化修复。本 README 已移除上游仓库的全部图片与录屏素材，所有文字说明均基于本仓库实际功能重新编写。
- **参考与灵感**：
  - [HeyOkay/HaloBattery](https://github.com/HeyOkay/HaloBattery)（MIT License）：无线鼠标电量读取模块中参考了其 EWEADN 2.4 GHz 接收器协议实现。
  - 截图与标注交互体验参考了 **PixPin** 等优秀桌面工具的设计理念。

## 开源协议

本项目沿用上游的 [MIT License](LICENSE) 开源协议，保留原作者版权声明。
