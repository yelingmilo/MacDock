//! Control Center (port of ControlCenter.cs): connectivity, appearance, power mode, display, sound and now playing.

use std::sync::{Arc, Mutex};

use tiny_skia::Pixmap;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
};
use windows::Storage::Streams::DataReader;

use crate::fly_wifi::{self, spawn};
use crate::flyout::{white, Cmd, Content, Ui, ACCENT4};
use crate::menubar::net;
use crate::sysctl;

const OFF: (u8, u8, u8, u8) = (255, 255, 255, 0x30);

const ID_WIFI_DOT: u32 = 1;
const ID_WIFI_TEXT: u32 = 2;
const ID_BT_DOT: u32 = 3;
const ID_BT_TEXT: u32 = 4;
const ID_DARK: u32 = 5;
const ID_POWER_DOT: u32 = 6;
const ID_POWER_TEXT: u32 = 7;
const ID_BRIGHT: u32 = 8;
const ID_VOL: u32 = 9;
const ID_PREV: u32 = 10;
const ID_PLAY: u32 = 11;
const ID_NEXT: u32 = 12;
const ID_DISPLAY_TEXT: u32 = 13;
const ID_SOUND_TEXT: u32 = 14;
const ID_BACK: u32 = 20;
const ID_FOOTER: u32 = 21;
/// detail pages: power modes, output devices, monitor sliders, paired Bluetooth devices
const ID_PM: u32 = 30;
const ID_OUT: u32 = 40;
const ID_MON: u32 = 60;
const ID_BT_DEV: u32 = 100;
const MAX_ROWS: usize = 16;

/// The panel shows one page at a time; a tile's text opens its page, the chevron comes back (macOS).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Bluetooth,
    Power,
    Display,
    Sound,
}

static MANAGER: Mutex<Option<Manager>> = Mutex::new(None);
/// what the slow reads said last time (Energy Saver ~90 ms, the Wi-Fi name ~30 ms), shown while they run again
static LAST_SAVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_WIFI: Mutex<String> = Mutex::new(String::new());

static PREFERRED_SESSION: Mutex<Option<String>> = Mutex::new(None);

fn session_id(s: &Session) -> String {
    s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default()
}

fn session_playing(s: &Session) -> bool {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback;
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|x| x == Playback::Playing)
}

/// All live SMTC media sessions (browsers, music players, etc.).
pub(crate) fn sessions() -> Vec<Session> {
    let mut m = MANAGER.lock().unwrap();
    if m.is_none() {
        *m = Manager::RequestAsync().and_then(|o| o.get()).ok();
    }
    let Some(mgr) = m.as_ref() else {
        return Vec::new();
    };
    let Ok(list) = mgr.GetSessions() else {
        return mgr.GetCurrentSession().ok().into_iter().collect();
    };
    let count = list.Size().unwrap_or(0);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(s) = list.GetAt(i) {
            out.push(s);
        }
    }
    out
}

/// Smart SMTC session picker to prevent paused/stale browser tabs from hijacking controls:
/// 1) User-selected source (if still alive and either Playing or no other source is Playing)
/// 2) Windows' current session if it is Playing
/// 3) Any other session that is Playing
/// 4) Windows' current session, or first available session.
pub(crate) fn session() -> Option<Session> {
    let all = sessions();
    if all.is_empty() {
        return None;
    }
    let cur_id = {
        let m = MANAGER.lock().unwrap();
        m.as_ref().and_then(|mgr| mgr.GetCurrentSession().ok()).map(|s| session_id(&s))
    };
    let pref = PREFERRED_SESSION.lock().unwrap().clone();
    if let Some(ref pid) = pref {
        if let Some(ps) = all.iter().find(|s| &session_id(s) == pid) {
            let any_other_playing = all.iter().any(|s| &session_id(s) != pid && session_playing(s));
            if session_playing(ps) || !any_other_playing {
                return Some(ps.clone());
            }
        }
    }
    // Prefer a currently playing session, breaking ties with Windows' current session.
    if let Some(ref cid) = cur_id {
        if let Some(cs) = all.iter().find(|s| &session_id(s) == cid && session_playing(s)) {
            return Some(cs.clone());
        }
    }
    if let Some(playing) = all.iter().find(|s| session_playing(s)) {
        return Some(playing.clone());
    }
    if let Some(ref cid) = cur_id {
        if let Some(cs) = all.iter().find(|s| &session_id(s) == cid) {
            return Some(cs.clone());
        }
    }
    all.into_iter().next()
}

/// Cycle the preferred media source across all active SMTC sessions.
pub(crate) fn cycle_session(dir: i32) -> Option<String> {
    let all = sessions();
    if all.is_empty() {
        return None;
    }
    let cur_id = session().map(|s| session_id(&s)).unwrap_or_default();
    let idx = all.iter().position(|s| session_id(s) == cur_id).unwrap_or(0) as i32;
    let next_idx = (idx + dir).rem_euclid(all.len() as i32) as usize;
    let next_id = session_id(&all[next_idx]);
    *PREFERRED_SESSION.lock().unwrap() = Some(next_id.clone());
    Some(next_id)
}

struct Media {
    title: String,
    artist: String,
    playing: bool,
    art: Option<Pixmap>,
}

#[derive(Default)]
struct State {
    wifi_on: Option<bool>,
    wifi_sub: String,
    bt: Option<bool>, // None = no radio
    bt_looked: bool,
    brightness: Option<f32>,
    volume: Option<f32>,
    media: Option<Media>,
    /// Energy Saver holding the power mode, once read on the worker
    saver: Option<bool>,
    /// external monitors with DDC/CI brightness (None: not read yet)
    monitors: Option<Vec<sysctl::Monitor>>,
    /// playback devices, read when the Sound page opens
    outputs: Option<Vec<sysctl::AudioOut>>,
    /// paired Bluetooth devices, read when the Bluetooth page opens
    bt_devs: Option<Vec<sysctl::BtDevice>>,
}

/// (pending value, worker running)
type Job<T> = Arc<Mutex<(Option<T>, bool)>>;

pub struct ControlCenter {
    hwnd: isize,
    st: Arc<Mutex<State>>,
    dark: bool,
    power: usize,
    /// Energy Saver holds the system at Efficiency over `power`
    saver: bool,
    /// slider values while dragging (the worker's reads must not fight the mouse)
    drag: Option<(u32, f32)>,
    bright_job: Job<u8>,
    vol_job: Job<f32>,
    mon_job: Job<(usize, u8)>,
    page: Page,
}

fn wifi_sub(on: Option<bool>) -> String {
    if on.is_none() { return crate::i18n::t("Unavailable").into(); }
    if on == Some(false) {
        return crate::i18n::t("Off").into();
    }
    match net::current() {
        Some((ssid, _)) => ssid,
        None if net::wired() => crate::i18n::t("Not connected · Ethernet").into(),
        None => crate::i18n::t("Not connected").into(),
    }
}

fn read_media(st: &Mutex<State>) {
    let read = || -> Option<Media> {
        let s = session()?;
        let p = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        let title = p.Title().ok()?.to_string();
        if title.is_empty() {
            return None;
        }
        let mut artist = p.Artist().map(|a| a.to_string()).unwrap_or_default();
        if artist.is_empty() {
            let id = s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default();
            artist = crate::shell::friendly_name(None, Some(&id), &id);
        }
        let playing = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|x| x == Playback::Playing);
        // keep the old art while the song is the same
        let same = st.lock().unwrap().media.as_ref().is_some_and(|m| m.title == title);
        let art = if same {
            st.lock().unwrap().media.as_mut().and_then(|m| m.art.take())
        } else {
            (|| -> Option<Pixmap> {
                let stream = p.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
                let size = stream.Size().ok()? as u32;
                if size == 0 || size > 8 << 20 {
                    return None;
                }
                let r = DataReader::CreateDataReader(&stream).ok()?;
                r.LoadAsync(size).ok()?.get().ok()?;
                let mut buf = vec![0u8; size as usize];
                r.ReadBytes(&mut buf).ok()?;
                crate::gfx::image_bytes(&buf, 120)
            })()
        };
        Some(Media { title, artist, playing, art })
    };
    let m = read();
    st.lock().unwrap().media = m;
}

impl ControlCenter {
    pub fn new() -> ControlCenter {
        // only cheap reads here: the panel opens at once and the worker fills in the rest
        let st = State { wifi_on: None, wifi_sub: LAST_WIFI.lock().unwrap().clone(), bt: None, ..Default::default() };
        ControlCenter {
            hwnd: 0, st: Arc::new(Mutex::new(st)), dark: sysctl::dark(), power: sysctl::power_mode(),
            saver: LAST_SAVER.load(std::sync::atomic::Ordering::Relaxed), drag: None,
            bright_job: Arc::new(Mutex::new((None, false))), vol_job: Arc::new(Mutex::new((None, false))),
            mon_job: Arc::new(Mutex::new((None, false))), page: Page::Main,
        }
    }

    fn work(&self, f: impl FnOnce(&Mutex<State>) + Send + 'static) {
        let st = self.st.clone();
        spawn(self.hwnd, move || f(&st));
    }

    /// Latest-value-wins setter: one worker drains the slot so a fast drag never queues a backlog.
    fn push_job<T: Send + 'static + Copy>(&self, slot: &Job<T>, v: T, apply: fn(T)) {
        let start = {
            let mut s = slot.lock().unwrap();
            s.0 = Some(v);
            !std::mem::replace(&mut s.1, true)
        };
        if start {
            let slot = slot.clone();
            std::thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                }
                loop {
                    let next = {
                        let mut s = slot.lock().unwrap();
                        let n = s.0.take();
                        if n.is_none() {
                            s.1 = false;
                        }
                        n
                    };
                    match next {
                        Some(v) => apply(v),
                        None => break,
                    }
                }
            });
        }
    }

    fn slider_value(&self, id: u32, fx: f32, w: f32) -> f32 {
        let _ = id;
        ((fx * w - 6.0) / (w - 12.0).max(1.0)).clamp(0.0, 1.0)
    }

    fn set_slider(&mut self, id: u32, v: f32) {
        self.drag = Some((id, v));
        let pct = (v * 100.0).round() as u8;
        if id == ID_VOL {
            self.st.lock().unwrap().volume = Some(v);
            self.push_job(&self.vol_job.clone(), v, sysctl::set_volume);
        } else if id >= ID_MON && id < ID_MON + MAX_ROWS as u32 {
            let i = (id - ID_MON) as usize;
            if let Some(m) = self.st.lock().unwrap().monitors.as_mut().and_then(|m| m.get_mut(i)) {
                m.level = pct;
            }
            self.push_job(&self.mon_job.clone(), (i, pct), sysctl::set_monitor_brightness);
        } else {
            let mut st = self.st.lock().unwrap();
            if st.brightness.is_some() {
                st.brightness = Some(v);
                drop(st);
                self.push_job(&self.bright_job.clone(), pct, sysctl::set_brightness);
            } else {
                // a desktop: the Display tile drives every external monitor together
                for m in st.monitors.iter_mut().flatten() {
                    m.level = pct;
                }
                drop(st);
                self.push_job(&self.mon_job.clone(), (usize::MAX, pct), sysctl::set_monitor_brightness);
            }
        }
    }

    fn is_slider(id: u32) -> bool {
        id == ID_BRIGHT || id == ID_VOL || (ID_MON..ID_MON + MAX_ROWS as u32).contains(&id)
    }

    fn open_page(&mut self, p: Page) {
        self.page = p;
        match p {
            Page::Sound => self.work(|st| {
                let outs = sysctl::audio_outputs();
                let mut s = st.lock().unwrap();
                s.outputs = Some(outs);
            }),
            Page::Bluetooth => self.work(|st| {
                let devs = sysctl::bt_paired();
                st.lock().unwrap().bt_devs = Some(devs);
            }),
            Page::Display => self.work(|st| {
                let mons = sysctl::monitors();
                st.lock().unwrap().monitors = Some(mons);
            }),
            Page::Power | Page::Main => {}
        }
    }

    fn media_cmd(&self, id: u32) {
        self.work(move |st| {
            if let Some(s) = session() {
                let _ = match id {
                    ID_PREV => s.TrySkipPreviousAsync(),
                    ID_NEXT => s.TrySkipNextAsync(),
                    _ => s.TryTogglePlayPauseAsync(),
                }
                .and_then(|o| o.get());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            read_media(st);
        });
    }
}

const SLIDER_W: f32 = 330.0 - 26.0 - 20.0 - 20.0;

impl Content for ControlCenter {
    fn width(&self) -> f32 {
        330.0
    }
    fn padding(&self) -> (f32, f32) {
        (10.0, 10.0)
    }
    fn period_ms(&self) -> u32 {
        2000
    }
    fn opened(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
        self.work(|st| {
            let on = fly_wifi::is_on();
            let sub = wifi_sub(on);
            *LAST_WIFI.lock().unwrap() = sub.clone();
            {
                let mut s = st.lock().unwrap();
                s.wifi_on = on;
                s.wifi_sub = sub;
                s.volume = sysctl::volume();
            }
            let saver = sysctl::power_saver();
            LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
            st.lock().unwrap().saver = Some(saver);
            read_media(st);
            let bt = sysctl::bluetooth().map(|r| r.State().is_ok_and(|x| x == windows::Devices::Radios::RadioState::On));
            {
                let mut s = st.lock().unwrap();
                s.bt = bt;
                s.bt_looked = true;
            }
            let b = sysctl::brightness();
            st.lock().unwrap().brightness = b.map(|b| b as f32 / 100.0);
            let mons = sysctl::monitors();
            st.lock().unwrap().monitors = Some(mons);
        });
    }
    fn tick(&mut self) {
        match self.page {
            // a device connecting or dropping shows within a couple of seconds
            Page::Bluetooth => self.work(|st| {
                let devs = sysctl::bt_paired();
                st.lock().unwrap().bt_devs = Some(devs);
            }),
            _ => self.work(read_media),
        }
    }
    fn key(&mut self, vk: u32) -> Cmd {
        if vk == 0x1B && self.page != Page::Main {
            self.page = Page::Main;
        }
        Cmd::None
    }

    fn press(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            let v = self.slider_value(id, fx, SLIDER_W);
            self.set_slider(id, v);
        }
    }
    fn drag(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            let v = self.slider_value(id, fx, SLIDER_W);
            self.set_slider(id, v);
        }
    }
    fn release(&mut self, _id: u32, _fx: f32) {
        self.drag = None;
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_WIFI_DOT => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(current) = s.wifi_on.take() else { return Cmd::None };
                    s.wifi_sub = crate::i18n::t("Checking Wi-Fi…").into();
                    !current
                };
                self.work(move |st| {
                    if fly_wifi::set_on(on) {
                        std::thread::sleep(std::time::Duration::from_millis(if on { 1500 } else { 200 }));
                    }
                    let actual = fly_wifi::is_on();
                    let sub = if actual.is_some() && actual != Some(on) {
                        crate::i18n::t("Windows could not change Wi-Fi state").into()
                    } else { wifi_sub(actual) };
                    let mut s = st.lock().unwrap();
                    s.wifi_on = actual;
                    s.wifi_sub = sub;
                });
            }
            ID_WIFI_TEXT => return Cmd::OpenWifi,
            ID_BT_DOT => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(b) = s.bt else { return Cmd::None };
                    s.bt = Some(!b);
                    !b
                };
                let page = self.page == Page::Bluetooth;
                self.work(move |st| {
                    if let Some(r) = sysctl::bluetooth() {
                        sysctl::set_radio(&r, on);
                    }
                    if page && on {
                        // paired devices reconnect a moment after the radio comes up
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        let devs = sysctl::bt_paired();
                        st.lock().unwrap().bt_devs = Some(devs);
                    }
                });
            }
            ID_BT_TEXT => self.open_page(Page::Bluetooth),
            ID_POWER_TEXT => self.open_page(Page::Power),
            ID_DISPLAY_TEXT => self.open_page(Page::Display),
            ID_SOUND_TEXT => self.open_page(Page::Sound),
            ID_BACK => self.page = Page::Main,
            ID_FOOTER => {
                return Cmd::Launch(
                    match self.page {
                        Page::Bluetooth => "ms-settings:bluetooth",
                        Page::Power => "ms-settings:powersleep",
                        Page::Display => "ms-settings:display",
                        _ => "ms-settings:sound",
                    }
                    .into(),
                )
            }
            id if (ID_PM..ID_PM + 3).contains(&id) => {
                sysctl::set_power_mode((id - ID_PM) as usize);
                self.power = sysctl::power_mode();
                self.work(|st| {
                    let saver = sysctl::power_saver();
                    LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
                    st.lock().unwrap().saver = Some(saver);
                });
            }
            id if (ID_OUT..ID_OUT + MAX_ROWS as u32).contains(&id) => {
                let i = (id - ID_OUT) as usize;
                let target = {
                    let mut s = self.st.lock().unwrap();
                    let Some(outs) = s.outputs.as_mut() else { return Cmd::None };
                    let Some(t) = outs.get(i).map(|o| o.id.clone()) else { return Cmd::None };
                    // tick it at once; the worker reads back what Windows actually did
                    for (j, o) in outs.iter_mut().enumerate() {
                        o.default = j == i;
                    }
                    t
                };
                self.work(move |st| {
                    sysctl::set_audio_output(&target);
                    let outs = sysctl::audio_outputs();
                    let vol = sysctl::volume();
                    let mut s = st.lock().unwrap();
                    s.outputs = Some(outs);
                    s.volume = vol;
                });
            }
            // connecting goes through Windows for now: the row opens the Bluetooth page of Settings
            id if (ID_BT_DEV..ID_BT_DEV + MAX_ROWS as u32).contains(&id) => return Cmd::Launch("ms-settings:bluetooth".into()),
            ID_DARK => {
                self.dark = !self.dark;
                let d = self.dark;
                std::thread::spawn(move || sysctl::set_dark(d));
            }
            ID_POWER_DOT => {
                self.power = (sysctl::power_mode() + 1) % 3;
                sysctl::set_power_mode(self.power);
                self.power = sysctl::power_mode();
                self.work(|st| {
                    let saver = sysctl::power_saver();
                    LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
                    st.lock().unwrap().saver = Some(saver);
                });
            }
            ID_PREV | ID_PLAY | ID_NEXT => self.media_cmd(id),
            _ => {}
        }
        Cmd::None
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let arc = self.st.clone();
        let st = arc.lock().unwrap();
        match self.page {
            Page::Main => self.draw_main(ui, &st),
            Page::Power => self.draw_power(ui, &st),
            Page::Sound => self.draw_sound(ui, &st),
            Page::Display => self.draw_display(ui, &st),
            Page::Bluetooth => self.draw_bluetooth(ui, &st),
        }
    }
}

impl ControlCenter {
    fn draw_main(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let col = (w - 8.0) / 2.0;
        let row_h = 32.0;

        // connectivity tile (two rows) and two square tiles beside it
        let right_h = 2.0 * (10.0 + row_h + 10.0) + 8.0;
        tile(ui, 0.0, 0.0, col, right_h);
        let wifi_sub = st.wifi_sub.clone();
        toggle(ui, 10.0, 10.0, col - 20.0, '\u{E701}', "Wi-Fi", &wifi_sub, st.wifi_on == Some(true), ID_WIFI_DOT, ID_WIFI_TEXT);
        let bt_sub = match st.bt {
            None if st.bt_looked => crate::i18n::t("Unavailable"),
            None => "",
            Some(true) => crate::i18n::t("On"),
            Some(false) => crate::i18n::t("Off"),
        };
        toggle(ui, 10.0, 10.0 + row_h + 10.0, col - 20.0, '\u{E702}', crate::i18n::t("Bluetooth"), bt_sub, st.bt == Some(true), ID_BT_DOT, ID_BT_TEXT);

        let rx = col + 8.0;
        let th = 10.0 + row_h + 10.0;
        tile(ui, rx, 0.0, col, th);
        toggle(ui, rx + 10.0, 10.0, col - 20.0, '\u{E708}', crate::i18n::t("Dark Mode"), if self.dark { crate::i18n::t("On") } else { crate::i18n::t("Off") }, self.dark, ID_DARK, ID_DARK);
        tile(ui, rx, th + 8.0, col, th);
        let mode = crate::i18n::t(sysctl::POWER_MODES[self.power].0);
        let saver = st.saver.unwrap_or(self.saver);
        let power_sub = if saver { format!("{mode} · {}", crate::i18n::t("Saver")) } else { mode.to_string() };
        let pg = match self.power {
            0 => '\u{EC0A}',
            _ => '\u{E945}',
        };
        toggle(ui, rx + 10.0, th + 8.0 + 10.0, col - 20.0, pg, crate::i18n::t("Power Mode"), &power_sub, self.power != 1 || saver, ID_POWER_DOT, ID_POWER_TEXT);
        let mut y = right_h + 8.0;

        // display and sound
        let title_h = ui.line_h(12.5, 600);
        // a desktop has no panel brightness: the tile then drives the external monitors (DDC/CI)
        let ext = st.monitors.as_ref().and_then(|m| m.first()).map(|m| m.level as f32 / 100.0);
        for (id, text_id, title, v) in [(ID_BRIGHT, ID_DISPLAY_TEXT, "Display", st.brightness.or(ext)), (ID_VOL, ID_SOUND_TEXT, "Sound", st.volume)] {
            if id == ID_BRIGHT && v.is_none() && st.monitors.is_some() {
                continue; // nothing adjustable (a monitor without DDC/CI)
            }
            let h = 10.0 + title_h + 8.0 + 26.0 + 10.0;
            tile(ui, 0.0, y, w, h);
            // the title row opens the page (chevron on the right, as macOS)
            if ui.hit(text_id, 4.0, y + 4.0, w - 8.0, title_h + 12.0) {
                ui.fill(4.0, y + 4.0, w - 8.0, title_h + 12.0, 8.0, white(0x10));
            }
            ui.text(12.0, y + 10.0, crate::i18n::t(title), 12.5, 600, white(0xF2), 0.0);
            ui.glyph(w - 16.0, y + 10.0 + title_h / 2.0, '', 9.0, white(0x80));
            let sy = y + 10.0 + title_h + 8.0;
            let v = self.drag.filter(|d| d.0 == id).map(|d| d.1).or(v).unwrap_or(0.0);
            let g = if id == ID_BRIGHT {
                '\u{E706}'
            } else if v <= 0.001 {
                '\u{E74F}'
            } else if v < 0.34 {
                '\u{E993}'
            } else if v < 0.67 {
                '\u{E994}'
            } else {
                '\u{E995}'
            };
            slider(ui, id, 10.0, sy, SLIDER_W, v, g);
            y += h + 8.0;
        }

        // now playing
        if let Some(m) = &st.media {
            let h = 60.0;
            tile(ui, 0.0, y, w, h);
            let (ax, ay) = (10.0, y + 10.0);
            ui.fill(ax, ay, 40.0, 40.0, 7.0, OFF);
            if let Some(a) = &m.art {
                // square-crop the art into the rounded box
                let side = a.width().min(a.height()) as f32;
                let (sw, sh) = (40.0 * a.width() as f32 / side, 40.0 * a.height() as f32 / side);
                ui.image_rounded(a, ax - (sw - 40.0) / 2.0, ay - (sh - 40.0) / 2.0, sw, sh, (ax, ay, 40.0, 40.0), 7.0);
            }
            let ctrl_w = 3.0 * 28.0;
            let tx = ax + 40.0 + 10.0;
            let tw = w - tx - ctrl_w - 10.0 - 6.0;
            let (h1, h2) = (ui.line_h(13.0, 600), ui.line_h(11.5, 400));
            let ty = y + (h - h1 - h2) / 2.0;
            ui.text(tx, ty, &m.title, 13.0, 600, white(0xF2), tw);
            ui.text(tx, ty + h1, &m.artist, 11.5, 400, white(0x99), tw);
            let mut bx = w - 10.0 - ctrl_w;
            for (id, g, size) in [
                (ID_PREV, '\u{E892}', 13.0),
                (ID_PLAY, if m.playing { '\u{E769}' } else { '\u{E768}' }, 15.0),
                (ID_NEXT, '\u{E893}', 13.0),
            ] {
                let by = y + (h - 28.0) / 2.0;
                if ui.hit(id, bx, by, 28.0, 28.0) {
                    ui.fill(bx, by, 28.0, 28.0, 14.0, white(0x1C));
                }
                ui.glyph(bx + 14.0, by + 14.0, g, size, white(0xF2));
                bx += 28.0;
            }
            y += h + 8.0;
        }
        y - 8.0
    }

    fn draw_power(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Power Mode"));
        for (i, (name, _)) in sysctl::POWER_MODES.iter().enumerate() {
            let g = ['\u{EC0A}', '\u{E83F}', '\u{E945}'][i];
            y += choice_row(ui, ID_PM + i as u32, y, w, g, crate::i18n::t(name), None, self.power == i);
        }
        if st.saver.unwrap_or(self.saver) {
            y += 6.0;
            y += ui.text_wrap(10.0, y, crate::i18n::t("Energy Saver is on, so Windows runs at Efficiency until it turns off."), 11.5, 400, white(0x99), w - 20.0);
        }
        footer(ui, y, w, crate::i18n::t("Power Settings…"))
    }

    fn draw_sound(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Sound"));
        let v = self.drag.filter(|d| d.0 == ID_VOL).map(|d| d.1).or(st.volume).unwrap_or(0.0);
        slider(ui, ID_VOL, 10.0, y, SLIDER_W, v, vol_glyph(v));
        y += 26.0 + 12.0;
        y = section(ui, y, crate::i18n::t("Output"));
        match &st.outputs {
            None => y += note(ui, y, w, crate::i18n::t("Loading…")),
            Some(o) if o.is_empty() => y += note(ui, y, w, crate::i18n::t("No output devices")),
            Some(outs) => {
                for (i, o) in outs.iter().take(MAX_ROWS).enumerate() {
                    let n = o.name.to_lowercase();
                    let g = if ["headphone", "headset", "earbud", "buds", "airpods"].iter().any(|k| n.contains(k)) { '\u{E7F6}' } else { '\u{E767}' };
                    y += choice_row(ui, ID_OUT + i as u32, y, w, g, &o.name, None, o.default);
                }
            }
        }
        footer(ui, y, w, crate::i18n::t("Sound Settings…"))
    }

    fn draw_display(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Display"));
        let lh = ui.line_h(11.5, 600);
        let mut any = false;
        if let Some(b) = st.brightness {
            any = true;
            ui.text(10.0, y, crate::i18n::t("Built-in Display"), 11.5, 600, white(0x99), w - 20.0);
            y += lh + 4.0;
            let v = self.drag.filter(|d| d.0 == ID_BRIGHT).map(|d| d.1).unwrap_or(b);
            slider(ui, ID_BRIGHT, 10.0, y, SLIDER_W, v, '\u{E706}');
            y += 26.0 + 10.0;
        }
        for (i, m) in st.monitors.iter().flatten().take(MAX_ROWS).enumerate() {
            any = true;
            let id = ID_MON + i as u32;
            ui.text(10.0, y, &m.name, 11.5, 600, white(0x99), w - 20.0);
            y += lh + 4.0;
            let v = self.drag.filter(|d| d.0 == id).map(|d| d.1).unwrap_or(m.level as f32 / 100.0);
            slider(ui, id, 10.0, y, SLIDER_W, v, '\u{E706}');
            y += 26.0 + 10.0;
        }
        if !any {
            let msg = if st.monitors.is_none() { "Looking for displays…" } else { "This display's brightness can't be changed from Windows (DDC/CI is off or unsupported)." };
            y += note(ui, y, w, crate::i18n::t(msg));
        }
        // dark mode lives here too, as a switch row
        y += 2.0;
        let rh = 32.0;
        ui.row(ID_DARK, 0.0, y, w, rh);
        ui.glyph(22.0, y + rh / 2.0, '\u{E708}', 13.0, white(0xF2));
        ui.text_mid(42.0, y + rh / 2.0, crate::i18n::t("Dark Mode"), 12.5, 500, white(0xF2), w - 42.0 - 52.0);
        ui.switch(ID_DARK, w - 10.0 - 36.0, y + (rh - 20.0) / 2.0, self.dark);
        y += rh;
        footer(ui, y, w, crate::i18n::t("Display Settings…"))
    }

    fn draw_bluetooth(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Bluetooth"));
        if let Some(on) = st.bt {
            ui.switch(ID_BT_DOT, w - 10.0 - 36.0, 4.0, on);
        }
        match st.bt {
            None if st.bt_looked => y += note(ui, y, w, crate::i18n::t("No Bluetooth adapter found.")),
            None => y += note(ui, y, w, crate::i18n::t("Loading…")),
            Some(false) => y += note(ui, y, w, crate::i18n::t("Bluetooth is off.")),
            Some(true) => {
                y = section(ui, y, crate::i18n::t("My Devices"));
                let batt = crate::wireless::devices().0;
                match &st.bt_devs {
                    None => y += note(ui, y, w, crate::i18n::t("Looking for devices…")),
                    Some(d) if d.is_empty() => y += note(ui, y, w, crate::i18n::t("No paired devices")),
                    Some(devs) => {
                        for (i, d) in devs.iter().take(MAX_ROWS).enumerate() {
                            let mut sub = crate::i18n::t(if d.connected { "Connected" } else { "Not Connected" }).to_string();
                            let n = d.name.to_lowercase();
                            if let Some(b) = batt.iter().find(|b| b.known && { let bn = b.name.to_lowercase(); bn.contains(&n) || n.contains(&bn) }) {
                                sub = format!("{sub} · {}%", b.level);
                            }
                            let g = if ["headphone", "headset", "earbud", "buds", "airpods"].iter().any(|k| n.contains(k)) {
                                '\u{E7F6}'
                            } else if n.contains("mouse") || n.contains("mx ") {
                                '\u{E962}'
                            } else if n.contains("keyboard") || n.contains("keys") {
                                '\u{E765}'
                            } else if n.contains("controller") || n.contains("gamepad") {
                                '\u{E7FC}'
                            } else {
                                '\u{E702}'
                            };
                            y += choice_row(ui, ID_BT_DEV + i as u32, y, w, g, &d.name, Some(&sub), d.connected);
                        }
                    }
                }
            }
        }
        footer(ui, y, w, crate::i18n::t("Bluetooth Settings…"))
    }
}

fn vol_glyph(v: f32) -> char {
    if v <= 0.001 {
        '\u{E74F}'
    } else if v < 0.34 {
        '\u{E993}'
    } else if v < 0.67 {
        '\u{E994}'
    } else {
        '\u{E995}'
    }
}

/// Back chevron and the page title; returns where the page's content starts.
fn header(ui: &mut Ui, title: &str) -> f32 {
    if ui.hit(ID_BACK, 0.0, 0.0, 28.0, 28.0) {
        ui.circle(14.0, 14.0, 14.0, white(0x1C));
    }
    ui.glyph(14.0, 14.0, '\u{E76B}', 11.0, white(0xF2));
    ui.text_mid(32.0, 14.0, title, 13.5, 600, white(0xF2), 0.0);
    36.0
}

fn section(ui: &mut Ui, y: f32, label: &str) -> f32 {
    ui.text(10.0, y, label, 11.5, 600, white(0x80), 0.0);
    y + ui.line_h(11.5, 600) + 4.0
}

fn note(ui: &mut Ui, y: f32, w: f32, msg: &str) -> f32 {
    ui.text_wrap(10.0, y, msg, 11.5, 400, white(0x99), w - 20.0) + 6.0
}

/// A row with a round icon (blue when chosen or connected), a name, an optional status line and a check.
#[allow(clippy::too_many_arguments)]
fn choice_row(ui: &mut Ui, id: u32, y: f32, w: f32, g: char, title: &str, sub: Option<&str>, on: bool) -> f32 {
    let h = if sub.is_some() { 42.0 } else { 36.0 };
    ui.row(id, 0.0, y, w, h);
    let cy = y + h / 2.0;
    ui.circle(24.0, cy, 13.0, if on { ACCENT4 } else { OFF });
    ui.glyph(24.0, cy, g, 12.0, white(0xFF));
    let tx = 46.0;
    let tw = w - tx - 30.0;
    match sub {
        Some(s) => {
            let (h1, h2) = (ui.line_h(12.5, 500), ui.line_h(11.0, 400));
            let ty = cy - (h1 + h2) / 2.0;
            ui.text(tx, ty, title, 12.5, 500, white(0xF2), tw);
            ui.text(tx, ty + h1, s, 11.0, 400, white(0x99), tw);
        }
        None => {
            ui.text_mid(tx, cy, title, 12.5, 500, white(0xF2), tw);
        }
    }
    if on && sub.is_none() {
        ui.glyph(w - 16.0, cy, '\u{E73E}', 11.0, white(0xF2));
    }
    h
}

/// Divider and the "X Settings…" link at the bottom of a page; returns the content height.
fn footer(ui: &mut Ui, y: f32, w: f32, label: &str) -> f32 {
    ui.fill(6.0, y + 5.0, w - 12.0, 1.0, 0.0, white(0x1A));
    let ry = y + 10.0;
    ui.row(ID_FOOTER, 0.0, ry, w, 28.0);
    ui.text_mid(10.0, ry + 14.0, label, 12.5, 400, white(0xE6), w - 20.0);
    ry + 28.0
}

fn tile(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
    ui.fill(x, y, w, h, 12.0, white(0x14));
    ui.outline(x, y, w, h, 12.0, 1.0, white(0x14));
}

/// Round icon button (toggles) and title/subtitle beside it (opens more).
#[allow(clippy::too_many_arguments)]
fn toggle(ui: &mut Ui, x: f32, y: f32, w: f32, g: char, title: &str, sub: &str, on: bool, dot_id: u32, text_id: u32) {
    let row_h = 32.0;
    let cy = y + row_h / 2.0;
    ui.hit(text_id, x, y, w, row_h);
    ui.hit(dot_id, x, cy - 14.0, 28.0, 28.0);
    ui.circle(x + 14.0, cy, 14.0, if on { ACCENT4 } else { OFF });
    ui.glyph(x + 14.0, cy, g, 13.0, white(0xFF));
    let tx = x + 28.0 + 9.0;
    let (h1, h2) = (ui.line_h(12.5, 600), ui.line_h(11.0, 400));
    let ty = cy - (h1 + h2) / 2.0;
    ui.text(tx, ty, title, 12.5, 600, white(0xF2), w - (tx - x));
    ui.text(tx, ty + h1, sub, 11.0, 400, white(0x99), w - (tx - x));
}

/// macOS slider: thick rounded track, white fill that never shrinks below a circle, icon inside on the left.
fn slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, v: f32, g: char) {
    let h = 26.0;
    ui.hit(id, x, y, w, h);
    ui.fill(x, y, w, h, 13.0, OFF);
    let fw = h + (w - h) * v.clamp(0.0, 1.0);
    ui.fill(x, y, fw, h, 13.0, white(0xFF));
    ui.glyph(x + 8.0 + 6.0, y + h / 2.0, g, 12.0, (0x55, 0x55, 0x5A, 0xFF));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Render every page with this machine's real devices to target/cc_<page>.png
    /// (cargo test --release cc_snapshot -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn cc_snapshot() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let outs = sysctl::audio_outputs();
        let mons = sysctl::monitors();
        let devs = sysctl::bt_paired();
        println!("outputs: {:?}", outs.iter().map(|o| (&o.name, o.default)).collect::<Vec<_>>());
        println!("monitors: {:?}", mons.iter().map(|m| (&m.name, m.level)).collect::<Vec<_>>());
        println!("bt: {:?}", devs.iter().map(|d| (&d.name, d.connected)).collect::<Vec<_>>());
        for (lang, sfx) in [("en", ""), ("id", "_id")] {
            crate::i18n::set(lang);
            let mut cc = ControlCenter::new();
            {
                let mut s = cc.st.lock().unwrap();
                s.wifi_on = Some(true);
                s.wifi_sub = "Home".into();
                s.bt = Some(true);
                s.bt_looked = true;
                s.volume = sysctl::volume();
                s.brightness = sysctl::brightness().map(|b| b as f32 / 100.0);
                s.saver = Some(false);
                s.monitors = Some(sysctl::monitors());
                s.outputs = Some(sysctl::audio_outputs());
                s.bt_devs = Some(sysctl::bt_paired());
            }
            for (page, name) in [(Page::Main, "main"), (Page::Power, "power"), (Page::Sound, "sound"), (Page::Display, "display"), (Page::Bluetooth, "bluetooth")] {
                cc.page = page;
                let (w, h, px) = crate::flyout::snapshot(&mut cc, 1.25);
                let path = format!(r"{}\target\cc_{name}{sfx}.png", env!("CARGO_MANIFEST_DIR"));
                assert!(crate::gfx::save_png(&path, w, h, &px));
            }
        }
        crate::i18n::set("en");
    }
}
