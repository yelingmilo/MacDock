//! Launchpad: every installed app (the shell's AppsFolder: Start menu shortcuts and packaged apps) in a
//! searchable, categorized, paged grid. Type to filter, click category chips to narrow down, arrows and
//! Enter to launch, right-click to keep one in the dock.
//!
//! The list and the icons are read on a worker thread and kept for the next open, so only the very first
//! open waits; each open refreshes the list in the background for apps installed since.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use tiny_skia::Pixmap;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::flyout::{white, Cmd, Content, Ui, ACCENT, WM_FLY_DATA};
use crate::i18n::t;

/// Smart bilingual app categories (shared by Launchpad and the Apps window).
/// Order of chips shown in the UI: Social, Office, Developer, Media, Games, Utilities, Other.
pub(crate) const CATS: [(&str, &[&str]); 7] = [
    ("Social", &[
        "微信", "wechat", "weixin", "企业微信", "wxwork", "qq", "tim", "飞书", "feishu", "lark",
        "钉钉", "dingtalk", "腾讯会议", "wemeet", "telegram", "discord", "slack", "zoom", "teams",
        "whatsapp", "skype", "messenger", "line", "signal", "viber", "instagram", "facebook",
        "threads", "微博", "weibo", "小红书", "xiaohongshu", "phone link", "手机连接", "webex",
        "kook", "oopz", "yy", "soul", "陌陌", "meet",
    ]),
    ("Office", &[
        "word", "excel", "powerpoint", "outlook", "onenote", "office", "wps", "金山", "libreoffice",
        "notion", "obsidian", "typora", "语雀", "yuque", "有道云", "印象笔记", "evernote", "xmind",
        "幕布", "acrobat", "pdf", "福昕", "foxit", "cajviewer", "邮箱", "mail", "thunderbird",
        "foxmail", "chrome", "edge", "firefox", "brave", "opera", "vivaldi", "arc", "zen",
        "夸克", "quark", "浏览器", "browser", "chatgpt", "claude", "copilot", "deepseek",
        "豆包", "doubao", "kimi", "gemini", "通义", "文心", "元宝", "onedrive", "dropbox",
        "百度网盘", "baidunetdisk", "阿里云盘", "夸克网盘", "115", "google drive", "icloud",
        "1password", "bitwarden", "keepass", "todoist", "trello", "to do", "todo", "sticky",
        "便笺", "日历", "calendar", "记事本", "notepad", "翻译", "translate", "词典", "dictionary",
        "kindle", "微信读书", "weread", "books", "reader", "access", "publisher", "project",
        "visio", "bank", "finance", "money", "wallet", "同花顺", "东方财富", "雪球", "富途",
    ]),
    ("Developer", &[
        "vscode", "visual studio", "cursor", "windsurf", "trae", "antigravity", "zed", "kiro",
        "pycharm", "intellij", "webstorm", "clion", "goland", "rider", "datagrip", "jetbrains",
        "android studio", "sublime", "notepad++", "neovim", "vim", "emacs", "hbuilder", "微信开发者",
        "git", "github", "sourcetree", "fork", "docker", "terminal", "终端", "powershell", "wsl",
        "ubuntu", "debian", "kali", "command prompt", "python", "node", "rust", "java", "anaconda",
        "jupyter", "postman", "apifox", "insomnia", "navicat", "dbeaver", "mysql", "postgres",
        "redis", "mongodb", "sqlite", "xshell", "mobaxterm", "finalshell", "tabby", "termius",
        "putty", "winscp", "filezilla", "wireshark", "fiddler", "charles", "reqable", "ghidra",
        "ida", "x64dbg", "ollama", "lm studio", "comfyui", "unity", "unreal", "godot", "cmake",
        "clash", "mihomo", "v2ray", "sing-box", "flclash", "workbuddy", "codex", "claude code",
        "开发者", "developer", "sdk",
    ]),
    ("Media", &[
        "音乐", "music", "网易云", "cloudmusic", "qqmusic", "酷狗", "kugou", "酷我", "kuwo",
        "汽水音乐", "spotify", "apple music", "itunes", "deezer", "tidal", "foobar", "lx music",
        "bilibili", "哔哩", "抖音", "douyin", "快手", "kuaishou", "爱奇艺", "iqiyi", "腾讯视频",
        "qqlive", "优酷", "youku", "芒果", "youtube", "netflix", "prime video", "disney", "twitch",
        "potplayer", "vlc", "mpv", "plex", "kodi", "jellyfin", "stremio", "media player", "电影",
        "影视", "视频", "podcast", "radio", "剪映", "jianying", "capcut", "premiere", "after effects",
        "photoshop", "illustrator", "lightroom", "davinci", "resolve", "blender", "figma", "canva",
        "gimp", "krita", "inkscape", "obs", "audacity", "audition", "fl studio", "ableton", "reaper",
        "affinity", "clipchamp", "handbrake", "media encoder", "画图", "paint", "照片", "photos",
        "照相机", "camera", "录音", "sound recorder", "voice recorder", "美图", "醒图", "sketch",
        "cinema", "3d", "pr", "ae", "ps",
    ]),
    ("Games", &[
        "steam", "epic games", "epic", "wegame", "riot", "valorant", "league of legends", "英雄联盟",
        "battle.net", "战网", "ubisoft", "ea app", "origin", "gog", "playnite", "xbox", "minecraft",
        "roblox", "原神", "genshin", "星穹铁道", "崩坏", "honkai", "鸣潮", "wuthering", "绝区零",
        "zenless", "黑神话", "black myth", "永劫无间", "naraka", "cs2", "dota", "apex", "overwatch",
        "uu加速", "雷神加速", "奇游", "迅游", "biubiu", "小黑盒", "heybox", "rockstar", "nexus mods",
        "retroarch", "emulator", "模拟器", "mumu", "雷电", "bluestacks", "yuzu", "ryujinx", "dolphin",
        "pcsx", "solitaire", "游戏", "game",
    ]),
    ("Utilities", &[
        "settings", "设置", "control panel", "控制面板", "explorer", "文件资源管理器", "task manager",
        "任务管理器", "calculator", "计算器", "snipping", "截图", "snipaste", "pixpin", "clock", "时钟",
        "microsoft store", "应用商店", "天气", "weather", "地图", "maps", "新闻", "news",
        "7-zip", "winrar", "bandizip", "压缩", "everything", "powertoys", "quicker", "utools",
        "listary", "迅雷", "thunder", "idm", "motrix", "qbittorrent", "aria2", "localsend",
        "teamviewer", "anydesk", "todesk", "向日葵", "sunlogin", "parsec", "moonlight", "rustdesk",
        "tailscale", "wireguard", "vpn", "cpu-z", "gpu-z", "hwinfo", "afterburner", "aida64",
        "crystaldisk", "图吧工具箱", "鲁大师", "rufus", "ventoy", "wiztree", "spacesniffer",
        "geek", "hibit", "dism++", "ccleaner", "macdock", "搜狗", "sogou", "输入法", "电脑管家",
        "火绒", "huorong", "360", "security", "安全中心", "nvidia", "amd", "intel", "logitech",
        "razer", "corsair", "asus", "armoury", "msi", "bluetooth", "蓝牙", "print", "打印",
        "scan", "扫描",
    ]),
    ("Other", &[]),
];

pub(crate) const CAT_OTHER: usize = CATS.len() - 1;

/// Classify an app into one of `CATS` by matching both its display name and its shell spec/AppID.
pub(crate) fn classify(name: &str, spec: &str) -> usize {
    let n = name.to_lowercase();
    let s = spec.to_lowercase();
    // Whole-word matching for short ASCII tokens (<= 4 bytes, e.g. "qq", "git", "arc", "obs", "ps")
    // so "Activity" doesn't match "tv" and "Map" doesn't match "ps".
    let n_words: Vec<&str> = n
        .split(|c: char| !c.is_alphanumeric() && c != '+' && c != '-' && c != '.')
        .filter(|w| !w.is_empty())
        .collect();
    let s_words: Vec<&str> = s
        .split(|c: char| !c.is_alphanumeric() && c != '+' && c != '-' && c != '.')
        .filter(|w| !w.is_empty())
        .collect();
    let has = |k: &str| {
        if k.is_ascii() && k.len() <= 4 && !k.contains(' ') {
            n_words.contains(&k) || s_words.contains(&k)
        } else {
            n.contains(k) || s.contains(k)
        }
    };
    // Match most-specific groups first:
    // Developer (2) -> Games (4) -> Social (0) -> Media (3) -> Office (1) -> Utilities (5)
    for &c in &[2usize, 4, 0, 3, 1, 5] {
        if CATS[c].1.iter().any(|k| has(k)) {
            return c;
        }
    }
    CAT_OTHER
}

#[derive(Clone)]
pub(crate) struct App {
    pub(crate) name: String,
    /// shell:AppsFolder\<id>, what launching and pinning use
    pub(crate) spec: String,
    pub(crate) icon: Option<Arc<Pixmap>>,
}

impl App {
    pub(crate) fn search_rank(&self, query: &str) -> Option<u8> {
        let original = rank(&self.name.to_lowercase(), query);
        if self.spec == "macdock:settings" {
            original.into_iter().chain(rank(&self.display_name().to_lowercase(), query)).min()
        } else {
            original
        }
    }

    pub(crate) fn display_name(&self) -> &str {
        if self.spec == "macdock:settings" { t("MacDock Settings") } else { &self.name }
    }
}

pub(crate) static CATALOG: Mutex<Vec<App>> = Mutex::new(Vec::new());
static NO_ICON: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();

fn no_icon_set() -> &'static Mutex<std::collections::HashSet<String>> {
    NO_ICON.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn has_visible_icon(pm: &Pixmap) -> bool {
    pm.data().chunks_exact(4).any(|px| px[3] > 0)
}

/// Release cached 96x96 icon bitmaps when Launchpad / Apps closes so idle memory stays minimal.
pub(crate) fn trim_icons() {
    if let Ok(mut cat) = CATALOG.lock() {
        for a in cat.iter_mut() {
            a.icon = None;
        }
    }
}
static LOADING: AtomicBool = AtomicBool::new(false);
static HIDE_TOOLS: AtomicBool = AtomicBool::new(true);
/// the open panel's window, which the worker tells about new data (0 = none)
pub(crate) static NOTIFY: AtomicIsize = AtomicIsize::new(0);

pub(crate) const ICON_PX: u32 = 72;

/// Update whether system micro-tools & CLI clutter are hidden from Launchpad/Apps, and refresh the catalog.
pub(crate) fn set_hide_tools(hide: bool) {
    let prev = HIDE_TOOLS.swap(hide, Ordering::AcqRel);
    if prev != hide {
        refresh();
    }
}

/// How well an app name matches a search (lower case), best first: the name starts with it (0), a word in it
/// does (1), its initials do ("vsc" for Visual Studio Code, "ps" for PowerShell) (2), it is anywhere in the name
/// (3), or its letters come in order and close together ("chrme" for Chrome, a typo that drops a letter) (4).
pub(crate) fn rank(name: &str, q: &str) -> Option<u8> {
    let n = name.to_lowercase();
    if q.is_empty() {
        return None;
    }
    if n.starts_with(q) {
        return Some(0);
    }
    if n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) {
        return Some(1);
    }
    if q.chars().count() >= 2 && initials(name).starts_with(q) {
        return Some(2);
    }
    if n.contains(q) {
        return Some(3);
    }
    if q.chars().count() >= 3 && subsequence_span(&n, q).is_some_and(|span| span <= q.chars().count() * 2) {
        return Some(4);
    }
    None
}

/// The first letter of every word, lower case. A word starts after a space or punctuation, at a capital that
/// follows a small letter (PowerShell), and at a digit that follows a letter.
pub(crate) fn initials(name: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        let start = match prev {
            None => c.is_alphanumeric(),
            Some(p) => {
                c.is_alphanumeric()
                    && (!p.is_alphanumeric() || (c.is_uppercase() && p.is_lowercase()) || (c.is_ascii_digit() && !p.is_ascii_digit()))
            }
        };
        if start {
            out.extend(c.to_lowercase());
        }
        prev = Some(c);
    }
    out
}

/// How many characters of `n` the letters of `q` span when found in order (the tightest match from each start).
fn subsequence_span(n: &str, q: &str) -> Option<usize> {
    let n: Vec<char> = n.chars().collect();
    let q: Vec<char> = q.chars().collect();
    let mut best: Option<usize> = None;
    for start in 0..n.len() {
        if n[start] != q[0] {
            continue;
        }
        let (mut i, mut j) = (start, 0);
        while i < n.len() && j < q.len() {
            if n[i] == q[j] {
                j += 1;
            }
            i += 1;
        }
        if j == q.len() {
            let span = i - start;
            best = Some(best.map_or(span, |b: usize| b.min(span)));
        }
    }
    best
}

/// The caret blinks at this half period, as on macOS.
pub(crate) const BLINK_MS: u128 = 530;
/// Results fade and settle in this long after the search changes.
pub(crate) const RESULTS_IN_MS: f32 = 200.0;

pub(crate) fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub(crate) fn notify() {
    let h = NOTIFY.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_FLY_DATA, WPARAM(0), LPARAM(0));
        }
    }
}

/// Not apps: uninstallers, read-mes, web links, manuals and updaters that installers drop into the Start menu.
pub(crate) fn junk(name: &str, id: &str) -> bool {
    let n = name.to_lowercase();
    let id = id.to_lowercase();
    const WORDS: &[&str] = &[
        "uninstall", "卸载", "readme", "read me", "自述", "release notes", "发行说明", "更新日志",
        "documentation", "help file", "帮助文档", "使用说明", "website", "官方网站", "官网",
        "license", "许可证", "用户协议", "changelog", "manual", "faqs", "crash report",
        "bug report", "错误报告", "修复工具", "升级程序", "驱动安装", "check for updates",
    ];
    WORDS.iter().any(|w| n.contains(w))
        || id.starts_with("http:")
        || id.starts_with("https:")
        || id.ends_with(".url")
        || id.ends_with(".txt")
        || id.ends_with(".pdf")
        || id.ends_with(".chm")
        || id.ends_with(".html")
        || id.ends_with(".htm")
        || id.ends_with(".rtf")
        || id.ends_with(".md")
}

/// System administrative micro-tools, accessibility utilities, and developer CLI sub-shortcuts that clutter
/// the Start menu and Launchpad (hidden when `LaunchpadHideTools` is enabled).
pub(crate) fn is_clutter_tool(name: &str, id: &str) -> bool {
    let n = name.trim().to_lowercase();
    let id = id.to_lowercase();

    // Always keep everyday core apps
    const KEEP: &[&str] = &[
        "macdock", "calculator", "计算器", "notepad", "记事本", "paint", "画图", "photos", "照片",
        "snipping", "截图", "terminal", "终端", "explorer", "文件资源管理器", "settings", "设置",
        "clock", "时钟", "camera", "照相机", "calendar", "日历", "weather", "天气",
        "microsoft store", "应用商店", "task manager", "任务管理器",
    ];
    if KEEP.iter().any(|k| n == *k || (k.len() >= 6 && n.contains(k))) && !n.contains("legacy") {
        // Don't accidentally keep "Windows PowerShell ISE" or "Visual Studio Installer"
        if !n.contains("installer") && !n.contains("command prompt") && !n.contains("ise") {
            return false;
        }
    }

    // Exact-match noisy single-word Windows admin entries
    const EXACT: &[&str] = &[
        "services", "服务", "tips", "提示", "get help", "获取帮助", "get started", "入门",
        "run", "运行", "wordpad", "写字板", "cortana", "narrator", "讲述人", "magnifier", "放大镜",
        "defragment", "charmap", "msconfig", "regedit",
    ];
    if EXACT.contains(&n.as_str()) {
        return true;
    }

    // Substring matches for Windows admin/legacy micro-tools & dev runtime sub-shortcuts
    const CLUTTER: &[&str] = &[
        // Windows admin & diagnostic micro-tools
        "odbc", "iscsi", "component services", "组件服务", "event viewer", "事件查看器",
        "performance monitor", "性能监视器", "resource monitor", "资源监视器",
        "registry editor", "注册表编辑器", "task scheduler", "任务计划程序",
        "memory diagnostic", "内存诊断", "system configuration", "系统配置",
        "system information", "系统信息", "character map", "字符映射表",
        "steps recorder", "步骤记录器", "disk cleanup", "磁盘清理",
        "defragment", "碎片整理", "优化驱动器", "computer management", "计算机管理",
        "local security policy", "本地安全策略", "firewall with advanced", "高级安全",
        "print management", "打印管理", "recovery drive", "恢复驱动器",
        "windows tools", "windows 工具", "windows backup", "windows 备份",
        "quick assist", "快速助手", "live captions", "实时字幕", "voice access", "语音访问",
        "on-screen keyboard", "屏幕键盘", "speech recognition", "语音识别",
        "remote desktop connection", "远程桌面连接", "windows fax", "windows 传真",
        "media player legacy", "internet explorer", "mixed reality", "feedback hub", "反馈中心",
        "sync center", "同步中心", "mobility center", "移动中心", "private character", "造字程序",
        "powershell ise", "xps viewer", "3d viewer", "windows powershell (x86)",
        // Developer runtime sub-shortcuts that flood Start Menu
        "idle (python", "python manuals", "module docs", "git bash", "git cmd", "git gui",
        "git release", "developer command prompt", "developer powershell",
        "x64 native tools", "x86 native tools", "x64_x86 cross tools", "x86_x64 cross tools",
        "node.js command prompt", "anaconda prompt", "anaconda powershell",
        "visual studio installer", "blend for visual studio", "qt linguist", "qt assistant",
        "qt designer", "cmake-gui", "vcredist", "directx", "physx", "openal",
        // Background helpers & updaters
        "setup wizard", "configuration utility", "diagnostic tool", "诊断工具",
        "update manager", "auto updater", "telemetry",
    ];
    CLUTTER.iter().any(|w| n.contains(w))
        || id.contains("microsoft.windowsfeedbackhub")
        || id.contains("microsoft.gethelp")
        || id.contains("microsoft.getstarted")
        || id.contains("microsoft.windows.narratorquickstart")
        || id.contains("microsoft.people")
}

unsafe fn shell_name(it: &IShellItem, kind: windows::Win32::UI::Shell::SIGDN) -> Option<String> {
    let p = it.GetDisplayName(kind).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const _));
    s.filter(|s| !s.trim().is_empty())
}

fn enumerate() -> Vec<(String, String)> {
    let hide_tools = HIDE_TOOLS.load(Ordering::Relaxed);
    let mut out = Vec::new();
    out.push(("MacDock Settings".to_string(), "macdock:settings".to_string()));
    unsafe {
        let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None) else { return out };
        let Ok(en) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut one = [None];
            let mut n = 0u32;
            if en.Next(&mut one, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            let Some(it) = one[0].take() else { break };
            let (Some(name), Some(id)) = (shell_name(&it, SIGDN_NORMALDISPLAY), shell_name(&it, SIGDN_PARENTRELATIVEPARSING)) else { continue };
            if !junk(&name, &id) && (!hide_tools || !is_clutter_tool(&name, &id)) {
                out.push((name, format!("shell:AppsFolder\\{id}")));
            }
        }
    }
    out.sort_by_key(|a| a.0.to_lowercase());
    out.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    out
}

/// Re-read the app list (keeping icons already loaded), then fill in missing icons a few at a time.
/// Test aid: fill the catalog with the real app list and icons, on this thread.
#[cfg(test)]
pub(crate) fn load_now() {
    let apps = enumerate().into_iter().map(|(name, spec)| {
        let pm = if spec == "macdock:settings" {
            std::env::current_exe().ok().and_then(|e| crate::shell::icon(&e.to_string_lossy(), ICON_PX))
        } else {
            crate::shell::icon(&spec, ICON_PX)
        };
        App { icon: pm.map(Arc::new), name, spec }
    }).collect();
    *CATALOG.lock().unwrap() = apps;
}

pub(crate) fn refresh() {
    if LOADING.swap(true, Ordering::AcqRel) {
        return;
    }
    let ok = std::thread::Builder::new().name("launchpad".into()).spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let list = enumerate();
        {
            let skip = no_icon_set().lock().unwrap();
            let mut cat = CATALOG.lock().unwrap();
            let old: std::collections::HashMap<String, Option<Arc<Pixmap>>> = cat.drain(..).map(|a| (a.spec, a.icon)).collect();
            *cat = list
                .into_iter()
                .filter(|(_, spec)| !skip.contains(spec))
                .map(|(name, spec)| App { icon: old.get(&spec).cloned().flatten(), name, spec })
                .collect();
        }
        notify();
        let todo: Vec<String> = CATALOG.lock().unwrap().iter().filter(|a| a.icon.is_none()).map(|a| a.spec.clone()).collect();
        for (i, spec) in todo.iter().enumerate() {
            let pm = if spec == "macdock:settings" {
                std::env::current_exe().ok().and_then(|e| crate::shell::icon(&e.to_string_lossy(), ICON_PX))
            } else {
                crate::shell::icon(spec, ICON_PX).filter(has_visible_icon)
            };
            if let Some(pm) = pm {
                let pm = Arc::new(pm);
                if let Some(a) = CATALOG.lock().unwrap().iter_mut().find(|a| &a.spec == spec) {
                    a.icon = Some(pm);
                }
            } else if spec != "macdock:settings" {
                no_icon_set().lock().unwrap().insert(spec.clone());
                CATALOG.lock().unwrap().retain(|a| &a.spec != spec);
            }
            if i % 14 == 13 {
                notify();
            }
        }
        notify();
        LOADING.store(false, Ordering::Release);
    });
    if ok.is_err() {
        LOADING.store(false, Ordering::Release);
    }
}

const COLS: usize = 7;
const ROWS: usize = 5;
const PER_PAGE: usize = COLS * ROWS;
const SEARCH_W: f32 = 240.0;
const SEARCH_H: f32 = 30.0;
const CHIP_Y: f32 = 76.0;
const CHIP_H: f32 = 26.0;
const ID_APP: u32 = 1; // ids 1..=PER_PAGE: the cells of the page shown
const ID_CAT_ALL: u32 = 70; // "All" category chip
const ID_CAT: u32 = 71; // 71..89: category chips
const ID_SEARCH: u32 = 90; // the search field: a click there must not count as the background
const ID_SETTINGS: u32 = 95; // the settings button
const ID_BACKDROP: u32 = 96; // backdrop quick-adjust palette button
const ID_BP_PANEL: u32 = 200; // panel background (absorbs clicks)
const ID_BP_PRESET: u32 = 201; // 201..204 presets
const ID_BP_BLUR: u32 = 210;
const ID_BP_DIM: u32 = 211;
const ID_BP_VIB: u32 = 212;
const ID_BP_AURORA: u32 = 213;
const ID_BP_COLOR: u32 = 220; // 220..227 background tint color swatches

const BP_COLORS: [(u8, u8, u8); 8] = [
    (0, 0, 0),       // Default neutral
    (24, 59, 107),   // Ocean Blue
    (61, 31, 94),    // Aurora Violet
    (18, 72, 62),    // Forest Teal
    (90, 34, 48),    // Sunset Rose
    (78, 47, 20),    // Warm Amber
    (37, 99, 235),   // Sky Blue
    (215, 224, 240), // Frost Silver
];
const ID_DOT: u32 = 100; // 100..199 the page dots

pub struct Launchpad {
    apps: Vec<App>,
    cat_of: Vec<usize>,
    /// categories that currently have at least one app
    cats: Vec<usize>,
    /// selected category index into `CATS`, or None for "All"
    cat: Option<usize>,
    query: String,
    /// indices into `apps` that match the query/category, in display order
    shown: Vec<usize>,
    page: usize,
    /// keyboard selection, an index into `shown`
    sel: usize,
    /// a scroll in progress: wheel notches add up until a page turn
    wheel: i32,
    /// where the pages are, in pages (2.4 = 40% of the way from page 2 to page 3); eases to `page`
    pos: f32,
    /// a touchpad swipe in progress: the pages follow the fingers until they stop
    swipe: Option<Swipe>,
    /// the screen in DIPs
    screen: (f32, f32),
    last_tick: Option<std::time::Instant>,
    motion: bool,
    /// the search field takes the typing (clicked or typed into); `focus_t` follows it, 0 -> 1
    focus: bool,
    focus_t: f32,
    /// the caret shows solid from here, then blinks
    blink: std::time::Instant,
    /// when the results last changed, for their fade-in
    changed: Option<std::time::Instant>,
    backdrop_open: bool,
    bp_preset: String,
    bp_blur: f32,
    bp_dim: u8,
    bp_vib: f32,
    bp_aurora: bool,
    bp_tint: (u8, u8, u8),
}

/// Wheel units of touchpad scrolling that move one whole page.
const SWIPE_UNITS: f32 = 700.0;
/// No touchpad input for this long means the fingers have lifted.
const SWIPE_END_MS: u128 = 90;

struct Swipe {
    /// the page the swipe began on
    start: usize,
    /// where the fingers alone would put the pages, before the edges hold them back
    raw: f32,
    at: std::time::Instant,
    /// pages per second, for a flick
    vel: f32,
}

impl Launchpad {
    pub fn new(motion: bool) -> Launchpad {
        let mut l = Launchpad::empty(Vec::new(), motion);
        let cfg = crate::config::Config::load();
        l.bp_preset = cfg.launchpad_backdrop_preset.clone();
        l.bp_blur = cfg.launchpad_blur as f32;
        l.bp_dim = (cfg.launchpad_dim.clamp(0.0, 1.0) * 255.0).round() as u8;
        l.bp_vib = cfg.launchpad_vibrancy as f32;
        l.bp_aurora = cfg.launchpad_aurora;
        l.bp_tint = crate::config::parse_hex_rgb(&cfg.launchpad_tint_color);
        crate::flyout::set_backdrop_cfg(crate::flyout::BackdropCfg {
            blur: l.bp_blur,
            dim: l.bp_dim,
            vibrancy: l.bp_vib,
            aurora: l.bp_aurora,
            tint: l.bp_tint,
        });
        l.pick_up();
        refresh();
        l
    }

    fn empty(apps: Vec<App>, motion: bool) -> Launchpad {
        Launchpad {
            apps, cat_of: Vec::new(), cats: Vec::new(), cat: None, query: String::new(), shown: Vec::new(),
            page: 0, sel: 0, wheel: 0, pos: 0.0, swipe: None, screen: (1536.0, 864.0), last_tick: None,
            motion, focus: false, focus_t: 0.0, blink: std::time::Instant::now(), changed: None,
            backdrop_open: false,
            bp_preset: "aurora".into(),
            bp_blur: 9.0,
            bp_dim: 90,
            bp_vib: 1.1,
            bp_aurora: true,
            bp_tint: (0, 0, 0),
        }
    }

    fn pick_up(&mut self) {
        self.apps = CATALOG.lock().map(|c| c.clone()).unwrap_or_default();
        self.sort_out();
    }

    fn sort_out(&mut self) {
        self.cat_of = self.apps.iter().map(|a| classify(&a.name, &a.spec)).collect();
        self.cats = (0..CATS.len()).filter(|c| self.cat_of.contains(c)).collect();
        if self.cat.is_some_and(|c| !self.cats.contains(&c)) {
            self.cat = None;
        }
        self.filter();
    }

    fn filter(&mut self) {
        if self.cat_of.len() != self.apps.len() {
            self.cat_of = self.apps.iter().map(|a| classify(&a.name, &a.spec)).collect();
            self.cats = (0..CATS.len()).filter(|c| self.cat_of.contains(c)).collect();
        }
        let q = self.query.trim().to_lowercase();
        if !q.is_empty() {
            // names starting with the query first, then words starting with it, then anywhere in the name
            let mut hits: Vec<(u8, usize)> = self
                .apps
                .iter()
                .enumerate()
                .filter_map(|(i, a)| a.search_rank(&q).map(|r| (r, i)))
                .collect();
            hits.sort();
            self.shown = hits.into_iter().map(|h| h.1).collect();
        } else if let Some(c) = self.cat {
            self.shown = (0..self.apps.len()).filter(|&i| self.cat_of[i] == c).collect();
        } else {
            self.shown = (0..self.apps.len()).collect();
        }
        let pages = self.pages();
        self.page = self.page.min(pages - 1);
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.pos = self.page as f32;
        self.swipe = None;
    }

    fn set_cat(&mut self, cat: Option<usize>) {
        if self.cat == cat && self.query.is_empty() {
            return;
        }
        self.cat = cat;
        self.query.clear();
        if self.motion {
            self.changed = Some(std::time::Instant::now());
        }
        self.page = 0;
        self.sel = 0;
        self.filter();
    }

    fn pages(&self) -> usize {
        self.shown.len().div_ceil(PER_PAGE).max(1)
    }

    fn app_at(&self, id: u32) -> Option<&App> {
        let cell = id.checked_sub(ID_APP)? as usize;
        if cell >= PER_PAGE {
            return None;
        }
        self.shown.get(self.page * PER_PAGE + cell).map(|&i| &self.apps[i])
    }

    fn set_query(&mut self, q: String) {
        self.query = q;
        self.focus = true;
        self.blink = std::time::Instant::now();
        if self.motion {
            self.changed = Some(std::time::Instant::now());
        }
        self.page = 0;
        self.sel = 0;
        self.filter();
    }

    /// Show page `p`, sliding over from the one shown now.
    fn go(&mut self, p: usize) {
        let p = p.min(self.pages() - 1);
        if p == self.page {
            return;
        }
        self.page = p;
        if self.motion {
            self.last_tick = None;
        } else {
            self.pos = p as f32;
        }
    }

    /// Touchpad scroll (`d` in wheel units, positive = towards the next page): the pages follow it.
    fn swipe_by(&mut self, d: f32) {
        let last = (self.pages() - 1) as f32;
        let now = std::time::Instant::now();
        let fresh = self.swipe.is_none();
        let sw = self.swipe.get_or_insert(Swipe { start: self.page, raw: self.pos, at: now, vel: 0.0 });
        let dt = (now - sw.at).as_secs_f32().max(0.004);
        sw.at = now;
        let step = d / SWIPE_UNITS;
        if !fresh {
            // pages per second, smoothed; the first step has no time before it to measure against
            sw.vel = sw.vel * 0.6 + step / dt * 0.4;
        }
        // one page per swipe, as on macOS: the fingers can pull up to the neighbour and no further
        let lo = (sw.start as f32 - 1.0).max(0.0);
        let hi = (sw.start as f32 + 1.0).min(last);
        sw.raw = (sw.raw + step).clamp(lo - 0.5, hi + 0.5);
        // past the first or last page it gives a little, like a rubber band
        let over = if sw.raw < lo { sw.raw - lo } else if sw.raw > hi { sw.raw - hi } else { 0.0 };
        self.pos = sw.raw.clamp(lo, hi) + over * 0.3;
        self.last_tick = None;
    }

    /// The fingers stopped: settle on the page they pulled to, or the next one if they flicked.
    fn release(&mut self) {
        let Some(sw) = self.swipe.take() else { return };
        let last = self.pages() as i32 - 1;
        let moved = self.pos - sw.start as f32;
        let dir = if moved > 0.12 || sw.vel > 1.2 {
            1
        } else if moved < -0.12 || sw.vel < -1.2 {
            -1
        } else {
            0
        };
        let p = (sw.start as i32 + dir).clamp(0, last) as usize;
        if p != self.page {
            self.sel = p * PER_PAGE;
        }
        self.page = p;
    }

    fn turn(&mut self, d: i32) {
        let p = (self.page as i32 + d).clamp(0, self.pages() as i32 - 1) as usize;
        if p != self.page {
            self.go(p);
            self.sel = p * PER_PAGE;
        }
    }

    fn move_sel(&mut self, d: i32) {
        if self.shown.is_empty() {
            return;
        }
        let s = (self.sel as i32 + d).clamp(0, self.shown.len() as i32 - 1) as usize;
        self.sel = s;
        self.go(s / PER_PAGE);
    }

    fn tick_pages(&mut self, now: std::time::Instant) {
        // a touchpad sends nothing when the fingers lift, so a short silence ends the swipe
        if self.swipe.as_ref().is_some_and(|s| s.at.elapsed().as_millis() > SWIPE_END_MS) {
            self.release();
        }
        if self.swipe.is_some() {
            return;
        }
        let target = self.page as f32;
        if (self.pos - target).abs() <= 0.0005 {
            self.pos = target;
            self.last_tick = Some(now);
            return;
        }
        let dt = self.last_tick.map_or(0.016, |t| (now - t).as_secs_f32()).min(0.05);
        self.last_tick = Some(now);
        // ease out: about 300 ms to settle
        self.pos = target + (self.pos - target) * (-dt * 14.0).exp();
    }

    /// The grid on screen: left edge, top, cell size, icon size.
    fn grid(&self) -> (f32, f32, f32, f32, f32) {
        let (w, h) = self.screen;
        let gw = (w * 0.74).min(1240.0);
        let cell_w = gw / COLS as f32;
        let top = if self.cats.len() > 1 { 116.0 } else { 96.0 };
        let grid_h = (h - top - 96.0).max(300.0);
        let cell_h = grid_h / ROWS as f32;
        let icon = (cell_w * 0.5).min(cell_h * 0.62).clamp(48.0, 104.0);
        ((w - gw) / 2.0, top, cell_w, cell_h, icon)
    }

    /// Category filter pills centred under the search box.
    fn draw_categories(&self, ui: &mut Ui) {
        if self.cats.len() <= 1 {
            return;
        }
        let w = self.screen.0;
        let gap = 8.0;
        let mut items: Vec<(u32, &str, bool)> = Vec::with_capacity(self.cats.len() + 1);
        items.push((ID_CAT_ALL, t("All"), self.cat.is_none() && self.query.is_empty()));
        for &c in &self.cats {
            items.push((ID_CAT + c as u32, t(CATS[c].0), self.cat == Some(c) && self.query.is_empty()));
        }
        let widths: Vec<f32> = items.iter().map(|(_, label, _)| ui.text_w(label, 12.5, 500) + 22.0).collect();
        let total: f32 = widths.iter().sum::<f32>() + gap * (items.len().saturating_sub(1)) as f32;
        let mut x = ((w - total) / 2.0).max(20.0);
        for (i, &(id, label, active)) in items.iter().enumerate() {
            let cw = widths[i];
            if x + cw > w - 20.0 {
                break;
            }
            let hov = ui.hit(id, x, CHIP_Y, cw, CHIP_H);
            let pressed = ui.pressed == Some(id);
            let bg = if active {
                (ACCENT.0, ACCENT.1, ACCENT.2, 0xD8)
            } else if pressed {
                white(0x40)
            } else if hov {
                white(0x2E)
            } else {
                white(0x1A)
            };
            ui.fill(x, CHIP_Y, cw, CHIP_H, CHIP_H / 2.0, bg);
            ui.outline(x, CHIP_Y, cw, CHIP_H, CHIP_H / 2.0, 1.0, white(if active { 0x66 } else if hov { 0x42 } else { 0x24 }));
            let tw = ui.text_w(label, 12.5, 500);
            ui.text_mid(x + (cw - tw) / 2.0, CHIP_Y + CHIP_H / 2.0, label, 12.5, 500, white(if active { 0xFF } else { 0xE6 }), 0.0);
            x += cw + gap;
        }
    }

    /// One page of icons, shifted `dx` DIPs sideways; only the page shown gets clickable spots.
    fn draw_page(&self, ui: &mut Ui, page: usize, dx: f32, live: bool) {
        let (x0, top, cell_w, cell_h, icon) = self.grid();
        let start = page * PER_PAGE;
        for cell in 0..PER_PAGE {
            let Some(&ai) = self.shown.get(start + cell) else { break };
            let (r, c) = (cell / COLS, cell % COLS);
            let x = x0 + c as f32 * cell_w + dx;
            let y = top + r as f32 * cell_h;
            if x + cell_w < 0.0 || x > self.screen.0 {
                continue;
            }
            let ix = x + (cell_w - icon) / 2.0;
            let iy = y + (cell_h - icon - 26.0) / 2.0;
            let id = ID_APP + cell as u32;
            if live {
                ui.hit(id, ix - 10.0, iy - 6.0, icon + 20.0, icon + 34.0);
            }
            let selected = live && !self.query.is_empty() && start + cell == self.sel;
            if selected {
                ui.fill(ix - 10.0, iy - 8.0, icon + 20.0, icon + 20.0, 22.0, white(0x33));
            }
            let a = &self.apps[ai];
            match &a.icon {
                Some(img) => ui.image(img, ix, iy, icon, icon),
                None => ui.fill(ix + icon * 0.08, iy + icon * 0.08, icon * 0.84, icon * 0.84, icon * 0.22, white(0x1F)),
            }
            if live && ui.pressed == Some(id) {
                ui.fill(ix + icon * 0.06, iy + icon * 0.06, icon * 0.88, icon * 0.88, icon * 0.22, (0, 0, 0, 0x55));
            }
            let max = cell_w - 12.0;
            let tw = ui.text_w(a.display_name(), 12.5, 500).min(max);
            let (tx, ty) = (x + (cell_w - tw) / 2.0, iy + icon + 8.0);
            ui.text(tx, ty + 1.0, a.display_name(), 12.5, 500, (0, 0, 0, 0x70), max); // shadow keeps it readable on bright wallpapers
            ui.text(tx, ty, a.display_name(), 12.5, 500, white(0xF2), max);
        }
    }
    fn save_backdrop(&self) {
        crate::flyout::set_backdrop_cfg(crate::flyout::BackdropCfg {
            blur: self.bp_blur,
            dim: self.bp_dim,
            vibrancy: self.bp_vib,
            aurora: self.bp_aurora,
            tint: self.bp_tint,
        });
        let mut cfg = crate::config::Config::load();
        cfg.launchpad_backdrop_preset = self.bp_preset.clone();
        cfg.launchpad_blur = self.bp_blur as f64;
        cfg.launchpad_dim = self.bp_dim as f64 / 255.0;
        cfg.launchpad_vibrancy = self.bp_vib as f64;
        cfg.launchpad_aurora = self.bp_aurora;
        cfg.launchpad_tint_color = if self.bp_tint == (0, 0, 0) {
            String::new()
        } else {
            format!("#{:02X}{:02X}{:02X}", self.bp_tint.0, self.bp_tint.1, self.bp_tint.2)
        };
        cfg.save();
    }

    fn draw_backdrop_popover(&self, ui: &mut Ui, right_x: f32, top_y: f32) {
        let pw = 272.0;
        let ph = 276.0;
        let px = (right_x - pw).max(16.0);
        let py = top_y;
        let zh = crate::i18n::is_zh();

        let _ = ui.hit(ID_BP_PANEL, px, py, pw, ph);
        ui.fill(px, py, pw, ph, 14.0, (24, 26, 34, 0xDC));
        ui.outline(px, py, pw, ph, 14.0, 1.0, white(0x34));

        let mut y = py + 12.0;
        let lx = px + 14.0;
        let iw = pw - 28.0;
        ui.text_mid(lx, y + 7.0, if zh { "启动台背景调节" } else { "Launchpad Backdrop" }, 12.5, 600, white(0xF5), iw);
        y += 22.0;

        let presets = [
            ("frosted", if zh { "磨砂" } else { "Frosted" }),
            ("clear", if zh { "通透" } else { "Clear" }),
            ("aurora", if zh { "极光" } else { "Aurora" }),
            ("midnight", if zh { "午夜" } else { "Midnight" }),
        ];
        let gap = 5.0;
        let cw = (iw - gap * 3.0) / 4.0;
        for (i, (pr, lbl)) in presets.iter().enumerate() {
            let cx = lx + i as f32 * (cw + gap);
            let active = self.bp_preset == *pr;
            let hov = ui.hit(ID_BP_PRESET + i as u32, cx, y, cw, 24.0);
            ui.fill(cx, y, cw, 24.0, 7.0, if active { (ACCENT.0, ACCENT.1, ACCENT.2, 0xE6) } else if hov { white(0x28) } else { white(0x16) });
            let lw = ui.text_w(lbl, 11.0, 600);
            ui.text_mid(cx + (cw - lw) / 2.0, y + 12.0, lbl, 11.0, 600, white(0xFF), 0.0);
        }
        y += 34.0;

        let sliders = [
            (ID_BP_BLUR, if zh { "模糊度" } else { "Blur" }, format!("{:.0}", self.bp_blur), (self.bp_blur / 20.0).clamp(0.0, 1.0)),
            (ID_BP_DIM, if zh { "背景暗度" } else { "Dim" }, format!("{}%", (self.bp_dim as f32 / 2.55).round() as u8), (self.bp_dim as f32 / 220.0).clamp(0.0, 1.0)),
            (ID_BP_VIB, if zh { "鲜艳度" } else { "Vibrancy" }, format!("{:.0}%", self.bp_vib * 100.0), ((self.bp_vib - 0.5) / 1.5).clamp(0.0, 1.0)),
        ];
        for (id, lbl, val, norm) in sliders {
            ui.text_mid(lx, y + 7.0, lbl, 11.5, 500, white(0xDD), iw - 44.0);
            let vw = ui.text_w(&val, 11.0, 600);
            ui.text_mid(lx + iw - vw, y + 7.0, &val, 11.0, 600, white(0x9E), 0.0);
            let sy = y + 16.0;
            let hov = ui.hit(id, lx, sy, iw, 16.0);
            ui.fill(lx, sy + 6.0, iw, 4.0, 2.0, white(0x28));
            ui.fill(lx, sy + 6.0, (iw * norm).max(4.0), 4.0, 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, 0xFF));
            let kx = lx + (iw * norm).clamp(6.0, iw - 6.0);
            ui.circle(kx, sy + 8.0, if hov { 6.5 } else { 5.5 }, white(0xFF));
            y += 38.0;
        }

        ui.text_mid(lx, y + 7.0, if zh { "背景颜色" } else { "Background Color" }, 11.5, 500, white(0xDD), iw);
        y += 18.0;
        let sw_r = 9.0;
        let sw_step = iw / BP_COLORS.len() as f32;
        for (i, &(r, g, b)) in BP_COLORS.iter().enumerate() {
            let cx = lx + sw_step * (i as f32 + 0.5);
            let cy = y + 11.0;
            let active = self.bp_tint == (r, g, b);
            let hov = ui.hit(ID_BP_COLOR + i as u32, cx - 12.0, cy - 12.0, 24.0, 24.0);
            if active || hov {
                ui.circle(cx, cy, sw_r + 2.5, white(if active { 0xF5 } else { 0x60 }));
            }
            let (dr, dg, db) = if (r, g, b) == (0, 0, 0) { (36, 38, 46) } else { (r, g, b) };
            ui.circle(cx, cy, sw_r, (dr, dg, db, 0xFF));
            if (r, g, b) == (0, 0, 0) {
                ui.circle(cx, cy, sw_r - 2.0, (22, 24, 30, 0xFF));
            }
        }
        y += 30.0;

        let hov_a = ui.hit(ID_BP_AURORA, lx, y, iw, 26.0);
        if hov_a {
            ui.fill(lx, y, iw, 26.0, 7.0, white(0x16));
        }
        ui.text_mid(lx + 2.0, y + 13.0, if zh { "极光灵动光效" } else { "Aurora Drift" }, 11.5, 500, white(0xE8), iw - 46.0);
        let (tw, th) = (32.0, 18.0);
        let (tx, ty) = (lx + iw - tw, y + 4.0);
        ui.fill(tx, ty, tw, th, th / 2.0, if self.bp_aurora { (ACCENT.0, ACCENT.1, ACCENT.2, 0xFF) } else { white(0x32) });
        ui.circle(if self.bp_aurora { tx + tw - 9.0 } else { tx + 9.0 }, ty + th / 2.0, 6.8, white(0xFF));
    }
}

impl Content for Launchpad {
    fn animating(&self) -> bool {
        self.swipe.is_some()
            || (self.pos - self.page as f32).abs() > 0.0005
            || (self.focus_t - if self.focus { 1.0 } else { 0.0 }).abs() > 0.001
            || self.changed.is_some()
            || (self.bp_aurora && self.motion)
    }

    fn period_ms(&self) -> u32 {
        BLINK_MS as u32 / 2 // often enough that the caret's blink lands on time
    }

    fn escape(&mut self) -> Cmd {
        if !self.query.is_empty() {
            self.set_query(String::new());
            Cmd::None
        } else if self.cat.is_some() {
            self.set_cat(None);
            Cmd::None
        } else if self.focus {
            self.focus = false;
            Cmd::None
        } else {
            Cmd::Close
        }
    }

    fn motion(&self) -> bool {
        self.motion
    }

    fn tick(&mut self) {
        let now = std::time::Instant::now();
        let dt = self.last_tick.map_or(0.016, |t| (now - t).as_secs_f32()).min(0.05);
        let goal = if self.focus { 1.0 } else { 0.0 };
        if !self.motion {
            self.focus_t = goal;
        } else if (self.focus_t - goal).abs() > 0.001 {
            self.focus_t = goal + (self.focus_t - goal) * (-dt * 16.0).exp();
        } else {
            self.focus_t = goal;
        }
        if self.changed.is_some_and(|c| c.elapsed().as_secs_f32() * 1000.0 > RESULTS_IN_MS) {
            self.changed = None;
        }
        self.tick_pages(now);
    }

    fn width(&self) -> f32 {
        self.screen.0
    }

    fn stage(&mut self, w: f32, h: f32) -> bool {
        self.screen = (w, h);
        true
    }

    fn opened(&mut self, hwnd: isize) {
        NOTIFY.store(hwnd, Ordering::Relaxed);
    }

    fn closing(&mut self) {
        NOTIFY.store(0, Ordering::Relaxed);
        crate::flyout::release_backdrop_src();
        self.apps.clear();
        trim_icons();
        crate::gfx::trim_working_set();
    }

    fn data(&mut self) {
        self.pick_up();
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let (w, h) = self.screen;
        // search field, small and centred at the top
        let sx = (w - SEARCH_W) / 2.0;
        let sy = 34.0;
        let hov = ui.hit(ID_SEARCH, sx, sy, SEARCH_W, SEARCH_H);
        // empty and idle, the glass and the label sit in the middle; focused, the label slides to the left edge
        // where the typing starts and the field brightens
        let f = ease_out(self.focus_t);
        let lit = if hov && !self.focus { 0x0E } else { 0 };
        ui.fill(sx, sy, SEARCH_W, SEARCH_H, SEARCH_H / 2.0, white(0x2E + (0x14 as f32 * f) as u8 + lit));
        ui.outline(sx, sy, SEARCH_W, SEARCH_H, SEARCH_H / 2.0, 1.0, white(0x2E + (0x30 as f32 * f) as u8 + lit));
        let my = sy + SEARCH_H / 2.0;
        let caret_on = self.focus && (self.blink.elapsed().as_millis() / BLINK_MS) % 2 == 0;
        let caret = (ACCENT.0, ACCENT.1, ACCENT.2, 255);
        if self.query.is_empty() {
            let label = t("Search");
            let lw = ui.text_w(label, 13.0, 400);
            let (centre, left) = ((w - lw - 20.0) / 2.0, sx + 10.0);
            let gx = centre + (left - centre) * f;
            let a = (0xB3 as f32 - 0x33 as f32 * f) as u8;
            ui.glyph(gx + 6.0, my, '\u{E721}', 11.5, white(0xB3));
            ui.text_mid(gx + 20.0, my, label, 13.0, 400, white(a), 0.0);
            if caret_on {
                ui.fill(gx + 19.0, my - 7.5, 1.5, 15.0, 0.0, caret);
            }
        } else {
            ui.glyph(sx + 16.0, my, '\u{E721}', 11.5, white(0xB3));
            let tx = sx + 30.0;
            let end = ui.text_mid(tx, my, &self.query, 13.0, 400, white(0xF2), SEARCH_W - 44.0);
            if caret_on {
                ui.fill(tx + end.min(SEARCH_W - 44.0) + 1.0, my - 7.5, 1.5, 15.0, 0.0, caret);
            }
        }

        // Backdrop quick-adjust palette button + Settings button in top right
        let btn_sz = 30.0;
        let btn_x = (w - 48.0).max(sx + SEARCH_W + 58.0);
        let btn_y = sy + (SEARCH_H - btn_sz) / 2.0;
        let bp_x = btn_x - btn_sz - 10.0;
        let hov_bp = ui.hit(ID_BACKDROP, bp_x, btn_y, btn_sz, btn_sz);
        let bg_bp = if self.backdrop_open {
            (ACCENT.0, ACCENT.1, ACCENT.2, 0xCC)
        } else {
            white(if ui.pressed == Some(ID_BACKDROP) { 0x44 } else if hov_bp { 0x2D } else { 0x1A })
        };
        ui.fill(bp_x, btn_y, btn_sz, btn_sz, btn_sz / 2.0, bg_bp);
        ui.outline(bp_x, btn_y, btn_sz, btn_sz, btn_sz / 2.0, 1.0, white(if hov_bp || self.backdrop_open { 0x4F } else { 0x24 }));
        ui.glyph(bp_x + btn_sz / 2.0, btn_y + btn_sz / 2.0, '\u{E790}', 13.0, white(if hov_bp || self.backdrop_open { 0xFF } else { 0xD0 }));
        let hov_set = ui.hit(ID_SETTINGS, btn_x, btn_y, btn_sz, btn_sz);
        let bg_set = white(if ui.pressed == Some(ID_SETTINGS) { 0x44 } else if hov_set { 0x2D } else { 0x1A });
        ui.fill(btn_x, btn_y, btn_sz, btn_sz, btn_sz / 2.0, bg_set);
        ui.outline(btn_x, btn_y, btn_sz, btn_sz, btn_sz / 2.0, 1.0, white(if hov_set { 0x3F } else { 0x24 }));
        ui.glyph(btn_x + btn_sz / 2.0, btn_y + btn_sz / 2.0, '\u{E713}', 13.0, white(if hov_set { 0xFF } else { 0xD0 }));

        // Category pills bar
        self.draw_categories(ui);

        let (_, top, _, cell_h, _) = self.grid();
        let grid_h = cell_h * ROWS as f32;
        if self.shown.is_empty() {
            let msg = t(if self.apps.is_empty() { "Loading apps…" } else { "No Results" });
            let mw = ui.text_w(msg, 20.0, 500);
            ui.text_mid((w - mw) / 2.0, top + grid_h / 2.0, msg, 20.0, 500, white(0xB3), 0.0);
        }
        // every page within reach of `pos`, side by side; only the settled one takes clicks
        let pages_n = self.pages();
        let settled = self.swipe.is_none() && (self.pos - self.page as f32).abs() < 0.02;
        let first = self.pos.floor().max(0.0) as usize;
        let fresh = self.changed.map(|c| ease_out(c.elapsed().as_secs_f32() * 1000.0 / RESULTS_IN_MS));
        if let Some(e) = fresh {
            // new results: the grid fades in and settles from a touch smaller
            ui.layer(0.0, top - 12.0, w, grid_h + 24.0, 0.25 + 0.75 * e, 0.97 + 0.03 * e, [0.0; 4], |ui| {
                self.draw_page(ui, self.page, 0.0, true);
            });
        } else {
            for p in first..(first + 2).min(pages_n) {
                let dx = (p as f32 - self.pos) * w;
                if dx.abs() < w {
                    self.draw_page(ui, p, dx, settled && p == self.page);
                }
            }
        }

        // page dots
        let pages = self.pages();
        let dy = top + grid_h + 30.0;
        if pages > 1 {
            let gap = 18.0;
            let x0 = (w - gap * (pages - 1) as f32) / 2.0;
            for p in 0..pages {
                let cx = x0 + gap * p as f32;
                let hov = ui.hit(ID_DOT + p as u32, cx - 8.0, dy - 8.0, 16.0, 16.0);
                let a = if p == self.page { 0xF2 } else if hov { 0x99 } else { 0x59 };
                ui.circle(cx, dy, 4.0, white(a));
            }
        }
        if self.backdrop_open {
            self.draw_backdrop_popover(ui, btn_x + btn_sz, btn_y + btn_sz + 10.0);
        }
        h
    }

    fn click(&mut self, id: u32, fx: f32) -> Cmd {
        if id == ID_BACKDROP {
            self.backdrop_open = !self.backdrop_open;
            return Cmd::None;
        }
        if id == ID_BP_PANEL {
            return Cmd::None;
        }
        if (ID_BP_PRESET..ID_BP_PRESET + 4).contains(&id) {
            let pr = match id - ID_BP_PRESET {
                0 => "frosted",
                1 => "clear",
                2 => "aurora",
                _ => "midnight",
            };
            let mut tmp = crate::config::Config::load();
            tmp.apply_launchpad_preset(pr);
            self.bp_preset = tmp.launchpad_backdrop_preset.clone();
            self.bp_blur = tmp.launchpad_blur as f32;
            self.bp_dim = (tmp.launchpad_dim.clamp(0.0, 1.0) * 255.0).round() as u8;
            self.bp_vib = tmp.launchpad_vibrancy as f32;
            self.bp_aurora = tmp.launchpad_aurora;
            self.bp_tint = crate::config::parse_hex_rgb(&tmp.launchpad_tint_color);
            self.save_backdrop();
            return Cmd::None;
        }
        if id == ID_BP_BLUR {
            self.bp_blur = (fx.clamp(0.0, 1.0) * 20.0).round();
            self.save_backdrop();
            return Cmd::None;
        }
        if id == ID_BP_DIM {
            self.bp_dim = (fx.clamp(0.0, 1.0) * 220.0).round() as u8;
            self.save_backdrop();
            return Cmd::None;
        }
        if id == ID_BP_VIB {
            self.bp_vib = ((0.5 + fx.clamp(0.0, 1.0) * 1.5) * 20.0).round() / 20.0;
            self.save_backdrop();
            return Cmd::None;
        }
        if (ID_BP_COLOR..ID_BP_COLOR + BP_COLORS.len() as u32).contains(&id) {
            let col = BP_COLORS[(id - ID_BP_COLOR) as usize];
            self.bp_tint = col;
            if col != (0, 0, 0) && self.bp_dim < 70 {
                self.bp_dim = 100;
            }
            self.save_backdrop();
            return Cmd::None;
        }
        if id == ID_BP_AURORA {
            self.bp_aurora = !self.bp_aurora;
            self.save_backdrop();
            return Cmd::None;
        }
        if id == ID_SETTINGS {
            return Cmd::Settings;
        }
        if id == ID_CAT_ALL {
            self.set_cat(None);
            return Cmd::None;
        }
        if (ID_CAT..ID_SEARCH).contains(&id) {
            let c = (id - ID_CAT) as usize;
            if c < CATS.len() {
                self.set_cat(if self.cat == Some(c) { None } else { Some(c) });
            }
            return Cmd::None;
        }
        if (ID_DOT..ID_BP_PANEL).contains(&id) {
            self.go((id - ID_DOT) as usize);
            return Cmd::None;
        }
        if id == ID_SEARCH {
            self.focus = true;
            self.blink = std::time::Instant::now();
            return Cmd::None;
        }
        match self.app_at(id) {
            Some(a) => {
                if a.spec == "macdock:settings" {
                    Cmd::Settings
                } else {
                    Cmd::Launch(a.spec.clone())
                }
            }
            None => Cmd::None,
        }
    }

    fn right_click(&mut self, id: u32) -> Cmd {
        if id == ID_SETTINGS {
            return Cmd::Settings;
        }
        match self.app_at(id) {
            Some(a) => {
                if a.spec == "macdock:settings" {
                    Cmd::Settings
                } else {
                    Cmd::Pin(a.spec.clone())
                }
            }
            None => Cmd::None,
        }
    }

    fn drag(&mut self, id: u32, fx: f32) {
        if matches!(id, ID_BP_BLUR | ID_BP_DIM | ID_BP_VIB) {
            let _ = self.click(id, fx);
        }
    }

    fn wheel(&mut self, delta: i32) {
        // a touchpad scrolls in small steps; a mouse wheel in whole notches of 120
        if self.motion && (delta % 120 != 0 || self.swipe.is_some()) {
            self.swipe_by(-delta as f32);
            return;
        }
        self.wheel += delta;
        if self.wheel.abs() >= 120 {
            self.turn(if self.wheel < 0 { 1 } else { -1 });
            self.wheel = 0;
        }
    }

    fn hwheel(&mut self, delta: i32) {
        // fingers moving left scroll right, which brings in the next page
        if self.motion {
            self.swipe_by(delta as f32);
        } else {
            self.wheel(-delta);
        }
    }

    fn char(&mut self, c: char) -> Cmd {
        match c {
            '\u{8}' => {
                let mut q = self.query.clone();
                q.pop();
                self.set_query(q);
            }
            '\r' => {
                if let Some(&i) = self.shown.get(self.sel) {
                    if self.apps[i].spec == "macdock:settings" {
                        return Cmd::Settings;
                    }
                    return Cmd::Launch(self.apps[i].spec.clone());
                }
            }
            c if !c.is_control() && self.query.chars().count() < 40 => {
                let q = format!("{}{c}", self.query);
                self.set_query(q);
            }
            _ => {}
        }
        Cmd::None
    }

    fn key(&mut self, vk: u32) -> Cmd {
        match vk {
            0x25 => self.move_sel(-1),          // left
            0x27 => self.move_sel(1),           // right
            0x26 => self.move_sel(-(COLS as i32)), // up
            0x28 => self.move_sel(COLS as i32), // down
            0x21 => self.turn(-1),              // page up
            0x22 => self.turn(1),               // page down
            _ => {}
        }
        Cmd::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(names: &[&str]) -> Launchpad {
        let apps = names.iter().map(|n| App { name: n.to_string(), spec: format!("shell:AppsFolder\\{n}"), icon: None }).collect();
        let mut l = Launchpad::empty(apps, false);
        l.sort_out();
        l
    }

    #[test]
    fn search_ranks_prefix_first() {
        let mut l = pad(&["Microsoft Edge", "Edge Canary", "Paint", "Notepad"]);
        l.set_query("edge".into());
        let names: Vec<&str> = l.shown.iter().map(|&i| l.apps[i].name.as_str()).collect();
        assert_eq!(names, ["Edge Canary", "Microsoft Edge"]);
        l.set_query("pad".into());
        assert_eq!(l.shown.len(), 1);
    }

    #[test]
    fn settings_button_and_search_open_settings() {
        let mut l = Launchpad::empty(vec![
            App { name: "MacDock Settings".into(), spec: "macdock:settings".into(), icon: None },
            App { name: "Calculator".into(), spec: "shell:AppsFolder\\calc".into(), icon: None },
        ], false);
        l.sort_out();

        // 1. Click settings button directly
        assert!(matches!(l.click(ID_SETTINGS, 0.0), Cmd::Settings));
        assert!(matches!(l.right_click(ID_SETTINGS), Cmd::Settings));

        // 2. Search "settings" and launch via Enter
        l.set_query("settings".into());
        assert_eq!(l.shown.len(), 1);
        assert!(matches!(l.char('\r'), Cmd::Settings));

        // 3. Click app cell
        assert!(matches!(l.click(ID_APP, 0.0), Cmd::Settings));
    }

    #[test]
    fn search_matches_initials_and_near_misses() {
        assert_eq!(initials("Visual Studio Code"), "vsc");
        assert_eq!(initials("PowerShell 7"), "ps7");
        assert_eq!(initials("Microsoft Edge"), "me");
        assert_eq!(rank("Visual Studio Code", "vsc"), Some(2));
        assert_eq!(rank("PowerShell", "ps"), Some(2));
        assert_eq!(rank("Google Chrome", "chrme"), Some(4));
        assert_eq!(rank("Notepad", "ntpd"), Some(4));
        // letters spread far apart are no match, and one or two letters never match that loosely
        assert_eq!(rank("Microsoft Teams Classic", "mtc"), Some(2));
        assert_eq!(rank("Calculator", "cr"), None);
        assert_eq!(rank("Windows Security", "wsy"), None);
        let mut l = pad(&["Visual Studio Code", "Visual Studio Installer", "Code Writer"]);
        l.set_query("vsc".into());
        assert_eq!(l.shown.iter().map(|&i| l.apps[i].name.as_str()).collect::<Vec<_>>(), ["Visual Studio Code"]);
    }

    #[test]
    fn junk_and_clutter_tools_are_skipped() {
        assert!(junk("Uninstall Foo", "x"));
        assert!(junk("卸载微信", "x"));
        assert!(junk("Foo website", "x"));
        assert!(junk("Foo", "https://foo"));
        assert!(!junk("Visual Studio Code", "Microsoft.VisualStudioCode"));

        // System micro-tools & dev CLI sub-shortcuts are filtered out
        assert!(is_clutter_tool("ODBC Data Sources (64-bit)", "x"));
        assert!(is_clutter_tool("Event Viewer", "x"));
        assert!(is_clutter_tool("事件查看器", "x"));
        assert!(is_clutter_tool("Git Bash", "x"));
        assert!(is_clutter_tool("IDLE (Python 3.12 64-bit)", "x"));
        assert!(is_clutter_tool("Developer Command Prompt for VS 2022", "x"));
        assert!(is_clutter_tool("Character Map", "x"));

        // Everyday apps are preserved
        assert!(!is_clutter_tool("Calculator", "x"));
        assert!(!is_clutter_tool("计算器", "x"));
        assert!(!is_clutter_tool("Visual Studio Code", "Microsoft.VisualStudioCode"));
        assert!(!is_clutter_tool("微信", "Tencent.WeChat"));
        assert!(!is_clutter_tool("Windows Terminal", "Microsoft.WindowsTerminal"));
    }

    #[test]
    fn bilingual_classification_and_category_chips() {
        assert_eq!(CATS[classify("微信", "Tencent.WeChat")].0, "Social");
        assert_eq!(CATS[classify("飞书", "Lark")].0, "Social");
        assert_eq!(CATS[classify("WPS Office", "wps")].0, "Office");
        assert_eq!(CATS[classify("豆包", "doubao")].0, "Office");
        assert_eq!(CATS[classify("Visual Studio Code", "vscode")].0, "Developer");
        assert_eq!(CATS[classify("网易云音乐", "cloudmusic")].0, "Media");
        assert_eq!(CATS[classify("剪映专业版", "jianying")].0, "Media");
        assert_eq!(CATS[classify("原神", "genshin")].0, "Games");
        assert_eq!(CATS[classify("Snipaste", "snipaste")].0, "Utilities");
        assert_eq!(CATS[classify("Activity Tracker", "unknown")].0, "Other");

        let mut l = pad(&["微信", "Visual Studio Code", "Steam", "网易云音乐"]);
        assert_eq!(l.shown.len(), 4);
        // Click Social chip (index 0)
        l.click(ID_CAT + 0, 0.0);
        assert_eq!(l.shown.len(), 1);
        assert_eq!(l.apps[l.shown[0]].name, "微信");
        // Escape clears category first
        assert!(matches!(l.escape(), Cmd::None));
        assert_eq!(l.cat, None);
        assert_eq!(l.shown.len(), 4);
    }

    #[test]
    fn paging_and_selection() {
        let names: Vec<String> = (0..80).map(|i| format!("App {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut l = pad(&refs);
        assert_eq!(l.pages(), 3);
        l.turn(1);
        assert_eq!(l.page, 1);
        l.move_sel(PER_PAGE as i32);
        assert_eq!(l.page, 2);
        l.turn(5);
        assert_eq!(l.page, 2);
    }

    fn swipe_pad() -> Launchpad {
        let names: Vec<String> = (0..80).map(|i| format!("App {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut l = pad(&refs);
        l.motion = true;
        l
    }

    /// Lift the fingers and let the pages settle.
    fn settle(l: &mut Launchpad) {
        if let Some(s) = l.swipe.as_mut() {
            s.at -= std::time::Duration::from_millis(200);
        }
        for _ in 0..200 {
            l.tick();
            l.last_tick = l.last_tick.map(|t| t - std::time::Duration::from_millis(16));
        }
    }

    #[test]
    fn touchpad_swipe_follows_and_snaps() {
        let mut l = swipe_pad();
        // a slow drag halfway: the pages sit where the fingers are
        for _ in 0..5 {
            l.wheel(-70);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!((l.pos - 0.5).abs() < 0.01, "pos {}", l.pos);
        assert!(l.animating());
        settle(&mut l);
        assert_eq!(l.page, 1);
        assert_eq!(l.pos, 1.0);

        // a small slow pull springs back
        for _ in 0..2 {
            l.hwheel(-20);
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        settle(&mut l);
        assert_eq!(l.page, 1);

        // a long drag still turns only one page
        for _ in 0..30 {
            l.hwheel(120 + 1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(l.pos < 2.2, "pos {}", l.pos); // the last page: only the rubber band past it
        settle(&mut l);
        assert_eq!(l.page, 2);

        // past the last page it gives a little, then comes back
        for _ in 0..4 {
            l.hwheel(100);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(l.pos > 2.0 && l.pos < 2.2, "pos {}", l.pos);
        settle(&mut l);
        assert_eq!((l.page, l.pos), (2, 2.0));

        // a mouse wheel notch still turns a page at once
        l.wheel(120);
        assert_eq!(l.page, 1);
    }

    /// Real app list rendered to target/launchpad.png (cargo test launchpad_snapshot -- --ignored).
    #[test]
    #[ignore]
    fn launchpad_snapshot() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let apps: Vec<App> = enumerate()
            .into_iter()
            .map(|(name, spec)| App { icon: crate::shell::icon(&spec, ICON_PX).map(Arc::new), name, spec })
            .collect();
        assert!(apps.len() > 10, "only {} apps", apps.len());
        let mut l = Launchpad::empty(apps, false);
        l.sort_out();
        let (w, h, px) = crate::flyout::snapshot_stage(&mut l, 1536.0, 864.0, 1.25);
        let path = format!(r"{}\target\launchpad.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, &px));
    }
}
