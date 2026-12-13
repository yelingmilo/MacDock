use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, BOOL};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW,
    IsWindowVisible, SystemParametersInfoW, SPI_SETDESKWALLPAPER,
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
};

use crate::config::Config;
use crate::shell;

const IMAGE_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "bmp", "webp", "gif"];

#[derive(Clone)]
struct ZipEntry {
    name: String,
    method: u16,
    local_offset: u32,
    compressed_size: u32,
}

#[derive(Clone)]
pub struct Slideshow {
    entries: Vec<String>,
    index: usize,
    last: Instant,
    seed: u64,
    source_signature: String,
    pub avoiding: Option<&'static str>,
}

impl Slideshow {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: 0,
            last: Instant::now(),
            seed: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64,
            source_signature: String::new(),
            avoiding: None,
        }
    }

    pub fn next(&mut self, cfg: &Config) {
        self.refresh_entries(cfg);
        if self.entries.is_empty() {
            return;
        }
        if cfg.wallpaper_shuffle {
            self.index = self.next_random_index(cfg.wallpaper_selected.is_empty());
        } else {
            self.index = (self.index + 1) % self.entries.len();
        }
        self.apply_current(cfg);
        self.last = Instant::now();
    }

    pub fn tick(&mut self, cfg: &Config, fullscreen: bool) {
        if !cfg.wallpaper_enabled || fullscreen || cfg.wallpaper_source.trim().is_empty() {
            return;
        }
        let interval = Duration::from_secs(cfg.wallpaper_interval_mins.clamp(1, 24 * 60) as u64 * 60);
        if self.last.elapsed() >= interval {
            self.next(cfg);
        }
    }

    fn refresh_entries(&mut self, cfg: &Config) {
        let signature = format!("{}|{}", cfg.wallpaper_source, cfg.wallpaper_selected.join("\n"));
        if signature != self.source_signature {
            self.entries = selected_entries(cfg);
            self.source_signature = signature;
            self.index = 0;
        }
    }

    fn next_random_index(&mut self, allow_any: bool) -> usize {
        let len = self.entries.len();
        if len <= 1 {
            return 0;
        }
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut candidate = (self.seed as usize) % len;
        if !allow_any && len > 1 {
            candidate = candidate % len;
        }
        if candidate == self.index {
            candidate = (candidate + 1) % len;
        }
        candidate
    }

    fn apply_current(&mut self, cfg: &Config) {
        self.avoiding = detect_live_wallpaper();
        if let Some(name) = self.avoiding {
            if !cfg.wallpaper_force_override {
                return;
            }
        }
        let Some(entry) = self.entries.get(self.index).cloned() else {
            return;
        };
        let Some(path) = materialize(cfg, &entry) else {
            return;
        };
        let mut wide = crate::shell::wide(&path);
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(wide.as_mut_ptr().cast()),
                SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            );
        }
    }
}

pub fn list_entries(source: &str) -> Vec<String> {
    let source = source.trim();
    if source.is_empty() {
        return Vec::new();
    }
    let path = std::path::Path::new(source);
    if path.is_dir() {
        let mut out = Vec::new();
        if let Ok(read) = std::fs::read_dir(path) {
            for item in read.flatten() {
                let p = item.path();
                if p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(is_image_ext) {
                    if let Some(s) = p.to_str() {
                        out.push(s.to_string());
                    }
                }
            }
        }
        out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
        out
    } else if path.is_file() && source.to_ascii_lowercase().ends_with(".zip") {
        parse_zip_entries(source)
            .unwrap_or_default()
            .into_iter()
            .map(|e| e.name)
            .collect()
    } else {
        Vec::new()
    }
}

fn selected_entries(cfg: &Config) -> Vec<String> {
    let all = list_entries(&cfg.wallpaper_source);
    if cfg.wallpaper_selected.is_empty() {
        all
    } else {
        all.into_iter()
            .filter(|entry| cfg.wallpaper_selected.iter().any(|s| s == entry))
            .collect()
    }
}

fn is_image_ext(ext: &str) -> bool {
    IMAGE_EXTENSIONS
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
}

fn is_safe_zip_name(name: &str) -> bool {
    let lower = name.replace('\\', "/").to_ascii_lowercase();
    !lower.starts_with("__macosx/")
        && !lower.contains("/../")
        && !lower.starts_with("../")
        && name != ".."
        && name != "."
        && !name.contains('\\')
}

fn parse_zip_entries(source: &str) -> Option<Vec<ZipEntry>> {
    let data = std::fs::read(source).ok()?;
    let size = data.len();
    let search_from = size.saturating_sub(65_557);
    let mut eocd = None;
    for i in (search_from..=size.saturating_sub(22)).rev() {
        if data[i..].starts_with(&0x06054b50u32.to_le_bytes()) {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd?;
    let total = read_u16(&data, eocd + 10)? as usize;
    let cd_size = read_u32(&data, eocd + 12)? as usize;
    let cd_offset = read_u32(&data, eocd + 16)? as usize;
    let cd_end = cd_offset.checked_add(cd_size).filter(|end| *end <= size)?;
    let mut entries = Vec::new();
    let mut pos = cd_offset;
    while pos < cd_end {
        if !data[pos..].starts_with(&0x02014b50u32.to_le_bytes()) {
            break;
        }
        let method = read_u16(&data, pos + 10)?;
        let compressed_size = read_u32(&data, pos + 20)?;
        let name_len = read_u16(&data, pos + 28)? as usize;
        let extra_len = read_u16(&data, pos + 30)? as usize;
        let comment_len = read_u16(&data, pos + 32)? as usize;
        let local_offset = read_u32(&data, pos + 42)?;
        let name_start = pos + 46;
        let name_end = name_start.checked_add(name_len).filter(|end| *end <= cd_end)?;
        let name = String::from_utf8(data[name_start..name_end].to_vec()).ok();
        if let Some(name) = name {
            let name = name.replace('\\', "/");
            let ext = name.rsplit('.').next().unwrap_or("");
            let is_dir = name.ends_with('/');
            if !is_dir && is_safe_zip_name(&name) && is_image_ext(ext) {
                entries.push(ZipEntry { name, method, local_offset, compressed_size });
            }
        }
        pos = name_end.checked_add(extra_len)?.checked_add(comment_len)?;
        if entries.len() >= total {
            break;
        }
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Some(entries)
}

fn read_u16(data: &[u8], pos: usize) -> Option<u16> {
    let bytes = data.get(pos..pos + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32(data: &[u8], pos: usize) -> Option<u32> {
    let bytes = data.get(pos..pos + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn materialize(cfg: &Config, entry: &str) -> Option<String> {
    let source = std::path::Path::new(&cfg.wallpaper_source);
    if source.is_dir() {
        return std::path::Path::new(entry).is_file().then(|| entry.to_string());
    }
    if !source.is_file() || !cfg.wallpaper_source.to_ascii_lowercase().ends_with(".zip") {
        return None;
    }
    let zip_entries = parse_zip_entries(&cfg.wallpaper_source)?;
    let zip_entry = zip_entries.iter().find(|z| z.name == entry)?;
    let ext = entry.rsplit('.').next().unwrap_or("jpg").to_ascii_lowercase();
    let local = std::env::var("LOCALAPPDATA").ok()?;
    let cache = format!("{local}\\MacDock\\wallpaper_cache");
    std::fs::create_dir_all(&cache).ok()?;
    let output = format!("{cache}\\current.{ext}");
    match zip_entry.method {
        0 => {
            let data = std::fs::read(&cfg.wallpaper_source).ok()?;
            let local_offset = zip_entry.local_offset as usize;
            if data.get(local_offset..local_offset + 30)?.starts_with(&0x04034b50u32.to_le_bytes()) == false {
                return None;
            }
            let name_len = read_u16(&data, local_offset + 26)? as usize;
            let extra_len = read_u16(&data, local_offset + 28)? as usize;
            let start = local_offset.checked_add(30)?.checked_add(name_len)?.checked_add(extra_len)?;
            let end = start.checked_add(zip_entry.compressed_size as usize)?;
            let bytes = data.get(start..end)?;
            std::fs::write(&output, bytes).ok()?;
            Some(output)
        }
        8 => {
            let tmp = format!("{cache}\\extract");
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp).ok()?;
            use std::os::windows::process::CommandExt;
            use windows::Win32::System::Threading::CREATE_NO_WINDOW;
            let status = Command::new("tar.exe")
                .args(["-xf", &cfg.wallpaper_source, "-C", &tmp, entry])
                .creation_flags(CREATE_NO_WINDOW.0)
                .status()
                .ok()?;
            if !status.success() {
                return None;
            }
            let extracted = std::path::Path::new(&tmp).join(entry);
            std::fs::rename(&extracted, &output).ok().or_else(|| {
                std::fs::copy(&extracted, &output).ok().map(|_| ())
            }).ok()?;
            let _ = std::fs::remove_dir_all(&tmp);
            std::path::Path::new(&output).is_file().then_some(output)
        }
        _ => None,
    }
}

pub fn detect_live_wallpaper() -> Option<&'static str> {
    unsafe extern "system" fn collect_top(hwnd: HWND, found: LPARAM) -> BOOL {
        let state = &mut *(found.0 as *mut Option<&'static str>);
        if state.is_some() {
            return true.into();
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls) as usize;
        let class = String::from_utf16_lossy(&cls[..n]);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
        if class == "Progman" || class == "WorkerW" {
            unsafe extern "system" fn collect_child(child: HWND, found: LPARAM) -> BOOL {
                let state = &mut *(found.0 as *mut Option<&'static str>);
                if state.is_some() {
                    return true.into();
                }
                let pid = crate::shell::window_pid(child);
                if let Some(name) = crate::shell::exe_name(pid) {
                    *state = live_name(&name);
                }
                if state.is_some() { true.into() } else { false.into() }
            }
            let mut found_local = *state;
            let _ = EnumChildWindows(hwnd, Some(collect_child), LPARAM(&mut found_local as *mut Option<&'static str> as isize));
            if found_local.is_some() {
                *state = found_local;
                return true.into();
            }
        }
        let pid = crate::shell::window_pid(hwnd);
        if let Some(name) = crate::shell::exe_name(pid) {
            *state = live_name(&name);
        }
        BOOL(!state.is_some())
    }

    let mut found = None;
    unsafe {
        let _ = EnumWindows(Some(collect_top), LPARAM(&mut found as *mut Option<&'static str> as isize));
    }
    found
}

fn live_name(exe: &str) -> Option<&'static str> {
    let lower = exe.to_ascii_lowercase();
    if lower.ends_with("wallpaper32.exe") || lower.ends_with("wallpaper64.exe") {
        Some("Wallpaper Engine")
    } else if lower.ends_with("lively.exe") {
        Some("Lively Wallpaper")
    } else if lower.ends_with("sucrose.exe") {
        Some("Sucrose")
    } else if lower.ends_with("weebp.exe") {
        Some("WeeBP")
    } else {
        None
    }
}
