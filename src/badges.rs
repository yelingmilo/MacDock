//! Red unread badges for dock icons (port of Badges.cs) and Notification Center toast reader.
//! Windows keeps app badges inside its taskbar (not readable while it is hidden), so the count comes
//! from two places apps do expose: a "(N) " prefix in a window title (WhatsApp Web, Gmail, many chat
//! apps) and toasts still waiting in the Action Center that arrived after the app was last in front.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

use windows::core::{s, w};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// "(12) Inbox" → 12; "(99+) Chats" → 99.
pub fn from_title(title: &str) -> u32 {
    let Some(rest) = title.strip_prefix('(') else { return 0 };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 4 {
        return 0;
    }
    let after = &rest[digits.len()..];
    let after = after.strip_prefix('+').unwrap_or(after);
    if !after.starts_with(") ") && !after.starts_with(")\t") {
        return 0;
    }
    digits.parse().unwrap_or(0)
}

// ---------- Action Center toasts (%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db)

type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
type Busy = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type Prepare = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void) -> c_int;
type Finalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type ColText = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type ColBlob = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_void;
type ColBytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type ColI64 = unsafe extern "C" fn(*mut c_void, c_int) -> i64;

/// App id (AUMID) and arrival time (FILETIME UTC) of every toast in the Action Center.
/// winsqlite3.dll ships with Windows; loaded at run time so the build needs no import library.
pub fn toasts() -> Vec<(String, i64)> {
    let mut list = Vec::new();
    let db_path = format!("{}\\Microsoft\\Windows\\Notifications\\wpndatabase.db", std::env::var("LOCALAPPDATA").unwrap_or_default());
    if !std::path::Path::new(&db_path).exists() {
        return list;
    }
    unsafe {
        let Ok(lib) = LoadLibraryW(w!("winsqlite3.dll")) else { return list };
        macro_rules! f {
            ($name:expr, $t:ty) => {
                match GetProcAddress(lib, $name) {
                    Some(p) => std::mem::transmute::<_, $t>(p),
                    None => return list,
                }
            };
        }
        let open: Open = f!(s!("sqlite3_open_v2"), Open);
        let close: Close = f!(s!("sqlite3_close"), Close);
        let busy: Busy = f!(s!("sqlite3_busy_timeout"), Busy);
        let prepare: Prepare = f!(s!("sqlite3_prepare_v2"), Prepare);
        let step: Step = f!(s!("sqlite3_step"), Step);
        let finalize: Finalize = f!(s!("sqlite3_finalize"), Finalize);
        let col_text: ColText = f!(s!("sqlite3_column_text"), ColText);
        let col_i64: ColI64 = f!(s!("sqlite3_column_int64"), ColI64);

        let Ok(path) = CString::new(db_path) else { return list };
        let mut db = std::ptr::null_mut();
        if open(path.as_ptr(), &mut db, 1 /* READONLY */, std::ptr::null()) != 0 {
            if !db.is_null() {
                close(db);
            }
            return list;
        }
        busy(db, 200);
        let sql = CString::new("select h.PrimaryId, n.ArrivalTime from Notification n join NotificationHandler h on h.RecordId = n.HandlerId where n.Type = 'toast'").unwrap();
        let mut st = std::ptr::null_mut();
        if prepare(db, sql.as_ptr(), -1, &mut st, std::ptr::null_mut()) == 0 {
            while step(st) == 100 {
                let t = col_text(st, 0);
                if !t.is_null() {
                    list.push((CStr::from_ptr(t).to_string_lossy().into_owned(), col_i64(st, 1)));
                }
            }
            finalize(st);
        }
        close(db);
    }
    list
}

// ---------- Rich Notification Center items (WeChat, system, desktop & UWP apps)

#[derive(Clone, Debug)]
pub struct ToastItem {
    pub id: i64,
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub arrival_ft: i64,
}

#[derive(Default)]
struct Dismissed {
    clear_before_ft: i64,
    ids: Vec<i64>,
}

fn dismissed_path() -> String {
    format!("{}\\notif_dismissed.json", crate::config::dir())
}

fn load_dismissed() -> Dismissed {
    let Ok(raw) = std::fs::read_to_string(dismissed_path()) else {
        return Dismissed::default();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) else {
        return Dismissed::default();
    };
    let clear_before_ft = v.get("clear_before_ft").and_then(|x| x.as_i64()).unwrap_or(0);
    let ids = v
        .get("ids")
        .and_then(|x| x.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    Dismissed { clear_before_ft, ids }
}

fn save_dismissed(d: &Dismissed) {
    let _ = std::fs::create_dir_all(crate::config::dir());
    let mut m = serde_json::Map::new();
    m.insert("clear_before_ft".into(), serde_json::Value::from(d.clear_before_ft));
    m.insert(
        "ids".into(),
        serde_json::Value::Array(d.ids.iter().copied().map(serde_json::Value::from).collect()),
    );
    if let Ok(j) = serde_json::to_string(&serde_json::Value::Object(m)) {
        let _ = std::fs::write(dismissed_path(), j);
    }
}

pub fn dismiss_one(id: i64) {
    let mut d = load_dismissed();
    if !d.ids.contains(&id) {
        d.ids.push(id);
        if d.ids.len() > 256 {
            let drain = d.ids.len() - 256;
            d.ids.drain(..drain);
        }
        save_dismissed(&d);
    }
}

pub fn clear_all_notifications() {
    let mut d = load_dismissed();
    d.clear_before_ft = now_filetime();
    d.ids.clear();
    save_dismissed(&d);
}

/// Maps a Windows AUMID or executable path to a clean human-readable app name.
pub fn friendly_app_name(aumid: &str) -> String {
    let low = aumid.to_lowercase();
    if low.contains("wechat") || low.contains("weixin") {
        return if crate::i18n::is_zh() { "微信".into() } else { "WeChat".into() };
    }
    if low.contains("tencent.qq") || low.ends_with("qq.exe") || low.contains("\\qq\\") {
        return "QQ".into();
    }
    if low.contains("feishu") || low.contains("lark") {
        return if crate::i18n::is_zh() { "飞书".into() } else { "Feishu".into() };
    }
    if low.contains("dingtalk") {
        return if crate::i18n::is_zh() { "钉钉".into() } else { "DingTalk".into() };
    }
    if low.contains("telegram") {
        return "Telegram".into();
    }
    if low.contains("discord") {
        return "Discord".into();
    }
    if low.contains("slack") {
        return "Slack".into();
    }
    if low.contains("whatsapp") {
        return "WhatsApp".into();
    }
    if low.contains("teams") {
        return "Teams".into();
    }
    if low.contains("outlook") || low.contains("windowscommunicationsapps") {
        return "Mail".into();
    }
    if low.contains("chrome") {
        return "Chrome".into();
    }
    if low.contains("msedge") || low.contains("edge") {
        return "Edge".into();
    }
    if low.contains("windows.systemtoast") || low.contains("windows.shell") || low.contains("securityhealth") || low.contains("explorer") {
        return if crate::i18n::is_zh() { "系统通知".into() } else { "System".into() };
    }
    // Strip path / UWP package suffix
    let tail = aumid.rsplit(['\\', '/', '!']).next().unwrap_or(aumid);
    let tail = tail.strip_suffix(".exe").or_else(|| tail.strip_suffix(".EXE")).unwrap_or(tail);
    let tail = tail.split('_').next().unwrap_or(tail);
    let clean = tail.rsplit('.').next().unwrap_or(tail).trim();
    if clean.is_empty() {
        if crate::i18n::is_zh() { "通知".into() } else { "App".into() }
    } else {
        clean.to_string()
    }
}

fn unescape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[..semi];
            match ent {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    if let Ok(v) = u32::from_str_radix(&ent[2..], 16) {
                        if let Some(ch) = char::from_u32(v) {
                            out.push(ch);
                        }
                    }
                }
                _ if ent.starts_with('#') => {
                    if let Ok(v) = ent[1..].parse::<u32>() {
                        if let Some(ch) = char::from_u32(v) {
                            out.push(ch);
                        }
                    }
                }
                _ => {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
            }
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Extracts `(title, body)` from a Windows Toast XML payload without an XML crate.
pub fn parse_toast_xml(xml: &str) -> (String, String) {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = xml;
    while let Some(open) = cur.find("<text") {
        let after = &cur[open + 5..];
        // Make sure `<text` is a tag name (`<text>` or `<text ...>`), not `<textbox>`
        if let Some(first) = after.chars().next() {
            if first != '>' && !first.is_ascii_whitespace() && first != '/' {
                cur = after;
                continue;
            }
        }
        let Some(gt) = after.find('>') else { break };
        if gt > 0 && after.as_bytes()[gt - 1] == b'/' {
            cur = &after[gt + 1..];
            continue;
        }
        let content_start = &after[gt + 1..];
        let Some(close) = content_start.find("</text>") else { break };
        let raw = &content_start[..close];
        let text = unescape_xml(raw).trim().replace(['\r', '\n'], " ");
        if !text.is_empty() {
            parts.push(text);
            if parts.len() >= 4 {
                break;
            }
        }
        cur = &content_start[close + 7..];
    }
    match parts.len() {
        0 => (String::new(), String::new()),
        1 => (parts.remove(0), String::new()),
        _ => {
            let title = parts.remove(0);
            let body = parts.join(" · ");
            (title, body)
        }
    }
}

/// Reads recent Action Center toasts (excluding locally dismissed / cleared items), newest first.
pub fn notifications(limit: usize) -> Vec<ToastItem> {
    let mut list = Vec::new();
    let db_path = format!("{}\\Microsoft\\Windows\\Notifications\\wpndatabase.db", std::env::var("LOCALAPPDATA").unwrap_or_default());
    if !std::path::Path::new(&db_path).exists() {
        return list;
    }
    let dismissed = load_dismissed();
    unsafe {
        let Ok(lib) = LoadLibraryW(w!("winsqlite3.dll")) else { return list };
        macro_rules! f {
            ($name:expr, $t:ty) => {
                match GetProcAddress(lib, $name) {
                    Some(p) => std::mem::transmute::<_, $t>(p),
                    None => return list,
                }
            };
        }
        let open: Open = f!(s!("sqlite3_open_v2"), Open);
        let close: Close = f!(s!("sqlite3_close"), Close);
        let busy: Busy = f!(s!("sqlite3_busy_timeout"), Busy);
        let prepare: Prepare = f!(s!("sqlite3_prepare_v2"), Prepare);
        let step: Step = f!(s!("sqlite3_step"), Step);
        let finalize: Finalize = f!(s!("sqlite3_finalize"), Finalize);
        let col_text: ColText = f!(s!("sqlite3_column_text"), ColText);
        let col_blob: ColBlob = f!(s!("sqlite3_column_blob"), ColBlob);
        let col_bytes: ColBytes = f!(s!("sqlite3_column_bytes"), ColBytes);
        let col_i64: ColI64 = f!(s!("sqlite3_column_int64"), ColI64);

        let Ok(path) = CString::new(db_path) else { return list };
        let mut db = std::ptr::null_mut();
        if open(path.as_ptr(), &mut db, 1 /* READONLY */, std::ptr::null()) != 0 {
            if !db.is_null() {
                close(db);
            }
            return list;
        }
        busy(db, 200);
        let sql_str = format!(
            "select n.Id, h.PrimaryId, n.Payload, n.ArrivalTime \
             from Notification n join NotificationHandler h on h.RecordId = n.HandlerId \
             where n.Type = 'toast' order by n.ArrivalTime desc limit {}",
            (limit * 3).clamp(24, 120)
        );
        let Ok(sql) = CString::new(sql_str) else {
            close(db);
            return list;
        };
        let mut st = std::ptr::null_mut();
        if prepare(db, sql.as_ptr(), -1, &mut st, std::ptr::null_mut()) == 0 {
            while step(st) == 100 {
                let id = col_i64(st, 0);
                let arrival_ft = col_i64(st, 3);
                if arrival_ft <= dismissed.clear_before_ft || dismissed.ids.contains(&id) {
                    continue;
                }
                let t = col_text(st, 1);
                if t.is_null() {
                    continue;
                }
                let app_id = CStr::from_ptr(t).to_string_lossy().into_owned();
                let ptr = col_blob(st, 2);
                let len = col_bytes(st, 2).max(0) as usize;
                let xml = if !ptr.is_null() && len > 0 {
                    let bytes = std::slice::from_raw_parts(ptr as *const u8, len);
                    String::from_utf8_lossy(bytes).into_owned()
                } else {
                    String::new()
                };
                let (mut title, body) = parse_toast_xml(&xml);
                let app_name = friendly_app_name(&app_id);
                if title.is_empty() && body.is_empty() {
                    title = if crate::i18n::is_zh() { "新消息通知".into() } else { "New notification".into() };
                }
                list.push(ToastItem { id, app_id, app_name, title, body, arrival_ft });
                if list.len() >= limit {
                    break;
                }
            }
            finalize(st);
        }
        close(db);
    }
    list
}

pub fn unread_notifications() -> usize {
    notifications(20).len()
}

pub fn format_relative_time(arrival_ft: i64) -> String {
    let now = now_filetime();
    let secs = ((now - arrival_ft) / 10_000_000).max(0);
    if crate::i18n::is_zh() {
        if secs < 60 {
            "刚刚".into()
        } else if secs < 3600 {
            format!("{}分钟前", secs / 60)
        } else if secs < 86400 {
            format!("{}小时前", secs / 3600)
        } else {
            format!("{}天前", secs / 86400)
        }
    } else if secs < 60 {
        "now".into()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

// ---------- when each app was last looked at, so toasts already seen don't keep a badge up

pub struct Seen {
    map: HashMap<String, i64>, // lower-case AUMID → FILETIME
    baseline: i64,             // first run: toasts from before MacDock knew about them don't count
}

fn seen_path() -> String {
    format!("{}\\seen.json", crate::config::dir())
}

pub fn now_filetime() -> i64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    (unix / 100) as i64 + 116_444_736_000_000_000
}

impl Seen {
    pub fn load() -> Seen {
        let mut map: HashMap<String, i64> = std::fs::read_to_string(seen_path())
            .ok()
            .and_then(|s| serde_json::from_str::<HashMap<String, i64>>(s.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k.to_lowercase(), v))
            .collect();
        let baseline = match map.get("*") {
            Some(&b) => b,
            None => {
                let b = now_filetime();
                map.insert("*".into(), b);
                b
            }
        };
        let s = Seen { map, baseline };
        s.save();
        s
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(crate::config::dir());
        if let Ok(j) = serde_json::to_string(&self.map) {
            let _ = std::fs::write(seen_path(), j);
        }
    }

    pub fn at(&self, app: &str) -> i64 {
        self.map.get(&app.to_lowercase()).copied().unwrap_or(self.baseline)
    }

    pub fn mark(&mut self, app: &str) {
        self.map.insert(app.to_lowercase(), now_filetime());
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wechat_toast_xml() {
        let xml = r#"<toast><visual><binding template="ToastGeneric"><text>张三</text><text>晚上一起吃饭吗 &amp; 看电影</text></binding></visual></toast>"#;
        let (t, b) = parse_toast_xml(xml);
        assert_eq!(t, "张三");
        assert_eq!(b, "晚上一起吃饭吗 & 看电影");
    }
}
