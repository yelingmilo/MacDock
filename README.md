<div align="center">

# MacDock

**为 Windows 11 打造的轻量级原生 macOS 风格程序坞与顶部菜单栏**
基于 Rust 与原生 Win32 / Direct3D 11 从零编写 · 无需 Windhawk · 不修改 Explorer · 常驻内存压至 20 MB 以内

<img src="docs/film.webp" alt="MacDock running on Windows 11" width="100%">

<sub>实机录屏预览 · 完整清晰版：<a href="docs/macdock.mp4">docs/macdock.mp4</a></sub>

<br>

![Version](https://img.shields.io/badge/release-v0.8.5-0A84FF)
![Windows 11](https://img.shields.io/badge/Windows-11-0078D4?logo=windows11&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-stable-CE422B?logo=rust&logoColor=white)
![Win32](https://img.shields.io/badge/UI-Win32%20%2B%20Direct3D%2011-6E4FB8)
![License: MIT](https://img.shields.io/badge/license-MIT-34C759)

</div>

---

## 桌面对比

同一台 Windows 11 设备，一分钟前后的桌面变化：

<table>
<tr>
<td width="50%"><img src="docs/before.jpg" alt="Windows 11 原生任务栏桌面"></td>
<td width="50%"><img src="docs/after.jpg" alt="启用 MacDock 后的桌面：顶部菜单栏、桌面小组件、液态玻璃程序坞"></td>
</tr>
<tr>
<td align="center"><sub>Windows 11 原生任务栏</sub></td>
<td align="center"><sub>MacDock：顶部菜单栏 + 桌面小组件 + 液态玻璃程序坞</sub></td>
</tr>
</table>

---

## v0.8.5 核心亮点

| 模块 | 新增与优化内容 |
| --- | --- |
| **程序坞无底板浮空模式** | 在 **MacDock 设置 → 外观** 与右键 **美化程序坞…** 新增「程序坞玻璃底板」开关，可一键隐藏底部圆角长方形玻璃底板、外框阴影与高光边框，仅保留悬浮图标；关闭后立即停止实时玻璃采样并释放缓冲，内存更低 |
| **修复 Zotero 等应用图标隐形** | 智能校验 `AppsFolder` 注册状态，避免自定义 AUMID 的 Win32 软件固定到程序坞后路径失效；修复 32 位 `RGBX` 全零 Alpha 图标变透明问题，补齐多级图标提取与开机自愈，并内置首字母圆角兜底图标，彻底杜绝图标隐形 |
| **极低内存 & 丝滑流畅** | 桌面毛玻璃采样源头直降 90% 内存（`≤960 px` 盒式降采样），移除启动期全屏预热，关闭重型弹窗即时释放缓冲并主动回收工作集；后台线程异步查询通知角标，零分配倒影缓冲与缓存裁切遮罩，**日常常驻内存稳定控制在 20 MB 以内**，高刷动画丝滑无卡顿 |
| **图标阴影 & 玻璃倒影** | **MacDock 设置 → 外观** 与右键 **美化程序坞…** 均提供独立开关与实时滑块，可自由调节程序坞**图标阴影深度**与**通透玻璃倒影亮度** |
| **启动台调色与透明度** | 在 **MacDock 设置 → 外观 → 启动台** 与应用窗口右上角调色板中，支持预设色板、Windows 自定义任意取色器、**背景不透明度（0%–85%）**、模糊度及极光光晕实时调节 |
| **顶部菜单栏全能增强** | 新增实时网速监控（`↑/↓`）、内置**通知中心**（支持单条清除、全部清空与点击卡片直达微信/QQ 等应用窗口）、电池图标内置百分比显示、支持农历与节日的日历面板 |
| **托盘弹窗稳定保活** | 修复微信等应用收到新消息时，鼠标从顶栏后台应用图标移向消息卡片导致弹窗闪退的问题：延长宽限期至 4.5 秒、路过相邻图标不误发关闭信号，并延迟托盘宿主销毁直至进入应用主窗口 |
| **灵动岛 & 截图工具** | 灵动岛支持胶囊/刘海样式与系统遥测；内置 PixPin 风格中键/快捷键截图与标注工具，工具栏支持中文悬停提示 |

---

## 功能一览

<table>
<tr>
<td width="50%" valign="top">

### 液态玻璃程序坞（Liquid Glass Dock）
<img src="docs/dock-glass.jpg" alt="液态玻璃程序坞">

- **实时透视毛玻璃**：真实折射程序坞背后的活动窗口与壁纸，支持自动/深色/浅色/自定义任意着色与着色强度
- **图标阴影与玻璃倒影**：可单独开关并实时调节阴影深度与倒影亮度，让图标更具通透层次感
- **丝滑放大与弹性动画**：余弦衰减平滑放大、启动跳动、未读消息红点角标、运行指示点、图标超出屏幕宽度时支持滚轮与拖拽横向滚动
- **高效交互**：拖拽排序、拖出移除、拖入快捷方式固定（`.lnk`/`.exe`/`.url`）、文件拖到应用图标打开或拖到废纸篓删除、内置电源快捷菜单、最近使用应用与下载堆栈

</td>
<td width="50%" valign="top">

### GPU 神奇效果（Genie Effect）
<img src="docs/genie.png" alt="神奇效果最小化动画">

- 基于 Direct3D 11（128 行网格、4× MSAA、Mipmap）与 DirectComposition 渲染，严格对齐 DWM 垂直同步，在 120 Hz / 144 Hz 高刷屏上同样顺滑
- 最小化窗口时无缝吸入对应图标，还原时反向平滑展开并自然过渡为真实窗口
- 运行期间自动接管 Windows 原生最小化动画，退出 MacDock 时自动恢复系统原状

</td>
</tr>
<tr>
<td width="50%" valign="top">

### 真实功耗电池面板
<img src="docs/battery.png" alt="电池功耗详情面板">

- 菜单栏电池图标内置百分比显示，点击展开剩余时间、电池健康度、循环次数与实时功耗拆解
- 通过 Windows 能量计（RAPL，无需管理员权限）读取 CPU 封装功耗，通过 NVML 读取 NVIDIA 显卡功耗

</td>
<td width="50%" valign="top">

### 控制中心与系统托盘
<img src="docs/control-center.png" alt="控制中心面板">

- 一键控制 Wi-Fi、蓝牙、深色模式、电源模式、内外屏亮度（支持 DDC/CI）、音量输出设备与媒体播放
- `^` 后台应用面板托管所有系统托盘图标，针对微信等未读消息悬浮卡片做了保活防闪退优化

</td>
</tr>
</table>

### 顶部菜单栏、聚焦搜索与 Alt+Tab
- **全局应用菜单**：自动跟随前台应用，提供文件/编辑/视图/窗口/帮助快捷指令，支持自动隐藏与最大化时实色切换
- **Spotlight 聚焦搜索（`Alt+Space` / `Win` 可选）**：支持应用首字母与模糊匹配、即时数学计算、系统设置跳转、最近文件检索与网页搜索
- **macOS 风格 Alt+Tab**：按应用分组（可选按窗口），支持滚轮/方向键/鼠标切换，按 `Q` 退出、`H` 最小化，轻点快速切回上一个应用
- **AI 用量监控**：自动读取本地 Claude Code / Codex 日志（支持可选 OAuth 额度查询），在菜单栏实时显示消耗速率与剩余额度
- **桌面小组件**：桌面右上角毛玻璃时钟、日期、电池圆环与 CPU/内存/磁盘监控，支持在设置中自由编辑布局

<img src="docs/switcher.jpg" alt="macOS 风格 Alt+Tab 应用切换器" width="100%">

<br>

<img src="docs/widgets.jpg" alt="毛玻璃桌面小组件" width="100%">

---

## 安装与更新

### 直接下载（推荐）
1. 前往 [Releases 最新版本](https://github.com/yelingmilo/MacDock/releases/latest) 下载 `macdock.exe`（单文件绿色运行，无需安装任何运行库，仅支持 Windows 11）。
2. 双击运行即可自动隐藏 Windows 任务栏并启动 MacDock。
3. **内置更新**：点击菜单栏左上角图标 → **检查更新…**，检测到新版本后可自动下载、通过 `macdock.exe.sha256` 校验并原地替换重启。

### 常用控制
- **开机自启**：菜单栏左上角图标 → **登录时打开 MacDock**（更换 `macdock.exe` 目录后会自动同步启动路径）
- **完全退出**：菜单栏左上角图标 → **退出 MacDock**（自动恢复 Windows 原生任务栏与桌面图标）
- **异常恢复**：若进程被强制结束导致任务栏未恢复，运行 `macdock.exe --restore` 即可一键还原
- **彻底卸载**：退出 MacDock 并关闭开机自启后，删除 `macdock.exe` 与 `%APPDATA%\MacDock` 目录即可，不留任何驱动或后台服务

---

## 从源码编译

需要 Windows 11 与 Rust 环境（使用 GNU 工具链，无需安装庞大的 Visual Studio Build Tools）：

```powershell
# 1. 安装 Rust (https://rustup.rs) 后切换至 GNU 工具链
rustup default stable-x86_64-pc-windows-gnu

# 2. 克隆仓库并编译发布版
git clone https://github.com/yelingmilo/MacDock.git
cd MacDock
cargo build --release --locked

# 3. 运行产物
.\target\release\macdock.exe
```

编译产物为单个约 1.8 MB 的独立可执行文件 `target\release\macdock.exe`。

---

## 配置文件说明

所有设置均可直接在 **MacDock 设置** 窗口中可视化调整并实时生效，配置文件保存在 `%APPDATA%\MacDock\config.json`：

| 配置项 | 默认值 | 说明 |
| --- | --- | --- |
| `IconSize` / `Magnify` | `52` / `1.75` | 程序坞基础图标大小（px）与悬停放大倍率 |
| `DockTint` / `DockTintColor` / `DockTintStrength` | `"none"` / `"blue"` / `0.35` | 程序坞毛玻璃着色模式、颜色（预设或 `#RRGGBB`）与强度 |
| `DockIconShadow` / `DockShadowDepth` | `true` / `0.45` | 程序坞图标柔和阴影开关与阴影深度（`0.0–1.0`） |
| `DockIconReflection` / `DockReflectionOpacity` | `true` / `0.62` | 程序坞图标玻璃倒影开关与倒影亮度（`0.0–1.0`） |
| `LaunchpadStyle` | `"apps"` | 启动台样式：`"apps"`（应用窗口）或 `"classic"`（全屏启动台） |
| `LaunchpadTintColor` / `LaunchpadDim` / `LaunchpadBlur` | `""` / `0.40` / `1.0` | 启动台背景颜色（`#RRGGBB`）、不透明度（`0.0–0.85`）与模糊度 |
| `LaunchpadAurora` | `true` | 全屏启动台极光光晕开关 |
| `MenuBar` / `TrayIcons` / `NotifCenter` / `NetSpeed` | `true` | 顶部菜单栏、系统托盘图标、通知中心与实时网速开关 |
| `DynamicIsland` / `IslandStyle` | `true` / `"pill"` | 灵动岛开关及外观样式（`"pill"` / `"notch"`） |
| `AutoHide` / `AutoHideWhenMaximized` | `false` / `false` | 程序坞自动隐藏 / 窗口最大化时自动隐藏 |
| `HideTaskbar` / `HideDesktopIcons` | `true` / `false` | 运行时隐藏 Windows 任务栏 / 隐藏桌面图标 |
| `Language` | `"auto"` | 界面语言（`"auto"` / `"en"` / `"id"` / `"zh-CN"`） |

如遇异常崩溃，日志会写入 `%APPDATA%\MacDock\panic.log` 并自动恢复 Windows 任务栏。

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
