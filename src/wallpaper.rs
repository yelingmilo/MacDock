use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, BOOL};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW,
    IsWindowVisible, SystemParametersInfoW, SPI_SETDESKWALLPAPER,
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
};

use crate::config::Config;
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
}

impl Slideshow {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: 0,
            last: Instant::now(),
            seed: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64,
            source_signature: String::new(),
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

    /// Put the current picture on the desktop now: the switch was just turned on, the source changed
    /// or Force override came on, so this shouldn't wait for the interval to come round.
    pub fn show(&mut self, cfg: &Config) {
        self.refresh_entries(cfg);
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
        // the flag is part of it: "Clear" then "Select All" leaves the list empty both times, but
        // between them the set goes from nothing to everything
        let signature = format!(
            "{}|{}|{}",
            cfg.wallpaper_source,
            cfg.wallpaper_custom_selection,
            cfg.wallpaper_selected.join("\n")
        );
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
        // the move itself happens on the wallpaper thread: the UI thread only hands over what to show
        let Some(entry) = self.entries.get(self.index).cloned() else {
            return;
        };
        // Force override is what lets MacDock take the desktop from a dynamic wallpaper app, which
        // means telling that app to stop before the picture goes up
        let control = cfg.wallpaper_force_override.then_some(ControlCmd::Stop);
        queue_apply(&cfg.wallpaper_source, &entry, cfg.wallpaper_force_override, control);
    }
}

// ---------------------------------------------------------------------------------- wallpaper thread

/// A picture switch handed to the wallpaper thread. Unpacking a ZIP's deflated picture, reading a
/// stored one and asking the shell for a new desktop background are all disk and shell work, so the
/// UI thread only ever builds this struct and sends it.
struct ApplyTask {
    source: String,
    entry: String,
    force_override: bool,
    /// `Some` when a dynamic wallpaper app has to be told to get out of the way first.
    control_cmd: Option<ControlCmd>,
}

/// What MacDock can ask a running dynamic-wallpaper app to do. Sent through the same thread the
/// wallpaper switches use, so the UI never waits on a process launch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlCmd {
    Stop,
    Play,
}

static APPLY_TX: OnceLock<Sender<ApplyTask>> = OnceLock::new();
/// Whether the host was told to stop: a slideshow that switches every few minutes shouldn't launch
/// it again for every picture.
static HOST_STOPPED: AtomicBool = AtomicBool::new(false);

/// The wallpaper thread, started the first time something has to be put on the desktop.
fn apply_sender() -> &'static Sender<ApplyTask> {
    APPLY_TX.get_or_init(|| {
        let (tx, rx) = channel();
        // if the thread cannot start, the tasks simply go nowhere and the desktop keeps its wallpaper
        let _ = std::thread::Builder::new()
            .name("macdock-wallpaper".into())
            .spawn(move || apply_worker(rx));
        tx
    })
}

fn queue_apply(source: &str, entry: &str, force_override: bool, control_cmd: Option<ControlCmd>) {
    let _ = apply_sender().send(ApplyTask {
        source: source.to_string(),
        entry: entry.to_string(),
        force_override,
        control_cmd,
    });
}

/// Tell the dynamic wallpaper app covering the desktop to stop (MacDock's pictures take over) or to
/// play again (the desktop goes back to it). Runs on the wallpaper thread.
pub fn control_wallpaper_engine(cmd: ControlCmd) {
    queue_apply("", "", false, Some(cmd));
}

fn apply_worker(rx: Receiver<ApplyTask>) {
    // the picture a dynamic wallpaper app kept off the desktop, retried when that app quits
    let mut retry: Option<ApplyTask> = None;
    loop {
        let task = match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(task) => {
                // a new request replaces the picture that was waiting for the host to quit
                retry = None;
                Some(task)
            }
            Err(RecvTimeoutError::Timeout) => retry.take(),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let Some(mut task) = task else { continue };
        // a burst of "next" clicks collapses into the newest request: the older ones never run
        while let Ok(newer) = rx.try_recv() {
            task = newer;
        }
        if let Outcome::Blocked = run_task(&task) {
            retry = Some(task);
        }
    }
}

enum Outcome {
    /// The picture is on the desktop.
    Applied,
    /// A dynamic wallpaper app covers the desktop and Force override is off.
    Blocked,
    /// Nothing to do: a missing picture, or a host that was only told to stop or play.
    Skipped,
}

fn run_task(task: &ApplyTask) -> Outcome {
    if let Some(cmd) = task.control_cmd {
        control_host(cmd);
        if task.entry.is_empty() {
            return Outcome::Skipped;
        }
    } else if !task.force_override && HOST_STOPPED.load(Ordering::Relaxed) {
        // Force override no longer applies while the host is still stopped: hand the desktop back
        control_host(ControlCmd::Play);
    }
    if detect_live_wallpaper().is_some() && !task.force_override {
        return Outcome::Blocked;
    }
    if task.source.is_empty() || task.entry.is_empty() {
        return Outcome::Skipped;
    }
    let Some(path) = materialize(&task.source, &task.entry) else {
        return Outcome::Skipped;
    };
    set_desktop_wallpaper(&path);
    Outcome::Applied
}

fn set_desktop_wallpaper(path: &str) {
    let mut wide = crate::shell::wide(path);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_mut_ptr().cast()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        );
    }
}

/// Wallpaper Engine takes `-control stop|play`; the other hosts are left alone because nothing about
/// their command lines is known here.
fn control_host(cmd: ControlCmd) {
    let Some((name, pid)) = live_host() else {
        HOST_STOPPED.store(false, Ordering::Relaxed);
        return;
    };
    if name != "Wallpaper Engine" {
        return;
    }
    let stopped = HOST_STOPPED.swap(cmd == ControlCmd::Stop, Ordering::Relaxed);
    // stop once, and only hand the desktop back when it was taken
    if (cmd == ControlCmd::Stop) == stopped {
        return;
    }
    let Some(exe) = crate::shell::exe_name(pid) else {
        return;
    };
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    let arg = if cmd == ControlCmd::Stop { "stop" } else { "play" };
    let _ = Command::new(exe)
        .args(["-control", arg])
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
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

/// The pictures the slideshow actually rotates: everything in the source, or the checked ones.
pub fn selected_entries(cfg: &Config) -> Vec<String> {
    let all = list_entries(&cfg.wallpaper_source);
    if !cfg.wallpaper_custom_selection {
        return all;
    }
    all.into_iter()
        .filter(|entry| cfg.wallpaper_selected.iter().any(|s| s == entry))
        .collect()
}

/// True when `entry` is in the slideshow: everything while the custom flag is off, only the
/// checked pictures while it is on. Settings draws its checkboxes from here and the slideshow
/// builds its list from here, so the two can never disagree.
pub fn is_entry_selected(cfg: &Config, entry: &str) -> bool {
    !cfg.wallpaper_custom_selection || cfg.wallpaper_selected.iter().any(|s| s == entry)
}

/// Every picture in the source is in the slideshow again (the list is redundant while the flag is off).
pub fn apply_select_all(cfg: &mut Config) {
    cfg.wallpaper_custom_selection = false;
    cfg.wallpaper_selected.clear();
}

/// Nothing is in the slideshow: the list is empty and the flag is on, which is what "custom" means
/// anyway, so no separate "none" state is needed.
pub fn apply_clear(cfg: &mut Config) {
    cfg.wallpaper_custom_selection = true;
    cfg.wallpaper_selected.clear();
}

/// Flip one picture. The first click while "all" is on records every other picture instead of
/// emptying the list, so turning one off starts from "everything except this one". The pictures come
/// from the caller: Settings keeps them cached, and a click must not scan the folder or parse the
/// ZIP a second time.
pub fn apply_toggle_with(cfg: &mut Config, entry: &str, all: &[String]) {
    if !cfg.wallpaper_custom_selection {
        cfg.wallpaper_selected = all.iter().filter(|s| s.as_str() != entry).cloned().collect();
        cfg.wallpaper_custom_selection = true;
        return;
    }
    if cfg.wallpaper_selected.iter().any(|s| s == entry) {
        cfg.wallpaper_selected.retain(|s| s != entry);
    } else {
        cfg.wallpaper_selected.push(entry.to_string());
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

fn materialize(source: &str, entry: &str) -> Option<String> {
    let path = std::path::Path::new(source);
    if path.is_dir() {
        return std::path::Path::new(entry).is_file().then(|| entry.to_string());
    }
    if !path.is_file() || !source.to_ascii_lowercase().ends_with(".zip") {
        return None;
    }
    let zip_entries = parse_zip_entries(source)?;
    let zip_entry = zip_entries.iter().find(|z| z.name == entry)?;
    let ext = entry.rsplit('.').next().unwrap_or("jpg").to_ascii_lowercase();
    let local = std::env::var("LOCALAPPDATA").ok()?;
    let cache = format!("{local}\\MacDock\\wallpaper_cache");
    std::fs::create_dir_all(&cache).ok()?;
    let output = format!("{cache}\\current.{ext}");
    match zip_entry.method {
        0 => {
            let data = std::fs::read(source).ok()?;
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
                .args(["-xf", source, "-C", &tmp, entry])
                .creation_flags(CREATE_NO_WINDOW.0)
                .status()
                .ok()?;
            if !status.success() {
                return None;
            }
            let extracted = std::path::Path::new(&tmp).join(entry);
            std::fs::rename(&extracted, &output).ok().or_else(|| {
                std::fs::copy(&extracted, &output).ok().map(|_| ())
            })?;
            let _ = std::fs::remove_dir_all(&tmp);
            std::path::Path::new(&output).is_file().then_some(output)
        }
        _ => None,
    }
}

pub fn detect_live_wallpaper() -> Option<&'static str> {
    live_host().map(|(name, _)| name)
}

/// The dynamic wallpaper app covering the desktop, with the process it runs in (so the wallpaper
/// thread can ask that process to stop or play).
fn live_host() -> Option<(&'static str, u32)> {
    type State = Option<(&'static str, u32)>;

    unsafe extern "system" fn collect_child(child: HWND, found: LPARAM) -> BOOL {
        let state = &mut *(found.0 as *mut State);
        if state.is_some() {
            return false.into();
        }
        let pid = crate::shell::window_pid(child);
        if let Some(name) = crate::shell::exe_name(pid) {
            if let Some(host) = live_name(&name) {
                *state = Some((host, pid));
            }
        }
        // keep enumerating until one host matches, then stop (true = continue, false = stop)
        BOOL::from(state.is_none())
    }

    unsafe extern "system" fn collect_top(hwnd: HWND, found: LPARAM) -> BOOL {
        let state = &mut *(found.0 as *mut State);
        if state.is_some() {
            return false.into();
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls) as usize;
        let class = String::from_utf16_lossy(&cls[..n]);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
        if class == "Progman" || class == "WorkerW" {
            let mut inner: State = None;
            let _ = EnumChildWindows(hwnd, Some(collect_child), LPARAM(&mut inner as *mut State as isize));
            if inner.is_some() {
                *state = inner;
                return false.into();
            }
        }
        let pid = crate::shell::window_pid(hwnd);
        if let Some(name) = crate::shell::exe_name(pid) {
            if let Some(host) = live_name(&name) {
                *state = Some((host, pid));
            }
        }
        BOOL::from(state.is_none())
    }

    let mut found: State = None;
    unsafe {
        let _ = EnumWindows(Some(collect_top), LPARAM(&mut found as *mut State as isize));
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

// ---------------------------------------------------------------------------------- thumbnails

/// The 160×90 pictures the wallpaper grid shows: one worker thread decodes only the entries the grid can see,
/// the cells keep the last 48 (2.6 MB), and everything is dropped when the Settings window closes. A ZIP's
/// stored entries are decoded straight from the archive's memory; deflated ones are unpacked a visible page at
/// a time and their shrunk pictures kept in `%LOCALAPPDATA%\MacDock\wallpaper_cache\thumbs\`, so flipping back
/// through a pack never unpacks the same picture twice.
pub mod thumbs {
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::hash::{Hash, Hasher};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::mpsc::{channel, Receiver, Sender};

    use tiny_skia::{IntSize, Pixmap};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

    /// Thumbnail size: 16:9, the shape of a card (144 × 81 × 4 B = 46 KB each).
    pub const W: u32 = 144;
    pub const H: u32 = 81;
    /// Thumbnails kept decoded at once: 48 × 46 KB = 2.2 MB.
    const CAP: usize = 48;

    /// A wallpaper entry's thumbnail key: changing the source folder invalidates every picture in it.
    pub fn key(source: &str, entry: &str) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut h);
        entry.hash(&mut h);
        h.finish()
    }

    struct Job {
        hwnd: isize,
        source: String,
        items: Vec<(u64, String)>,
    }

    enum Msg {
        Thumb { key: u64, px: Vec<u8> },
        BatchDone,
    }

    fn cache_dir() -> Option<PathBuf> {
        let mut dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        dir.push("MacDock");
        dir.push("wallpaper_cache");
        dir.push("thumbs");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    }

    fn thumb_file(dir: &Path, key: u64) -> PathBuf {
        dir.join(format!("{key:016x}.rgba"))
    }

    fn read_thumb(dir: &Path, key: u64) -> Option<Pixmap> {
        let raw = std::fs::read(thumb_file(dir, key)).ok()?;
        let w = u32::from_le_bytes(raw.get(0..4)?.try_into().ok()?);
        let h = u32::from_le_bytes(raw.get(4..8)?.try_into().ok()?);
        if w != W || h != H {
            return None;
        }
        Pixmap::from_vec(raw[8..].to_vec(), IntSize::from_wh(w, h)?)
    }

    fn write_thumb(dir: &Path, key: u64, pm: &Pixmap) {
        let mut raw = Vec::with_capacity(8 + pm.data().len());
        raw.extend_from_slice(&W.to_le_bytes());
        raw.extend_from_slice(&H.to_le_bytes());
        raw.extend_from_slice(pm.data());
        let _ = std::fs::write(thumb_file(dir, key), raw);
    }

    /// The bytes of a stored (uncompressed) ZIP entry, read out of the archive in memory.
    fn stored_bytes<'a>(data: &'a [u8], entry: &super::ZipEntry) -> Option<&'a [u8]> {
        let local = entry.local_offset as usize;
        if !data.get(local..local + 30)?.starts_with(&0x04034b50u32.to_le_bytes()) {
            return None;
        }
        let name_len = super::read_u16(data, local + 26)? as usize;
        let extra_len = super::read_u16(data, local + 28)? as usize;
        let start = local.checked_add(30)?.checked_add(name_len)?.checked_add(extra_len)?;
        let end = start.checked_add(entry.compressed_size as usize)?;
        data.get(start..end)
    }

    fn unpack(zip: &str, entries: &[String]) -> Option<PathBuf> {
        let dir = std::env::temp_dir().join(format!("macdock-thumbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut args: Vec<String> = vec!["-xf".to_string(), zip.to_string(), "-C".to_string(), dir.to_string_lossy().into_owned()];
        args.extend(entries.iter().cloned());
        let ok = super::Command::new("tar.exe").args(&args).creation_flags(CREATE_NO_WINDOW.0).status().ok()?.success();
        if ok { Some(dir) } else { let _ = std::fs::remove_dir_all(&dir); None }
    }

    fn worker(rx: Receiver<Job>, tx: Sender<Msg>) {
        use std::time::{Duration, Instant};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let cache = cache_dir();
        // the UI is asked to redraw at most once every 80 ms: a page of nine pictures decodes in a
        // burst and posting one message per picture would flood the window with paints
        let mut last_notice = Instant::now() - Duration::from_millis(80);
        while let Ok(job) = rx.recv() {
            let dir_source = Path::new(&job.source).is_dir();
            let zip = if dir_source { None } else { super::parse_zip_entries(&job.source) };
            let data = zip.is_some().then(|| std::fs::read(&job.source).ok()).flatten();
            // one tar call for the deflated pictures of this batch that have no shrunk copy yet
            let mut unpacked = None;
            if let (Some(entries), Some(cache)) = (zip.as_ref(), cache.as_ref()) {
                let missing: Vec<String> = job
                    .items
                    .iter()
                    .filter(|(key, name)| {
                        entries.iter().any(|e| &e.name == name && e.method != 0) && read_thumb(cache, *key).is_none()
                    })
                    .map(|(_, name)| name.clone())
                    .collect();
                if !missing.is_empty() {
                    unpacked = unpack(&job.source, &missing);
                }
            }
            for (key, name) in &job.items {
                let pm = if dir_source {
                    crate::gfx::image_file_sized(name, W, H)
                } else if let Some(entry) = zip.as_ref().and_then(|z| z.iter().find(|z| &z.name == name)) {
                    if entry.method == 0 {
                        data.as_deref().and_then(|d| stored_bytes(d, entry)).and_then(|b| crate::gfx::image_bytes_sized(b, W, H))
                    } else {
                        let cached = cache.as_ref().and_then(|c| read_thumb(c, *key));
                        match cached {
                            Some(pm) => Some(pm),
                            None => unpacked
                                .as_ref()
                                .and_then(|dir| dir.join(name).to_str().map(str::to_string))
                                .and_then(|path| crate::gfx::image_file_sized(&path, W, H))
                                .map(|pm| {
                                    if let Some(cache) = cache.as_ref() {
                                        write_thumb(cache, *key, &pm);
                                    }
                                    pm
                                }),
                        }
                    }
                } else {
                    None
                };
                if let Some(pm) = pm {
                    if tx.send(Msg::Thumb { key: *key, px: pm.data().to_vec() }).is_err() {
                        return;
                    }
                }
            }
            if let Some(dir) = unpacked {
                let _ = std::fs::remove_dir_all(dir);
            }
            if !job.items.is_empty() {
                let wait = Duration::from_millis(80).saturating_sub(last_notice.elapsed());
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
                last_notice = Instant::now();
                unsafe {
                    let _ = PostMessageW(windows::Win32::Foundation::HWND(job.hwnd as *mut std::ffi::c_void), crate::flyout::WM_FLY_DATA, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
                }
            }
            let _ = tx.send(Msg::BatchDone);
        }
    }

    /// The grid's thumbnails: decoded pictures (least recently shown first to go) and the queue of what to
    /// decode next. One worker thread; dropping the cache ends it.
    pub struct Cache {
        hwnd: isize,
        tx: Sender<Job>,
        rx: Receiver<Msg>,
        mem: HashMap<u64, Rc<Pixmap>>,
        order: VecDeque<u64>,
        asked: HashSet<u64>,
        pending: Vec<(u64, String)>,
        pending_source: String,
        busy: bool,
    }

    impl Cache {
        pub fn new() -> Cache {
            let (tx, jobs) = channel();
            let (done, rx) = channel();
            std::thread::spawn(move || worker(jobs, done));
            Cache {
                hwnd: 0,
                tx,
                rx,
                mem: HashMap::new(),
                order: VecDeque::new(),
                asked: HashSet::new(),
                pending: Vec::new(),
                pending_source: String::new(),
                busy: false,
            }
        }

        /// Workers post WM_FLY_DATA to this window.
        pub fn set_hwnd(&mut self, hwnd: isize) {
            self.hwnd = hwnd;
        }

        /// A decoded thumbnail, freshening its place in the cache.
        pub fn get(&mut self, key: u64) -> Option<Rc<Pixmap>> {
            let pm = self.mem.get(&key)?.clone();
            if let Some(i) = self.order.iter().position(|k| *k == key) {
                self.order.remove(i);
            }
            self.order.push_back(key);
            Some(pm)
        }

        /// Whether this picture is already decoded (no request, no freshening).
        pub fn contains(&self, key: u64) -> bool {
            self.mem.contains_key(&key)
        }

        /// Ask for the thumbnails of `items` (the cards the grid can see) that are not decoded yet.
        pub fn want(&mut self, source: &str, items: &[(u64, String)]) {
            let mut fresh = Vec::new();
            for (key, name) in items {
                if self.mem.contains_key(key) || self.asked.contains(key) {
                    continue;
                }
                fresh.push((*key, name.clone()));
            }
            if fresh.is_empty() {
                return;
            }
            if self.busy {
                // a batch of pictures is on its way: ask for these next, for the same folder
                if self.pending_source != source {
                    self.pending.clear();
                }
                self.pending_source = source.to_string();
                self.pending.extend(fresh);
                return;
            }
            self.send(source, fresh);
        }

        fn send(&mut self, source: &str, items: Vec<(u64, String)>) {
            for (key, _) in &items {
                self.asked.insert(*key);
            }
            let job = Job { hwnd: self.hwnd, source: source.to_string(), items };
            if self.tx.send(job).is_ok() {
                self.busy = true;
            }
        }

        /// Pick up whatever the worker finished; the dock repaints when this is true.
        pub fn poll(&mut self) -> bool {
            let mut got = false;
            while let Ok(msg) = self.rx.try_recv() {
                match msg {
                    Msg::Thumb { key, px } => {
                        let Some(size) = tiny_skia::IntSize::from_wh(W, H) else { continue };
                        let Some(pm) = tiny_skia::Pixmap::from_vec(px, size) else { continue };
                        self.mem.insert(key, Rc::new(pm));
                        self.order.push_back(key);
                        while self.order.len() > CAP {
                            if let Some(old) = self.order.pop_front() {
                                self.mem.remove(&old);
                                self.asked.remove(&old);
                            }
                        }
                        got = true;
                    }
                    Msg::BatchDone => {
                        self.busy = false;
                        if !self.pending.is_empty() {
                            let source = std::mem::take(&mut self.pending_source);
                            let items = std::mem::take(&mut self.pending);
                            self.send(&source, items);
                        }
                    }
                }
            }
            got
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A thumbnail is exactly screen-shaped whatever shape the picture is, from a file and from memory.
        #[test]
        fn thumbnails_are_screen_shaped() {
            let (w, h) = (320u32, 200u32);
            let mut px = vec![0u8; (w * h * 4) as usize];
            for (i, p) in px.chunks_mut(4).enumerate() {
                p.copy_from_slice(&[(i % 251) as u8, ((i * 7) % 251) as u8, ((i * 13) % 251) as u8, 255]);
            }
            let path = format!(r"{}\target\thumbs_test.png", env!("CARGO_MANIFEST_DIR"));
            assert!(crate::gfx::save_png(&path, w, h, &px));
            let file = crate::gfx::image_file_sized(&path, W, H).expect("decode a file");
            let bytes = std::fs::read(&path).expect("read back");
            let mem = crate::gfx::image_bytes_sized(&bytes, W, H).expect("decode memory");
            let _ = std::fs::remove_file(&path);
            assert_eq!((file.width(), file.height()), (W, H));
            assert_eq!((mem.width(), mem.height()), (W, H));
            assert_eq!(file.data(), mem.data());
        }

        /// The key follows the source: the same name in another folder is another picture.
        #[test]
        fn keys_differ_by_source() {
            assert_eq!(key(r"C:\a", "x.png"), key(r"C:\a", "x.png"));
            assert_ne!(key(r"C:\a", "x.png"), key(r"C:\b", "x.png"));
            assert_ne!(key(r"C:\a", "x.png"), key(r"C:\a", "y.png"));
        }
    }
}

thread_local! {
    /// The settings grid's pictures, on the thread that draws it: one worker thread, at most 48
    /// decoded thumbnails, all of it dropped when the window closes (dropping the sender also ends
    /// the worker, so a closed Settings leaves nothing behind).
    static THUMBS: std::cell::RefCell<Option<thumbs::Cache>> = const { std::cell::RefCell::new(None) };
}

fn with_thumbs<R>(f: impl FnOnce(&mut thumbs::Cache) -> R) -> R {
    THUMBS.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = Some(thumbs::Cache::new());
        }
        f(slot.borrow_mut().as_mut().expect("the cache was just created"))
    })
}

/// The window the worker pokes with `WM_FLY_DATA` when a picture is ready.
pub fn thumb_sink(hwnd: isize) {
    with_thumbs(|c| c.set_hwnd(hwnd));
}

/// A 144 × 81 preview of `entry`, decoded on the background worker (one at a time, LRU 48).
/// `None` means "not decoded yet": the first call queues the work and the worker wakes the
/// settings window when it lands, so a later repaint finds it here.
pub fn thumbnail(source: &str, entry: &str) -> Option<tiny_skia::Pixmap> {
    let key = thumbs::key(source, entry);
    with_thumbs(|c| {
        c.poll();
        if !c.contains(key) {
            c.want(source, &[(key, entry.to_string())]);
            return None;
        }
        let pm = c.get(key)?;
        let size = tiny_skia::IntSize::from_wh(pm.width(), pm.height())?;
        tiny_skia::Pixmap::from_vec(pm.data().to_vec(), size)
    })
}

/// Drain what the worker finished since the last call; true when at least one picture landed (the
/// settings page then repaints and finds it through [`thumbnail`]).
pub fn thumbnail_pump() -> bool {
    with_thumbs(|c| c.poll())
}

/// The settings window closed: drop every decoded picture and stop the worker.
pub fn clear_thumb_cache() {
    THUMBS.with(|slot| {
        slot.borrow_mut().take();
    });
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn config_with(source: &str) -> Config {
        let mut c = Config::default();
        c.wallpaper_source = source.to_string();
        c
    }

    /// The three operations on the "all / custom" flag, and the invariant that the grid and the
    /// slideshow read the same state out of it.
    #[test]
    fn custom_selection_round_trips() {
        let dir = std::env::temp_dir().join(format!("macdock-selection-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("make the folder");
        for name in ["a.png", "b.png", "c.png"] {
            std::fs::write(dir.join(name), b"x").expect("write a picture");
        }
        let source = dir.to_string_lossy().into_owned();
        let full = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let mut c = config_with(&source);
        assert_eq!(selected_entries(&c).len(), 3, "everything by default");
        assert!(is_entry_selected(&c, &full("b.png")));

        // one card off: the first click records every other picture
        let all = list_entries(&c.wallpaper_source);
        apply_toggle_with(&mut c, &full("b.png"), &all);
        assert!(c.wallpaper_custom_selection);
        assert_eq!(c.wallpaper_selected.len(), 2);
        assert!(!is_entry_selected(&c, &full("b.png")));
        assert!(is_entry_selected(&c, &full("a.png")));
        assert_eq!(selected_entries(&c).len(), 2);

        // a second click on the same card puts it back, still as an explicit list
        apply_toggle_with(&mut c, &full("b.png"), &all);
        assert_eq!(c.wallpaper_selected.len(), 3);
        assert!(is_entry_selected(&c, &full("b.png")));

        // none, then everything again
        apply_clear(&mut c);
        assert!(c.wallpaper_custom_selection);
        assert!(c.wallpaper_selected.is_empty());
        assert!(selected_entries(&c).is_empty());
        assert!(!is_entry_selected(&c, &full("a.png")));
        apply_select_all(&mut c);
        assert!(!c.wallpaper_custom_selection);
        assert!(c.wallpaper_selected.is_empty());
        assert_eq!(selected_entries(&c), vec![full("a.png"), full("b.png"), full("c.png")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
